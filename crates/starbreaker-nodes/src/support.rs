//! What this crate can write now: [`refusal`].
//!
//! A refused graph is no error. The slot gets no mark, and the add-on builds the material.

use starbreaker_shadergraph::{InputClass, LightingType, MeshAttribute, Op, OpKind, Ref, ShaderGraph};

use crate::data::fixed_groups;
use crate::material::{lighting_group_name, SURFACE_LIGHTING};
use crate::plan::plan_graph;

/// Why the tree of this graph cannot be written yet, or `None`. The add-on builds the material then.
///
/// Not yet: the palette, glow, the camera and scene inputs, mip reads, mesh steps, and a
/// surface that could be a print (its group depends on the values of the material).
pub fn refusal(graph: &ShaderGraph) -> Option<String> {
    for input in &graph.inputs {
        let supported = match input.class {
            InputClass::Parameter | InputClass::PackedField => input.name != INSTANCE_GLOW,
            InputClass::Texture | InputClass::EngineTexture => true,
            InputClass::MeshAttribute => input.attribute.is_some_and(has_attribute),
            InputClass::PaletteEntry | InputClass::View => false,
        };
        if !supported {
            return Some(format!("input `{}`", input.name));
        }
    }
    let ops = || graph.regions.iter().flat_map(|region| &region.ops).chain(&graph.ops);
    if let Some(op) = ops().find(|op| op.op == OpKind::SampleLevel) {
        return Some(format!("mip read `{}`", op.id));
    }
    let outputs = &graph.outputs;
    if outputs.emission.is_some() {
        return Some("output `emission`".into());
    }
    let lighting = outputs.lighting_type;
    if !SURFACE_LIGHTING.contains(&lighting) || !fixed_groups().groups.contains_key(&lighting_group_name(lighting)) {
        return Some(format!("lighting type {lighting:?}"));
    }
    let required = [&outputs.albedo, &outputs.normal, &outputs.smoothness, &outputs.reflectance];
    if required.iter().any(|value| value.is_none()) {
        return Some("a surface value is missing".into());
    }
    let reflectance = outputs.reflectance.as_ref()?;
    if can_be_print(lighting) && !reads_texture(reflectance, &graph.ops) {
        return Some("the reflectance reads no texture: it can be a print".into());
    }
    let plan = plan_graph(graph);
    let stages = plan.stages.iter().flat_map(|s| s.inputs.iter().map(|i| &i.name).chain(s.outputs.iter().map(|o| &o.name)));
    let regions = graph.regions.iter().flat_map(|r| r.inputs.iter().map(|i| &i.name).chain(r.outputs.iter().map(|o| &o.name)));
    let long = stages.chain(regions).find(|name| name.len() > SOCKET_NAME_BYTES);
    long.map(|name| format!("socket `{name}` has a name that Blender cuts"))
}

/// `sizeof(bNodeSocket.name)` without the NUL.
const SOCKET_NAME_BYTES: usize = 63;

/// The exporter's binding table gives the glow of an object this name. It is one of the object's data.
const INSTANCE_GLOW: &str = "Instance Glow";

/// The attributes of `emit::Body::attribute`.
fn has_attribute(attribute: MeshAttribute) -> bool {
    !attribute.is_step() && !attribute.is_pixel()
}

/// `PRINT_LIGHTING_TYPES` in `importer/to_principled.py`.
fn can_be_print(lighting: LightingType) -> bool {
    matches!(lighting, LightingType::Standard | LightingType::Cloth | LightingType::ClearCoat)
}

/// A texture read reaches `value` (`importer/translated.py`, `_is_print`).
fn reads_texture(value: &Ref, ops: &[Op]) -> bool {
    let mut todo = vec![value];
    let mut seen = Vec::new();
    while let Some(value) = todo.pop() {
        if let Ref::Op { op: id, .. } = value
            && !seen.contains(&id)
        {
            seen.push(id);
            let Some(op) = ops.iter().find(|op| op.id == *id) else { continue };
            if op.op.is_sample() {
                return true;
            }
            todo.extend(&op.args);
        }
    }
    false
}
