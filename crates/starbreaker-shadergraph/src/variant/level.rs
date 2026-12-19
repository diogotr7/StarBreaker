//! The implicit detail level of a texture read, made explicit (WOR-2664).
//!
//! A read with an implicit level ([`TexMode::Auto`]) lets the GPU select the
//! mip level from the screen derivatives of its coordinates. When the table
//! gives the exact pixel derivative of each coordinate
//! ([`Binding::pixel_derivative`](super::Binding::pixel_derivative)),
//! [`implicit_level`] builds that level as graph arithmetic with the
//! isotropic rule of the GPU (the rule that the HairPBR shader's own
//! `CalcMipLevel` copies):
//!
//! `level = 0.5 * log2(max(|d(uv)/dx * size|^2, |d(uv)/dy * size|^2))`
//!
//! A read with a bias ([`TexMode::Bias`]) gets the same level plus its bias,
//! as the GPU adds it (the HairPBR card opacity read biases its level by the
//! view angle).
//!
//! The read becomes a [`TexMode::Footprint`] read: its level is relative to
//! a texture one texel wide. The width term is left out and the height
//! enters as the ratio `height / width`, so the graph (and the variant key,
//! which records the ratio) does not change with the texture's size. The
//! reader adds `log2` of the width of the image it has, so the level stays
//! right for an export that writes a smaller mip of the file.

use super::{Rules, pixel_derivative};
use crate::Error;
use crate::graph::{Deriv, Graph, NodeId, ScalarOp, TexMode, TexRead};

/// The footprint level of `read` at `coords` (nodes of `out`; `extra` is
/// the level operand of the read, the bias of a bias read), or `None` to
/// keep the read as it is: a read that is not a plain 2-D implicit or bias
/// read, a coordinate with no pixel derivative, coordinates that do not move
/// across the screen, or a texture with no known size.
pub(super) fn implicit_level(out: &mut Graph, rules: &mut dyn Rules, read: &TexRead, coords: &[NodeId], extra: Option<NodeId>) -> Result<Option<NodeId>, Error> {
    let bias = match (read.mode, extra) {
        (TexMode::Auto, _) => None,
        (TexMode::Bias, Some(bias)) => Some(bias),
        _ => return Ok(None),
    };
    if coords.len() != 2 {
        return Ok(None);
    }
    let mut derivatives = Vec::new();
    for which in [Deriv::Dx, Deriv::Dy] {
        for &c in coords {
            match pixel_derivative(out, rules, which, c)? {
                Some(d) => derivatives.push(d),
                None => return Ok(None),
            }
        }
    }
    if derivatives.iter().all(|&d| out.const_bits(d) == Some(0.0f32.to_bits())) {
        return Ok(None);
    }
    let Some((width, height)) = rules.texture_size(&read.image) else { return Ok(None) };
    let ratio = out.float(height as f32 / width as f32);
    let lengths: Vec<NodeId> = derivatives
        .chunks(2)
        .map(|d| {
            let dv = out.op(ScalarOp::Mul, &[d[1], ratio]);
            let uu = out.op(ScalarOp::Mul, &[d[0], d[0]]);
            let vv = out.op(ScalarOp::Mul, &[dv, dv]);
            out.op(ScalarOp::Add, &[uu, vv])
        })
        .collect();
    let longest = out.op(ScalarOp::Max, &lengths);
    let log = out.op(ScalarOp::Log2, &[longest]);
    let half = out.float(0.5);
    let level = out.op(ScalarOp::Mul, &[log, half]);
    Ok(Some(match bias {
        Some(bias) => out.op(ScalarOp::Add, &[level, bias]),
        None => level,
    }))
}
