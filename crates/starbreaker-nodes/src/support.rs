//! What this crate can write now: [`refusal`], and [`card_refusal`] for a hologram card.
//!
//! A refused graph is no error. The slot gets no mark, and the add-on builds the material.

use starbreaker_shadergraph::{InputClass, LightingType, MeshAttribute, Op, OpKind, Ref, ShaderGraph};

use crate::emit::View;

/// Why the tree of this graph cannot be written, or `None`. The add-on builds the material then.
///
/// `palette`: not ported yet. The rest is what the add-on also
/// refuses (`check_binding` in `shader_graph_plan.py`).
pub fn refusal(graph: &ShaderGraph) -> Option<String> {
    let inputs = || graph.inputs.iter();
    if let Some(input) = inputs().find(|input| input.class == InputClass::PaletteEntry) {
        return Some(format!("palette: input `{}`", input.name));
    }
    if let Some(input) = inputs().find(|input| input.class == InputClass::View && View::of(input).is_none()) {
        return Some(format!("view input `{}` has no source", input.name));
    }
    let outputs = graph.outputs.values();
    let surface = outputs.iter().filter_map(|(_, _, value)| *value);
    let parts = graph.regions.iter().map(|region| (&region.ops, region.outputs.iter().map(|o| &o.value).collect()));
    if parts.chain([(&graph.ops, surface.collect())]).any(|(ops, values)| reads_more_than_seconds(graph, ops, values)) {
        return Some("the time buffer gives only `x`".into());
    }
    let lighting = graph.outputs.lighting_type;
    let missing = |name: &&&str| outputs.iter().any(|(output, _, value)| *output == **name && value.is_none());
    if let Some(name) = required_outputs(lighting).iter().find(missing) {
        return Some(format!("lighting type {lighting:?} needs the output `{name}`"));
    }
    None
}

/// Why the card of a hologram cannot be drawn with this graph, or `None`. A card is an unlit UI
/// plane, and it reads its canvas where the graph reads the vertex colour.
pub fn card_refusal(graph: &ShaderGraph) -> Option<String> {
    if let Some(reason) = refusal(graph) {
        return Some(reason);
    }
    // The caller of `Library::card_tree` does not make the mips that it reads.
    let ops = || graph.regions.iter().flat_map(|region| &region.ops).chain(&graph.ops);
    if let Some(op) = ops().find(|op| op.op == OpKind::SampleLevel) {
        return Some(format!("mip images: read `{}`", op.id));
    }
    let lighting = graph.outputs.lighting_type;
    if lighting != LightingType::Unlit {
        return Some(format!("lighting type {lighting:?}"));
    }
    let is_colour = |attribute| matches!(attribute, MeshAttribute::Color | MeshAttribute::ColorAlpha);
    let reads_colour = graph.inputs.iter().filter_map(|input| input.attribute).any(is_colour);
    (!reads_colour).then(|| "the graph reads no vertex colour".into())
}

/// The surface values that a lighting type cannot work without (`REQUIRED_OUTPUTS`).
fn required_outputs(lighting: LightingType) -> &'static [&'static str] {
    match lighting {
        LightingType::Glass => &["albedo", "normal", "smoothness", "reflectance", "specular_weight", "transmission"],
        LightingType::Unlit => &["emission"],
        LightingType::HairLobes => &[
            "albedo", "normal", "transmission", "hair_tangent", "hair_exponent", "hair_colour",
            "hair_tangent_secondary", "hair_exponent_secondary", "hair_colour_secondary",
        ],
        _ => &["albedo", "normal", "smoothness", "reflectance"],
    }
}

/// The time buffer is read other than through the `x` of a `separate` (`_check_time_components`).
fn reads_more_than_seconds(graph: &ShaderGraph, ops: &[Op], outputs: Vec<&Ref>) -> bool {
    let is_buffer = |value: &Ref| {
        matches!(value, Ref::Input { input } if graph.inputs.iter().any(|i| i.name == *input && View::of(i) == Some(View::TimeBuffer)))
    };
    let (splits, others): (Vec<&Op>, Vec<&Op>) = ops.iter().partition(|op| op.op == OpKind::Separate && is_buffer(&op.args[0]));
    others.iter().flat_map(|op| &op.args).chain(outputs).any(|value| {
        let other_part = matches!(value, Ref::Op { op, output } if output.as_deref() != Some("x") && splits.iter().any(|split| split.id == *op));
        is_buffer(value) || other_part
    })
}
