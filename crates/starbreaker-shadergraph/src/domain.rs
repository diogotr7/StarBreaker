//! The domain stage of a tessellated pass: what each input of its pixel
//! shader is.
//!
//! In a pass with tessellation the vertex shader feeds the hull shader, the
//! hull shader feeds the domain shader, and the domain shader feeds the
//! pixel shader. The domain shader reads each output of the three control
//! points of a patch (`in.var.<name>[k]`) and the location in the patch (the
//! built-in `TessCoord`), and mostly mixes the three by that location.
//!
//! [`classify_tessellated`] names the outputs of the domain shader as
//! [`crate::vertex::classify`] names those of a vertex shader: on the same
//! probe vertices, at a corner of the patch. [`compose`] puts the domain
//! graph on the vertex graph there: each control point is the probe vertex,
//! and the location is (1, 0, 0). A mix at a corner folds to the value of
//! the vertex stage (`x * 1 + y * 0 + z * 0` is `x`), so a name that
//! `classify` finds by form stays. What the domain shader adds (a
//! displacement, a position made again) stays too.
//!
//! What this assumes, and does not read from the shaders:
//!
//! - The hull shader passes each control point through: its output `<name>`
//!   is the vertex output `<name>`. (The game source of the passes that use
//!   this has `return inputPatch[uCPID];`, as `OrganicHS`.) The hull and the
//!   domain shader link by location, and the vertex and the hull shader too,
//!   but the hull shader can number them differently, so they match by name.
//! - A texture that the domain shader reads is 0, as in the vertex probe.
//!   A texture that the *vertex* shader reads stops the probe, except in
//!   [`probe_tessellated_with_vertex_textures`], the last fallback (the twin of
//!   [`Probed::with_vertex_textures`]): each output that reads one is
//!   [`crate::vertex::Component::VertexTexture`]. Organic
//!   `%PLANET_DRIVEN_SHADING` with a displacement reads the planet's colour
//!   tables in its vertex shader (WOR-4771).
//!
//! The export index of `starbreaker-3d` does not see a change here: a change
//! to what [`classify_tessellated`] gives needs a new `SELECT_VERSION` in
//! `starbreaker-3d/src/shader_graph/select.rs`.

use std::collections::{BTreeMap, HashMap};

use rspirv::spirv::BuiltIn;

use crate::Error;
use crate::graph::{Graph, NodeId, Op};
use crate::module::Module;
use crate::translate::{Translation, translate};
use crate::vertex::{Probed, VertexLayout, supported};

/// The outputs of the domain shader `domain` that the vertex shader `vertex`
/// feeds, or nothing if `vertex` is not the shader of a static mesh.
pub fn classify_tessellated(vertex: &Module, domain: &Module) -> Result<Option<VertexLayout>, Error> {
    Ok(probe_tessellated(vertex, domain)?.map(|p| p.layout()))
}

/// The domain shader `domain` that the vertex shader `vertex` feeds, ready
/// to probe, or nothing if `vertex` is not the shader of a static mesh.
pub fn probe_tessellated(vertex: &Module, domain: &Module) -> Result<Option<Probed>, Error> {
    let Some(stage) = Probed::new(vertex)? else { return Ok(None) };
    on_corner(stage, domain, translate(domain)?).map(Some)
}

/// [`probe_tessellated`] for a vertex shader that can also read textures
/// ([`Probed::with_vertex_textures`]). Nothing too for a shader of the pair
/// that the translator does not support yet.
pub fn probe_tessellated_with_vertex_textures(vertex: &Module, domain: &Module) -> Result<Option<Probed>, Error> {
    let Some(stage) = Probed::with_vertex_textures(vertex)? else { return Ok(None) };
    let Some(translated) = supported(translate(domain))? else { return Ok(None) };
    on_corner(stage, domain, translated).map(Some)
}

/// The domain shader `domain` (`translated`) after the vertex stage `stage`.
fn on_corner(stage: Probed, domain: &Module, translated: Translation) -> Result<Probed, Error> {
    stage.with_domain(domain, |graph, vertex| {
        compose(graph, vertex, &translated.graph, &translated.outputs).map_err(Error::Malformed)
    })
}

