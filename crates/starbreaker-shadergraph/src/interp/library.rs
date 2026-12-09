//! Reference interpreter: the GLSL.std.450 set and the image instructions.
//!
//! `Interp::glsl` computes one extended instruction from its definition in
//! the GLSL.std.450 specification. `Interp::sample`, `Interp::fetch` and
//! `Interp::size` are the texture read, the texel fetch and the size query.
//! Nothing here uses the graph's arithmetic.

use rspirv::spirv::GlslStd450Op as Gl;

use super::{Interp, unsupported};
use crate::Error;
use crate::graph::{Kind, TexMode, TexRead};
use crate::module::{Inst, Type, size_name};
use crate::value::{Value, bad, dot, each, f1, f2, f3, float, floats, half, parts, u2, uint, vector};

impl Interp<'_> {
    pub(super) fn sample(&mut self, a: &[u32]) -> Result<Value, Error> {
        let Value::Sampled(image, sampler) = self.value(a[0])? else { return bad("sample of a value that is not a sampled image") };
        let coords = match self.value(a[1])? {
            Value::F(x) => vec![x],
            v => floats(&v)?,
        };
        // Image operands mask: Bias 1, Lod 2, Grad 4. Gradients select a detail
        // level only, and one pixel has none: they are not passed on.
        // ConstOffset 8, at an explicit level or at the implicit level (taken
        // as level 0, owner's decision WOR-1239): `offset * 2^level / size` in
        // each axis that it has, with the size from the input `size(<image>)`.
        let mask = a.get(2).copied().unwrap_or(0);
        let (mode, extra) = match mask {
            0 | 4 | 8 => (TexMode::Auto, None),
            1 => (TexMode::Bias, Some(float(&self.value(a[3])?)?)),
            2 | 10 => (TexMode::Lod, Some(float(&self.value(a[3])?)?)),
            mask => return unsupported(format!("image operands {mask:#x}")),
        };
        let mut coords = coords;
        if mask & 8 != 0 {
            let level = extra.unwrap_or(0.0);
            if level.fract() != 0.0 {
                return unsupported("a texel offset at a level that is not whole");
            }
            let offset: Vec<u32> = match self.value(a[3 + usize::from(extra.is_some())])? {
                Value::U(x) => vec![x],
                Value::Agg(v) => v.iter().map(uint).collect::<Result<_, _>>()?,
                _ => return bad("a texel offset that is not an integer"),
            };
            for (c, &o) in offset.iter().enumerate().take(coords.len()) {
                let size = self.inputs.leaf(Kind::I, &size_name(&image, c)) as i32 as f32;
                coords[c] += (o as i32 as f32) * level.exp2() / size;
            }
        }
        let read = TexRead { image, sampler, mode, coords: coords.len() as u8 };
        Ok(vector(self.inputs.texture(&read, &coords, extra)))
    }

    /// The image variable that operand `id` was loaded from.
    fn image(&mut self, id: u32) -> Result<String, Error> {
        match self.value(id)? {
            Value::Resource(name) => Ok(name),
            other => unsupported(format!("image instruction on {other:?}")),
        }
    }

    /// `OpImageFetch`: one texel by its integer position, at an integer level.
    pub(super) fn fetch(&mut self, ins: &Inst) -> Result<Value, Error> {
        let a = &ins.args;
        let image = self.image(a[0])?;
        let at: Vec<u32> = match self.value(a[1])? {
            Value::U(x) => vec![x],
            v => parts(&v)?.iter().map(uint).collect::<Result<_, _>>()?,
        };
        // Image operands mask: Lod 2. With no operand, the level is 0.
        let level = match a.get(2).copied().unwrap_or(0) {
            0 => 0,
            2 => uint(&self.value(a[3])?)?,
            mask => return unsupported(format!("image operands {mask:#x}")),
        };
        // The texture gets the position and the level as numbers.
        let coords: Vec<f32> = at.iter().map(|&x| x as i32 as f32).collect();
        let read = TexRead { image, sampler: String::new(), mode: TexMode::Fetch, coords: coords.len() as u8 };
        let texel = self.inputs.texture(&read, &coords, Some(level as i32 as f32));
        // The test texture holds numbers. A texture of integers gives them
        // rounded toward zero, as a conversion instruction does.
        Ok(match self.m.ty(self.m.vector_elem(ins.ty)?)? {
            Type::Float { .. } => vector(texel),
            Type::Int { signed: true, .. } => Value::Agg(texel.iter().map(|c| Value::U(c.trunc() as i32 as u32)).collect()),
            Type::Int { signed: false, .. } => Value::Agg(texel.iter().map(|c| Value::U(c.trunc() as u32)).collect()),
            t => return unsupported(format!("texel fetch of {t:?}")),
        })
    }

    /// `OpImageQuerySizeLod`. The size at level 0 is an input. Each further
    /// level halves the width, the height and the depth, to at least 1. The
    /// last component of a texture array is its layer count, at every level.
    pub(super) fn size(&mut self, ins: &Inst) -> Result<Value, Error> {
        let a = &ins.args;
        let image = self.image(a[0])?;
        let arrayed = matches!(self.m.ty(self.m.type_of(a[0])?)?, Type::Image { arrayed: true });
        let level = uint(&self.value(a[1])?)?;
        let count = match self.m.ty(ins.ty)? {
            Type::Vector { count, .. } => *count as usize,
            _ => 1,
        };
        let mut out = Vec::new();
        for c in 0..count {
            let full = self.inputs.leaf(Kind::I, &size_name(&image, c));
            let layers = arrayed && c + 1 == count;
            // A level of 32 or more is undefined: the count is taken modulo 32.
            out.push(Value::U(if level == 0 || layers { full } else { (full >> (level % 32)).max(1) }));
        }
        Ok(if count == 1 { out.remove(0) } else { Value::Agg(out) })
    }

    pub(super) fn glsl(&mut self, code: u32, v: &[&Value]) -> Result<Value, Error> {
        let Some(op) = Gl::from_u32(code) else { return unsupported(format!("GLSL.std.450 {code}")) };
        match op {
            Gl::FAbs => f1(v, |x| if x < 0.0 { -x } else { x }),
            Gl::Sqrt => f1(v, f32::sqrt),
            Gl::Floor => f1(v, f32::floor),
            Gl::Ceil => f1(v, f32::ceil),
            Gl::Fract => f1(v, |x| x - x.floor()),
            Gl::Sin => f1(v, f32::sin),
            Gl::Cos => f1(v, f32::cos),
            Gl::Exp => f1(v, f32::exp),
            Gl::Exp2 => f1(v, f32::exp2),
            Gl::Log => f1(v, f32::ln),
            Gl::Log2 => f1(v, f32::log2),
            Gl::FSign => f1(v, |x| if x > 0.0 { 1.0 } else if x < 0.0 { -1.0 } else { 0.0 }),
            Gl::InverseSqrt => f1(v, |x| 1.0 / x.sqrt()),
            Gl::Pow => f2(v, f32::powf),
            // NMin and NMax give the other operand when one is NaN. FMin and
            // FMax leave that case undefined: the same result here.
            Gl::FMin | Gl::NMin => f2(v, |x, y| if x.is_nan() || y < x { y } else { x }),
            Gl::FMax | Gl::NMax => f2(v, |x, y| if x.is_nan() || x < y { y } else { x }),
            // FClamp is min(max(x, lo), hi), with the NaN rule above.
            Gl::FClamp | Gl::NClamp => f3(v, |x, lo, hi| {
                let low = if x.is_nan() || x < lo { lo } else { x };
                if low.is_nan() || hi < low { hi } else { low }
            }),
            Gl::FMix => f3(v, |x, y, a| x * (1.0 - a) + y * a),
            Gl::SmoothStep => f3(v, |edge0, edge1, x| {
                let t = (x - edge0) / (edge1 - edge0);
                let t = if t.is_nan() || t < 0.0 { 0.0 } else if t > 1.0 { 1.0 } else { t };
                t * t * (3.0 - 2.0 * t)
            }),
            // The specification allows a fused or a plain result. Plain here.
            Gl::Fma => f3(v, |a, b, c| a * b + c),
            Gl::Length => {
                let x = floats(v[0])?;
                Ok(Value::F(dot(&x, &x).sqrt()))
            }
            Gl::Distance => {
                let (x, y) = (floats(v[0])?, floats(v[1])?);
                let d: Vec<f32> = x.iter().zip(&y).map(|(p, q)| p - q).collect();
                Ok(Value::F(dot(&d, &d).sqrt()))
            }
            Gl::Normalize => {
                let x = floats(v[0])?;
                let length = dot(&x, &x).sqrt();
                Ok(vector(x.iter().map(|c| c / length)))
            }
            Gl::Cross => {
                let (x, y) = (floats(v[0])?, floats(v[1])?);
                Ok(vector([x[1] * y[2] - y[1] * x[2], x[2] * y[0] - y[2] * x[0], x[0] * y[1] - y[0] * x[1]]))
            }
            Gl::Step => f2(v, |edge, x| if x < edge { 0.0 } else { 1.0 }),
            Gl::Reflect => {
                let (i, n) = (floats(v[0])?, floats(v[1])?);
                let twice = 2.0 * dot(&n, &i);
                Ok(vector(i.iter().zip(&n).map(|(i, n)| i - twice * n)))
            }
            Gl::Refract => {
                let (i, n, eta) = (floats(v[0])?, floats(v[1])?, float(v[2])?);
                let d = dot(&n, &i);
                let k = 1.0 - eta * eta * (1.0 - d * d);
                // k < 0: the ray does not pass (total internal reflection).
                let along = eta * d + k.sqrt();
                Ok(vector(i.iter().zip(&n).map(|(i, n)| if k < 0.0 { 0.0 } else { eta * i - along * n })))
            }
            Gl::SAbs => each(v, &|x| Ok(Value::U((uint(x[0])? as i32).wrapping_abs() as u32))),
            Gl::UMax => u2(v, |x, y| if y > x { y } else { x }),
            Gl::UMin => u2(v, |x, y| if y < x { y } else { x }),
            // clamp(x, low, high) is min(max(x, low), high).
            Gl::SClamp => each(v, &|x| {
                let (x, low, high) = (uint(x[0])? as i32, uint(x[1])? as i32, uint(x[2])? as i32);
                let raised = if x < low { low } else { x };
                Ok(Value::U((if high < raised { high } else { raised }) as u32))
            }),
            Gl::UClamp => each(v, &|x| {
                let (x, low, high) = (uint(x[0])?, uint(x[1])?, uint(x[2])?);
                let raised = if x < low { low } else { x };
                Ok(Value::U(if high < raised { high } else { raised }))
            }),
            Gl::UnpackHalf2x16 => {
                let word = uint(v[0])?;
                Ok(vector([half(word & 0xFFFF), half(word >> 16)]))
            }
            op => unsupported(format!("GLSL.std.450 {op:?}")),
        }
    }
}
