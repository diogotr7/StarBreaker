//! A material whose effect script has `WriteStencilMask` and whose selected
//! pass writes no colour draws only into the stencil buffer: the export marks
//! it `stencil_only` (invisible, as NoDraw) in place of a graph. The graphs
//! here are synthetic; their shape is that of the forward roots of an opaque
//! pass (`forward_roots`: four target scalars, then the discard).

use super::stencil::{SIDECAR_FIELD, record, stencil_only};
use super::*;

fn tags(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

/// The translation of an unlit opaque pass that writes `colour` to the four
/// scalars of its target and never discards.
fn forward(colour: [f32; 4]) -> Translated {
    let mut graph = Graph::new();
    let mut roots: Vec<NodeId> = colour.iter().map(|&c| graph.float(c)).collect();
    roots.push(graph.boolean(false));
    Translated { graph, roots, lit: None, hair: None }
}

#[test]
fn a_write_stencil_mask_pass_with_no_colour_is_stencil_only() {
    let reason = stencil_only(&forward([0.0; 4]), || tags(&["Public", "WriteStencilMask"]))
        .expect("a WriteStencilMask pass that writes 0 draws nothing");
    assert!(MissingCause::of(&reason).is_none(), "not missing data: the export knows what the game draws");
    let field = record(&reason).expect("the refusal is the stencil-only result");
    assert_eq!(field["reason"], reason);
    assert_eq!(SIDECAR_FIELD, "stencil_only");
}

#[test]
fn a_pass_without_the_script_tag_keeps_its_graph() {
    // The same black output with no stencil write is an opaque black surface.
    assert!(stencil_only(&forward([0.0; 4]), || tags(&["Public", "ClearStencilMask"])).is_none());
    assert!(record("no binding table for the family X").is_none());
}

#[test]
fn a_stencil_pass_that_writes_colour_keeps_its_graph() {
    // Synthetic nonzero colour: the pass is seen, whatever the stencil does.
    assert!(stencil_only(&forward([0.0, 0.25, 0.0, 1.0]), || tags(&["WriteStencilMask"])).is_none());
}

#[test]
fn a_sometimes_discarding_stencil_pass_keeps_its_graph() {
    // A discard that is not a constant: the rule needs every root constant.
    let mut discarding = forward([0.0; 4]);
    let leaf = discarding.graph.leaf(Kind::B, "in.var.TEXCOORD0.x");
    *discarding.roots.last_mut().unwrap() = leaf;
    assert!(stencil_only(&discarding, || tags(&["WriteStencilMask"])).is_none());
}

#[test]
fn an_always_discarding_stencil_pass_keeps_its_graph() {
    // A discard that is always true draws nothing either way, but the rule
    // is a pass that never discards (WOR-1272 review: the discard-only case).
    let mut discarding = forward([0.0; 4]);
    let always = discarding.graph.boolean(true);
    *discarding.roots.last_mut().unwrap() = always;
    assert!(stencil_only(&discarding, || tags(&["WriteStencilMask"])).is_none());
}
