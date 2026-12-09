//! Stencil-only materials (WOR-1272, the owner's rule on WOR-1268): a material
//! whose pass only marks the stencil buffer is exported as invisible, as
//! NoDraw, in place of its literal graph (an opaque black surface).
//!
//! The rule is generic: the effect's global script has the tag
//! [`WRITE_STENCIL_MASK`] with the material's flags, and the selected pass
//! writes 0 to every target scalar and never discards (unlit, every root a
//! constant). The first case is ScopePBR `%MASK` (`ScopePBRMaskPS`). The
//! colour write mask is pipeline state that the shader cache does not have,
//! so "draws no colour" is the reading of the tag, not a proof.
//!
//! - [`stencil_only`]: the refusal reason of such a material, or `None`.
//! - [`record`]: the sidecar value ([`SIDECAR_FIELD`]) of that reason.

use super::Translated;

/// The field of a submaterial record of a stencil-only material:
/// `{"reason": <text>}`. The record has no `shader_graph`.
pub const SIDECAR_FIELD: &str = "stencil_only";

/// The script tag of an effect that writes the stencil mask.
pub(crate) const WRITE_STENCIL_MASK: &str = "WriteStencilMask";

/// The start of the refusal reason of a stencil-only material.
const STENCIL_ONLY: &str = "stencil only: ";

/// The reason that a material with the translated pass `translated` is
/// stencil-only, or `None`. `tags` gives the effect's script tags with the
/// material's flags; it is read only for a pass that writes nothing.
pub(super) fn stencil_only(translated: &Translated, tags: impl FnOnce() -> Vec<String>) -> Option<String> {
    if translated.lit.is_some() || translated.hair.is_some() {
        return None;
    }
    let (discard, colour) = translated.roots.split_last()?;
    let zero = 0.0f32.to_bits();
    let writes_nothing = colour.iter().all(|&n| translated.graph.const_bits(n) == Some(zero))
        && translated.graph.const_bits(*discard) == Some(0);
    if !writes_nothing || !tags().iter().any(|t| t == WRITE_STENCIL_MASK) {
        return None;
    }
    Some(format!(
        "{STENCIL_ONLY}the effect script has {WRITE_STENCIL_MASK} and the pass writes 0 to each target value \
         (it marks the stencil buffer; the colour write mask is pipeline state that the shader cache does not have)"
    ))
}

/// The value of [`SIDECAR_FIELD`] for the refusal `reason`, if it is the
/// reason of a stencil-only material.
pub(super) fn record(reason: &str) -> Option<serde_json::Value> {
    is_stencil_only(reason).then(|| serde_json::json!({ "reason": reason }))
}

/// True if the refusal `reason` is that of a stencil-only material (for the
/// survey example).
pub fn is_stencil_only(reason: &str) -> bool {
    reason.starts_with(STENCIL_ONLY)
}
