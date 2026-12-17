//! Canonical IR renderer/compositor — rasterises a `UiIrDocument` (fills,
//! borders, SVG/bitmap assets, text, holograms) into the final screen image.
//!
//! Implementation is split across two sibling modules (converted from the
//! former `include!`-spliced `engine_parts/*.part` chunks — review F1, ledger
//! 104); the public surface is glob re-exported so call sites are unchanged.
//! `radial_bend` draws `radialTransform` (curvature axis Z) subtrees on their arc;
//! `radar_collect` reads the radar spokes and heading tape from the IR nodes;
//! `text_colour` resolves a text style's glyph colour.

mod clip_composite;
mod engine_01;
mod fill_primitives;
mod radar_collect;
mod radial_bend;
mod text_colour;
mod text_secondary;
mod engine_02;

pub use engine_01::*;
pub(crate) use clip_composite::*;
pub(crate) use fill_primitives::*;
pub(crate) use radar_collect::*;
pub(crate) use text_colour::*;
pub(crate) use text_secondary::*;
// engine_02 currently exports no `pub` items — its cross-module surface is
// `pub(crate)`; widen to `pub use` if it ever gains public API.
pub(crate) use engine_02::*;
