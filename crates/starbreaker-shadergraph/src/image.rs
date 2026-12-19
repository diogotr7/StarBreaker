//! SPIR-V to scalar graph: the image instructions.
//!
//! - `Translator::sample`: a filtered texture read. It keeps the coordinates
//!   and the level or the bias, and drops explicit gradients. A constant
//!   texel offset at an explicit constant level, or at the implicit level
//!   (taken as level 0, owner's decision WOR-1239), moves the coordinates.
//! - `Translator::fetch`: one texel by its integer position (`OpImageFetch`).
//!   A texture read gives numbers; for a texture of integers, each channel
//!   is converted to an integer.
//! - `Translator::size`: the size of a texture (`OpImageQuerySizeLod`), as
//!   integer inputs with the names `size(<image>).x`, `.y`, `.z`. The level
//!   must be the constant 0: no shader in scope asks for another.
//! - `Translator::gather`: only in the last vertex probe
//!   (`translate::translate_vertex_textures`, WOR-1335), a texture gather
//!   (`OpImageGather`) as the inputs `gather(<image>).x` .. `.w`.

use rspirv::spirv::ImageOperands;

use crate::Error;
use crate::exec::unsupported;
use crate::graph::{Kind, NodeId, ScalarOp, TexMode, TexRead};
use crate::module::{Inst, Type, gather_name, size_name};
use crate::translate::{Env, Translator, Val};

impl Translator<'_> {
    pub(crate) fn sample(&mut self, env: &Env, a: &[u32]) -> Result<Vec<NodeId>, Error> {
        let Val::Sampled(image, sampler) = self.val(env, a[0])? else {
            return Err(Error::Malformed("sample of a value that is not a sampled image".into()));
        };
        let mut coords = self.scalars(env, a[1])?.to_vec();
        let mut operands = ImageOperands::from_bits_retain(a.get(2).copied().unwrap_or(0));
        let implicit = operands & !ImageOperands::CONST_OFFSET == ImageOperands::empty();
        // A constant texel offset is the last operand (operands are in the
        // order of their bits; a gradient has two).
        let offset = operands.contains(ImageOperands::CONST_OFFSET).then(|| {
            operands.remove(ImageOperands::CONST_OFFSET);
            let before = [ImageOperands::BIAS, ImageOperands::LOD].iter().filter(|&&o| operands.contains(o)).count()
                + 2 * usize::from(operands.contains(ImageOperands::GRAD));
            a.get(3 + before).copied()
        });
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
        if let Some(offset) = offset {
            let offset = self.scalars(env, offset.ok_or_else(|| Error::Malformed("image operand with no value".into()))?)?;
            let level = if implicit { Some(self.g.float(0.0)) } else { extra.filter(|_| mode == TexMode::Lod) };
            self.offset(&image, &mut coords, &offset, level)?;
        }
        let read = TexRead { image: image.to_string(), sampler: sampler.to_string(), mode, coords: coords.len() as u8 };
        let t = self.g.tex(read, &coords, extra);
        Ok((0..4).map(|c| self.g.tex_channel(t, c)).collect())
    }

    /// A constant texel offset, added to the coordinates: `offset * 2^level /
    /// size` for each axis that it has. The size is the input
    /// `size(<image>)` (as for `OpImageQuerySizeLod`), and the level must be
    /// a constant. At the implicit level the GPU picks the level from the
    /// screen derivatives of the coordinates, which the graph has no input
    /// for; the caller passes level 0 there (owner's decision WOR-1239: exact
    /// up close, a thinner step at a distance). With a bias or gradients the
    /// level is not known (`None`).
    fn offset(&mut self, image: &str, coords: &mut [NodeId], offset: &[NodeId], level: Option<NodeId>) -> Result<(), Error> {
        let level = level.and_then(|l| self.g.const_bits(l)).map(f32::from_bits);
        let Some(level) = level.filter(|l| l.fract() == 0.0) else {
            return unsupported("a texel offset with a detail level that is not an explicit constant");
        };
        let scale = self.g.float(level.exp2());
        for (c, &o) in offset.iter().enumerate().take(coords.len()) {
            let size = self.g.leaf(Kind::I, &size_name(image, c));
            let size = self.g.op(ScalarOp::S2F, &[size]);
            let texels = self.g.op(ScalarOp::S2F, &[o]);
            let scaled = self.g.op(ScalarOp::Mul, &[texels, scale]);
            let step = self.g.op(ScalarOp::Div, &[scaled, size]);
            coords[c] = self.g.op(ScalarOp::Add, &[coords[c], step]);
        }
        Ok(())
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

    /// `OpImageGather` (sampled image, coordinates, channel): four inputs
    /// that name the image. Only the last vertex probe asks for it, which
    /// needs to know that a value is read from the texture, not the value.
    pub(crate) fn gather(&mut self, env: &Env, ins: &Inst) -> Result<Vec<NodeId>, Error> {
        let Val::Sampled(image, _) = self.val(env, ins.args[0])? else {
            return Err(Error::Malformed("gather of a value that is not a sampled image".into()));
        };
        if !matches!(self.m.ty(self.m.vector_elem(ins.ty)?)?, Type::Float { .. }) {
            return unsupported("texture gather of a texture that is not of numbers");
        }
        Ok((0..4).map(|c| self.g.leaf(Kind::F, &gather_name(&image, c))).collect())
    }
}