/// The value of an input leaf of the domain shader at corner 0 of a patch
/// whose three control points are the outputs `vertex` (in `graph`).
fn corner_leaf(graph: &mut Graph, vertex: &BTreeMap<String, Vec<NodeId>>, name: &str) -> Result<Option<NodeId>, String> {
    let location = format!("builtin.{}.", BuiltIn::TessCoord as u32);
    if let Some(axis) = name.strip_prefix(&location) {
        return Ok(Some(graph.float(if axis == "x" { 1.0 } else { 0.0 })));
    }
    let Some(rest) = name.strip_prefix("in.var.") else { return Ok(None) };
    let missing = || format!("the domain shader reads {name}, and no vertex output gives it");
    let (var, rest) = rest.split_once('[').ok_or_else(missing)?;
    let (_, component) = rest.split_once(']').ok_or_else(missing)?;
    let index = match component {
        "" => 0,
        c => c.strip_prefix('.').and_then(|c| "xyzw".find(c).filter(|_| c.len() == 1)).ok_or_else(missing)?,
    };
    let scalars = vertex.get(&format!("out.var.{var}")).ok_or_else(missing)?;
    scalars.get(index).copied().map(Some).ok_or_else(missing)
}

/// The outputs of the domain graph `domain` (outputs `domain_outputs`), put
/// on `graph` at corner 0 of a patch whose control points are the vertex
/// outputs `vertex`. Each other leaf of the domain graph (a uniform) is the
/// leaf of the same name in `graph`.
pub(crate) fn compose(
    graph: &mut Graph,
    vertex: &BTreeMap<String, Vec<NodeId>>,
    domain: &Graph,
    domain_outputs: &BTreeMap<String, Vec<NodeId>>,
) -> Result<BTreeMap<String, Vec<NodeId>>, String> {
    let roots: Vec<NodeId> = domain_outputs.values().flatten().copied().collect();
    let mut map: HashMap<NodeId, NodeId> = HashMap::new();
    for n in domain.live(&roots) {
        let node = domain.node(n);
        let args: Vec<NodeId> = node.args.iter().map(|a| map[a]).collect();
        let new = match &node.op {
            Op::Const(bits) => graph.constant(node.kind, *bits),
            Op::Leaf(name) => match corner_leaf(graph, vertex, name)? {
                Some(id) => id,
                None => graph.leaf(node.kind, name),
            },
            Op::Field { leaf, .. } if leaf.starts_with("in.var.") => {
                return Err(format!("the domain shader reads bits of the control point input {leaf}"));
            }
            Op::Field { leaf, shift, width } => graph.bit_field(leaf, *shift, *width),
            Op::Tex(read) => {
                let (coords, extra) = args.split_at(read.coords as usize);
                graph.tex(read.clone(), coords, extra.first().copied())
            }
            Op::TexChannel(c) => graph.tex_channel(args[0], *c),
            Op::Select => graph.select(args[0], args[1], args[2]),
            Op::Deriv(which) => graph.deriv(*which, args[0]),
            Op::Scalar(op) => graph.op(*op, &args),
        };
        map.insert(n, new);
    }
    Ok(domain_outputs.iter().map(|(name, scalars)| (name.clone(), scalars.iter().map(|s| map[s]).collect())).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{Kind, ScalarOp};

    /// The outputs of a synthetic vertex stage: `out.var.UV` (two scalars) and
    /// `out.var.SHADE` (one), in the graph `g`.
    fn vertex_outputs(g: &mut Graph) -> BTreeMap<String, Vec<NodeId>> {
        let (u, v) = (g.leaf(Kind::F, "in.var.TEXCOORD0.x"), g.leaf(Kind::F, "in.var.TEXCOORD0.y"));
        let scale = g.leaf(Kind::F, "PER_MATERIAL.Tint");
        let shade = g.op(ScalarOp::Mul, &[u, scale]);
        BTreeMap::from([("out.var.UV".to_owned(), vec![u, v]), ("out.var.SHADE".to_owned(), vec![shade])])
    }

    /// A domain stage that mixes each input of the three control points by
    /// the domain location, and adds a uniform to one of them.
    fn domain_stage() -> (Graph, BTreeMap<String, Vec<NodeId>>) {
        let mut d = Graph::new();
        let w = ["x", "y", "z"].map(|c| d.leaf(Kind::F, &format!("builtin.{}.{c}", BuiltIn::TessCoord as u32)));
        let mix = |d: &mut Graph, leaf: &dyn Fn(usize) -> String| {
            let terms: Vec<NodeId> = (0..3)
                .map(|k| {
                    let x = d.leaf(Kind::F, &leaf(k));
                    d.op(ScalarOp::Mul, &[x, w[k]])
                })
                .collect();
            let sum = d.op(ScalarOp::Add, &[terms[0], terms[1]]);
            d.op(ScalarOp::Add, &[sum, terms[2]])
        };
        let u = mix(&mut d, &|k| format!("in.var.UV[{k}].x"));
        let v = mix(&mut d, &|k| format!("in.var.UV[{k}].y"));
        let shade = mix(&mut d, &|k| format!("in.var.SHADE[{k}]"));
        let offset = d.leaf(Kind::F, "PER_MATERIAL.Offset");
        let moved = d.op(ScalarOp::Add, &[v, offset]);
        (d, BTreeMap::from([("out.var.UV".to_owned(), vec![u, moved]), ("out.var.SHADE".to_owned(), vec![shade])]))
    }

    #[test]
    fn the_domain_stage_at_a_corner_gives_the_vertex_outputs_again() {
        let mut g = Graph::new();
        let vertex = vertex_outputs(&mut g);
        let (domain, domain_outputs) = domain_stage();
        let out = compose(&mut g, &vertex, &domain, &domain_outputs).unwrap();
        // The same nodes as the vertex stage, so a name found by form (a
        // product of uniforms) stays.
        assert_eq!(out["out.var.UV"][0], vertex["out.var.UV"][0]);
        assert_eq!(out["out.var.SHADE"], vertex["out.var.SHADE"]);
        // What the domain stage adds stays too.
        let offset = g.leaf(Kind::F, "PER_MATERIAL.Offset");
        let moved = g.op(ScalarOp::Add, &[vertex["out.var.UV"][1], offset]);
        assert_eq!(out["out.var.UV"][1], moved);
    }

    #[test]
    fn a_domain_input_that_no_vertex_output_gives_is_an_error() {
        let mut g = Graph::new();
        let mut vertex = vertex_outputs(&mut g);
        vertex.remove("out.var.SHADE");
        let (domain, domain_outputs) = domain_stage();
        let err = compose(&mut g, &vertex, &domain, &domain_outputs).unwrap_err();
        assert!(err.contains("in.var.SHADE[0]"), "{err}");
    }

    /// The component of a UV output that is the input plus the texel of
    /// `HeightMap`, in a probe whose vertex shader reads `vertex_textures`.
    fn component_with_texture(vertex_textures: &[&str]) -> crate::vertex::Component {
        use crate::graph::{TexMode, TexRead};
        use crate::vertex::Stream;
        let mut g = Graph::new();
        let u = g.leaf(Kind::F, "in.var.TEXCOORD0.x");
        let read = TexRead { image: "HeightMap".into(), sampler: "S".into(), mode: TexMode::Lod, coords: 2 };
        let lod = g.float(0.0);
        let tex = g.tex(read, &[u, u], Some(lod));
        let height = g.tex_channel(tex, 0);
        let out = g.op(ScalarOp::Add, &[u, height]);
        let outputs = BTreeMap::from([("out.var.UV".to_owned(), vec![out])]);
        let locations = BTreeMap::from([("out.var.UV".to_owned(), 0)]);
        let streams = vec![("in.var.TEXCOORD0".to_owned(), Stream::Uv)];
        let textured = vertex_textures.iter().map(|name| name.to_string()).collect();
        Probed::from_parts(g, outputs, locations, streams, textured).layout().outputs[&0][0].clone()
    }

    /// WOR-1335: a texture that only the domain shader reads (a height map
    /// that moves the UV) reads 0, also when the vertex shader reads another
    /// texture (WOR-4771). One that the vertex shader reads names the output.
    #[test]
    fn only_a_texture_of_the_vertex_stage_is_a_vertex_texture_value() {
        use crate::vertex::Component;
        for vertex_textures in [&[][..], &["ColorTable"]] {
            let component = component_with_texture(vertex_textures);
            assert!(!matches!(component, Component::VertexTexture(_)), "{vertex_textures:?}: {component:?}");
        }
        let component = component_with_texture(&["HeightMap"]);
        assert!(matches!(&component, Component::VertexTexture(read) if read == &["HeightMap"]), "{component:?}");
    }
}
