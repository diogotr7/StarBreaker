//! SPIR-V to scalar graph: the image instructions.
//!
//! - `Translator::sample`: a filtered texture read. It keeps the coordinates
//!   and the level or the bias, and drops explicit gradients.
//! - `Translator::fetch`: one texel by its integer position (`OpImageFetch`).
//!   A texture read gives numbers; for a texture of integers, each channel
//!   is converted to an integer.
//! - `Translator::size`: the size of a texture (`OpImageQuerySizeLod`), as
//!   integer inputs with the names `size(<image>).x`, `.y`, `.z`. The level
//!   must be the constant 0: no shader in scope asks for another.

use rspirv::spirv::ImageOperands;

use crate::Error;
use crate::exec::unsupported;
use crate::graph::{Kind, NodeId, ScalarOp, TexMode, TexRead};
use crate::module::{Inst, Type, size_name};
use crate::translate::{Env, Translator, Val};

impl Translator<'_> {
    pub(crate) fn sample(&mut self, env: &Env, a: &[u32]) -> Result<Vec<NodeId>, Error> {
        let Val::Sampled(image, sampler) = self.val(env, a[0])? else {
            return Err(Error::Malformed("sample of a value that is not a sampled image".into()));
        };
        let coords = self.scalars(env, a[1])?;
        let operands = ImageOperands::from_bits_retain(a.get(2).copied().unwrap_or(0));
        // Explicit gradients are dropped: the renderer selects the detail level.
        let (mode, extra) = if operands == ImageOperands::LOD {
            (TexMode::Lod, Some(self.scalar(env, a[3])?))
        } else if operands == ImageOperands::BIAS {
            (TexMode::Bias, Some(self.scalar(env, a[3])?))
        } else if operands.is_empty() || operands == ImageOperands::GRAD {
            (TexMode::Auto, None)
        } else {
            return unsupported(format!("image operands {operands:?}"));
        };
        let read = TexRead { image: image.to_string(), sampler: sampler.to_string(), mode, coords: coords.len() as u8 };
        let t = self.g.tex(read, &coords, extra);
        Ok((0..4).map(|c| self.g.tex_channel(t, c)).collect())
    }

    /// The image variable that the operand `id` was loaded from.
    fn image(&mut self, env: &Env, id: u32, what: &str) -> Result<String, Error> {
        match self.val(env, id)? {
            Val::Resource(name) => Ok(name.to_string()),
            other => unsupported(format!("{what} of {other:?}")),
        }
    }

    /// `OpImageFetch`: image, integer coordinates, optional level.
    pub(crate) fn fetch(&mut self, env: &Env, ins: &Inst) -> Result<Vec<NodeId>, Error> {
        let a = &ins.args;
        let image = self.image(env, a[0], "texel fetch")?;
        let coords = self.scalars(env, a[1])?;
        let operands = ImageOperands::from_bits_retain(a.get(2).copied().unwrap_or(0));
        let level = if operands == ImageOperands::LOD {
            self.scalar(env, a[3])?
        } else if operands.is_empty() {
            self.g.int(0)
        } else {
            return unsupported(format!("image operands {operands:?}"));
        };
        let read = TexRead { image, sampler: String::new(), mode: TexMode::Fetch, coords: coords.len() as u8 };
        let t = self.g.tex(read, &coords, Some(level));
        // A channel of the graph is a number. A texture of integers gives
        // that number as an integer.
        let convert = match self.m.ty(self.m.vector_elem(ins.ty)?)? {
            Type::Float { .. } => None,
            Type::Int { signed: true, .. } => Some(ScalarOp::F2S),
            Type::Int { signed: false, .. } => Some(ScalarOp::F2U),
            t => return unsupported(format!("texel fetch of {t:?}")),
        };
        Ok((0..4).map(|c| {
            let channel = self.g.tex_channel(t, c);
            convert.map_or(channel, |op| self.g.op(op, &[channel]))
        }).collect())
    }

    /// `OpImageQuerySizeLod`: image, level. The last component of a texture
    /// array is its layer count.
    pub(crate) fn size(&mut self, env: &Env, ins: &Inst) -> Result<Vec<NodeId>, Error> {
        let a = &ins.args;
        let image = self.image(env, a[0], "size")?;
        let level = self.scalar(env, a[1])?;
        if self.g.const_bits(level) != Some(0) {
            return unsupported("texture size at a detail level that is not the constant 0");
        }
        Ok((0..self.m.flat_len(ins.ty)?).map(|c| self.g.leaf(Kind::I, &size_name(&image, c))).collect())
    }
}
