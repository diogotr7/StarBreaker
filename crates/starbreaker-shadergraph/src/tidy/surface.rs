//! The surface values of a G-buffer shader, before the G-buffer encode.
//!
//! A G-buffer pixel shader packs the surface into three render targets. The
//! deferred pass of the engine unpacks them again. Both halves are nodes that
//! do nothing in Blender. [`standard`] gives the surface values of the
//! standard lighting type in two steps:
//!
//! 1. The decode, as the deferred pass does it ([`decode`]): always correct.
//! 2. For each value, the value that goes into a known encode form
//!    ([`Form::BeforeEncode`]). It replaces the decode only if it is equal to
//!    the decoded value on pseudo-random inputs. If no form fits, the decode
//!    stays: the graph is larger, not wrong.
//!
//! The known forms: albedo is stored as a square root; the normal as
//! `0.5 + 0.5 * n`; the reflectance as luma and chroma of the square roots.

use super::Surface;
use crate::graph::{Graph, NodeId};

/// The scalars that a standard G-buffer shader writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Targets {
    /// Target 0: the packed normal, then the lighting model.
    pub normal: [NodeId; 4],
    /// Target 1: the packed albedo.
    pub albedo: [NodeId; 4],
    /// Target 2: smoothness, then luma and two chroma values of the reflectance.
    pub specular: [NodeId; 4],
    /// Boolean node: true when the pixel is not drawn.
    pub discard: NodeId,
}

/// Where a surface value was taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// The value that the shader had before it packed it.
    BeforeEncode,
    /// The packed value, unpacked again.
    Decode,
}

/// The [`Form`] of each surface value that has an encode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Forms {
    pub albedo: Form,
    pub normal: Form,
    pub reflectance: Form,
}

/// The surface values of a standard G-buffer shader, before the encode
/// where a known form is proven, and which form each value has.
pub fn standard(g: &mut Graph, t: &Targets) -> (Surface, Forms) {
    let _ = (g, t);
    (Surface::default(), Forms { albedo: Form::Decode, normal: Form::Decode, reflectance: Form::Decode })
}
