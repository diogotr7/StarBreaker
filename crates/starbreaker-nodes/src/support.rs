//! What this crate can write now: [`refusal`].
//!
//! A refused graph is no error. The slot gets no mark, and the add-on builds the material.

use starbreaker_shadergraph::{GraphInput, InputClass, LightingType, Op, OpKind, Ref, ShaderGraph, ValueType};

use crate::emit::View;
use crate::plan::plan_graph;

/// `sizeof(bNodeSocket.name)` without the NUL.
const SOCKET_NAME_BYTES: usize = 63;
/// The exporter's binding table gives the glow of an object this name. It is one of the object's data.
const INSTANCE_GLOW: &str = "Instance Glow";

/// Why the tree of this graph cannot be written, or `None`. The add-on builds the material then.
///
/// `palette`, `glow` and `mip images`: not ported yet. The rest is what the add-on also
/// refuses (`check_binding` in `shader_graph_plan.py`), and names that Blender cuts.
pub fn refusal(graph: &ShaderGraph) -> Option<String> {
    let inputs = || graph.inputs.iter();
    if let Some(input) = inputs().find(|input| input.class == InputClass::PaletteEntry) {
        return Some(format!("palette: input `{}`", input.name));
    }
    let is_glow = |input: &GraphInput| {
        input.name == INSTANCE_GLOW && input.class == InputClass::Parameter && input.value_type == Some(ValueType::Vector)
    };
    if inputs().any(is_glow) {
        return Some(format!("glow: input `{INSTANCE_GLOW}`"));
    }
    if graph.outputs.emission.is_some() {
        return Some("glow: output `emission`".into());
    }
    let ops = || graph.regions.iter().flat_map(|region| &region.ops).chain(&graph.ops);
    if let Some(op) = ops().find(|op| op.op == OpKind::SampleLevel) {
        return Some(format!("mip images: read `{}`", op.id));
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
    let plan = plan_graph(graph);
    let stages = plan.stages.iter().flat_map(|s| s.inputs.iter().map(|i| &i.name).chain(s.outputs.iter().map(|o| &o.name)));
    let regions = graph.regions.iter().flat_map(|r| r.inputs.iter().map(|i| &i.name).chain(r.outputs.iter().map(|o| &o.name)));
    let long = stages.chain(regions).find(|name| name.len() > SOCKET_NAME_BYTES);
    long.map(|name| format!("socket `{name}` has a name that Blender cuts"))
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
