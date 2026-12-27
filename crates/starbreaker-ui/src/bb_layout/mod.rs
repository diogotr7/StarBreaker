//! BuildingBlocks layout engine — resolves authored positions/sizing/flex/
//! anchor/padding into per-node layout rects, including the screen-aspect
//! fit branches (cover/fill/letterbox) for RTT screens. Flex line maths
//! (grow wrapping, min/max limits, line cross slots) lives in `flex_lines`;
//! the uniform scale of an `aspectOverrides*` canvas nested in a partial slot
//! lives in `nested_canvas`.
//!
//! Implementation is split across three sibling modules (converted from the
//! former `include!`-spliced `engine_parts/*.part` chunks — review F1, ledger
//! 104); the public surface is glob re-exported so call sites are unchanged.

mod debug_draw;
mod flex_lines;
mod nested_canvas;
mod size_bounds;
mod text_intrinsic;
mod engine_01;
mod engine_02;
mod engine_03;
mod rtt_stage;

pub(crate) use debug_draw::*;
pub(crate) use flex_lines::*;
pub(crate) use nested_canvas::{mark_nested_canvas, nested_canvas_scale, NESTED_CANVAS_KEY};
pub(crate) use size_bounds::*;
pub use rtt_stage::{RttStage, metre_scene_to_canvas_units};
pub(crate) use text_intrinsic::*;
pub use engine_01::*;
// engines 02-03 currently export no `pub` items — their cross-module surface
// is `pub(crate)`; widen a glob to `pub use` if one ever gains public API.
// The later globs are unused TODAY (modules depend earlier-only) but define
// the namespace `use super::*` resolves against.
#[allow(unused_imports)]
pub(crate) use engine_02::*;
#[allow(unused_imports)]
pub(crate) use engine_03::*;

#[cfg(test)]
mod tests_size_bounds;
