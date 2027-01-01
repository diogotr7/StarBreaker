//! Pixel inputs that a geometry shader makes for each triangle (WOR-1122).
//!
//! [`reads`] says whether the graph of a material, with the material's
//! values, still reads one of them (`select::ShaderSource::per_triangle_leaves`).
//! The graph has no input for a value of each triangle, so such a material
//! gets the refusal [`reason`] (cause `per_vertex_value`). A material whose
//! values fold that part of the shader away keeps its graph (UIMesh
//! `%VERT_DOTS` with every dot radius 0). The check runs before the normal
//! specialization so that another leaf of the same dead code (the instance
//! matrix of the wireframe) cannot hide it. The same probe finds a value that
//! the engine sets at run time (`Table::runtime_values`, WOR-1130), and
//! [`vertex_texture_refusal`] uses it for a value that a vertex shader reads
//! from a texture (WOR-1335).

use std::collections::{BTreeMap, BTreeSet};

use starbreaker_shadergraph::graph::{Deriv, Graph, Kind, NodeId};
use starbreaker_shadergraph::variant::{Binding, Live, LiveClass, Unpack, specialize};

use super::passes::alpha_leaf;
use super::select::{GEOMETRY_STAGE, vertex_texture_reason};

/// The refusal of a graph that reads `leaf`.
pub(crate) fn reason(leaf: &str) -> String {
    format!("{GEOMETRY_STAGE}{leaf}), which the graph has no input for")
}

/// The first leaf of `leaves` that the graph still reads with the values of
/// `binding`. Every other leaf without an input is let through, so only these
/// leaves can stop the probe.
pub(crate) fn reads(graph: &Graph, roots: &[NodeId], binding: &dyn Binding, leaves: &BTreeSet<String>) -> Option<String> {
    if leaves.is_empty() {
        return None;
    }
    let probe = Probe { inner: binding, leaves };
    let err = specialize(graph, roots, &probe).err()?.to_string();
    leaves.iter().find(|leaf| err.contains(&reason(leaf))).cloned()
}

/// The refusal of a graph that, with the values of `binding`, still reads a
/// pixel input that a vertex shader reads from a texture (WOR-1335): `pixel`
/// and `alpha` map each such leaf of the main and alpha pass to its textures,
/// and the alpha leaves get the alpha-pass `prefix` ([`alpha_leaf`]).
pub(crate) fn vertex_texture_refusal(
    graph: &Graph,
    roots: &[NodeId],
    binding: &dyn Binding,
    pixel: &BTreeMap<String, Vec<String>>,
    alpha: Option<&BTreeMap<String, Vec<String>>>,
    prefix: &str,
) -> Option<String> {
    let mut textured = pixel.clone();
    if let Some(alpha) = alpha {
        textured.extend(alpha.iter().map(|(leaf, t)| (alpha_leaf(prefix, leaf), t.clone())));
    }
    let leaves: BTreeSet<String> = textured.keys().cloned().collect();
    let leaf = reads(graph, roots, binding, &leaves)?;
    Some(vertex_texture_reason(&textured[&leaf]))
}

/// `inner`, except that each of `leaves` has no value and no input.
struct Probe<'a> {
    inner: &'a dyn Binding,
    leaves: &'a BTreeSet<String>,
}

impl Binding for Probe<'_> {
    fn external(&self, leaf: &str) -> bool {
        !self.leaves.contains(leaf) && self.inner.external(leaf)
    }
    fn constant(&self, leaf: &str) -> Option<f32> {
        self.inner.constant(leaf).filter(|_| !self.leaves.contains(leaf))
    }
    fn product(&self, leaf: &str) -> Option<[String; 2]> {
        self.inner.product(leaf)
    }
    fn uv_affine(&self, leaf: &str) -> Option<[f32; 5]> {
        self.inner.uv_affine(leaf)
    }
    fn uv_affine_cells(&self, leaf: &str) -> Option<starbreaker_shadergraph::vertex::AffineCells> {
        self.inner.uv_affine_cells(leaf)
    }
    fn of_object(&self, leaf: &str) -> Option<starbreaker_shadergraph::vertex::ObjectExpr> {
        self.inner.of_object(leaf).filter(|_| !self.leaves.contains(leaf))
    }
    fn picture(&self, leaf: &str) -> Option<starbreaker_shadergraph::picture::PictureInput> {
        self.inner.picture(leaf)
    }
    fn dither(&self, leaf: &str) -> Option<f32> {
        self.inner.dither(leaf)
    }
    fn moving(&self, leaf: &str) -> Option<starbreaker_shadergraph::time::TimeExpr> {
        self.inner.moving(leaf)
    }
    fn packed_word(&self, leaf: &str) -> bool {
        self.inner.packed_word(leaf)
    }
    fn flag_input(&self, leaf: &str) -> bool {
        self.inner.flag_input(leaf) && !self.leaves.contains(leaf)
    }
    fn view_field(&self, leaf: &str, shift: u32, width: u32) -> Option<String> {
        self.inner.view_field(leaf, shift, width).filter(|_| !self.leaves.contains(leaf))
    }
    fn number_field(&self, leaf: &str, shift: u32, width: u32) -> Option<String> {
        self.inner.number_field(leaf, shift, width).filter(|input| !self.leaves.contains(leaf) && !self.leaves.contains(input))
    }
    fn object_float(&self, leaf: &str, shift: u32, width: u32, unpack: Unpack) -> Option<String> {
        self.inner.object_float(leaf, shift, width, unpack).filter(|input| !self.leaves.contains(leaf) && !self.leaves.contains(input))
    }
    fn value(&self, kind: Kind, leaf: &str) -> Option<u32> {
        if self.leaves.contains(leaf) {
            return None;
        }
        self.inner.value(kind, leaf)
    }
    fn no_value_reason(&self, leaf: &str) -> Option<String> {
        // A leaf that the graph reads as an integer is asked for its value,
        // not its input: its refusal names it too (WOR-1335).
        if self.leaves.contains(leaf) {
            return Some(reason(leaf));
        }
        self.inner.no_value_reason(leaf)
    }
    fn live(&self, leaf: &str, field: Option<(u32, u32)>, unpack: Unpack) -> Result<Live, String> {
        if self.leaves.contains(leaf) {
            return Err(reason(leaf));
        }
        // Any other leaf: an input, so that only `leaves` refuse. One with a
        // material value folds by the zero rule, as with a rule of its own.
        let kind = if field.is_some() { Kind::I } else { Kind::F };
        let foldable = self.inner.value(kind, leaf).is_some();
        Ok(self.inner.live(leaf, field, unpack).unwrap_or_else(|_| Live {
            name: leaf.to_owned(),
            component: None,
            class: LiveClass::Parameter,
            foldable,
            sqrt: false,
        }))
    }
    fn constant_texture(&self, image: &str) -> Option<[f32; 4]> {
        self.inner.constant_texture(image)
    }
    fn constant_channel(&self, image: &str, channel: u8) -> Option<f32> {
        self.inner.constant_channel(image, channel)
    }
    fn derivative(&self) -> Option<f32> {
        self.inner.derivative()
    }
    fn derivative_input(&self, which: Deriv, leaf: &str) -> Option<String> {
        self.inner.derivative_input(which, leaf)
    }
    fn structural(&self, leaf: &str) -> bool {
        self.inner.structural(leaf)
    }
    fn packed_float(&self, leaf: &str) -> bool {
        self.inner.packed_float(leaf)
    }
    fn array_image(&self, image: &str, index: u32) -> Option<String> {
        self.inner.array_image(image, index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use starbreaker_shadergraph::graph::ScalarOp;

    /// Synthetic names: `in.` leaves are mesh inputs, `mat.radius` has the
    /// material value `radius`, every other leaf has no rule.
    struct Demo {
        radius: f32,
    }

    impl Binding for Demo {
        fn external(&self, leaf: &str) -> bool {
            leaf.starts_with("in.")
        }
        fn value(&self, kind: Kind, leaf: &str) -> Option<u32> {
            (kind == Kind::F && leaf == "mat.radius").then(|| self.radius.to_bits())
        }
        fn live(&self, leaf: &str, _: Option<(u32, u32)>, _: Unpack) -> Result<Live, String> {
            Err(format!("input without a rule: {leaf}"))
        }
        fn constant_texture(&self, _: &str) -> Option<[f32; 4]> {
            None
        }
    }

    /// `uv + (radius > 0 ? tri * world : 0)`: the dots of a triangle corner,
    /// as UIMesh `%VERT_DOTS` with an instance matrix that has no rule.
    fn graph() -> (Graph, Vec<NodeId>) {
        let mut g = Graph::new();
        let (tri, world) = (g.leaf(Kind::F, "in.tri"), g.leaf(Kind::F, "inst.world"));
        let (radius, uv, zero) = (g.leaf(Kind::F, "mat.radius"), g.leaf(Kind::F, "in.uv"), g.float(0.0));
        let corner = g.op(ScalarOp::Mul, &[tri, world]);
        let on = g.op(ScalarOp::FGt, &[radius, zero]);
        let dots = g.select(on, corner, zero);
        let out = g.op(ScalarOp::Add, &[uv, dots]);
        (g, vec![out])
    }

    #[test]
    fn a_live_triangle_value_is_found_also_behind_a_leaf_without_a_rule() {
        let (g, roots) = graph();
        let leaves = BTreeSet::from(["in.tri".to_owned()]);
        assert_eq!(reads(&g, &roots, &Demo { radius: 1.0 }, &leaves).as_deref(), Some("in.tri"));
        // The normal specialization stops at the instance matrix first.
        let err = specialize(&g, &roots, &Demo { radius: 1.0 }).unwrap_err().to_string();
        assert!(err.contains("inst.world"), "{err}");
    }

    #[test]
    fn a_triangle_value_that_the_material_folds_away_is_not_read() {
        let (g, roots) = graph();
        let leaves = BTreeSet::from(["in.tri".to_owned()]);
        assert_eq!(reads(&g, &roots, &Demo { radius: 0.0 }, &leaves), None);
        assert_eq!(reads(&g, &roots, &Demo { radius: 1.0 }, &BTreeSet::new()), None);
    }

    /// WOR-1335: a leaf that the graph reads as an integer (a `uint` of a
    /// run-time buffer, Organic `SurfaceParamsBuffer` `isZUp`) is found too:
    /// the specialization asks for its value, not for an input.
    #[test]
    fn a_leaf_read_as_an_integer_is_found() {
        let mut g = Graph::new();
        let (flag, zero) = (g.leaf(Kind::I, "rt.flag"), g.constant(Kind::I, 0));
        let on = g.op(ScalarOp::IEq, &[flag, zero]);
        let (uv, one, fzero) = (g.leaf(Kind::F, "in.uv"), g.float(1.0), g.float(0.0));
        let chosen = g.select(on, one, fzero);
        let out = g.op(ScalarOp::Add, &[uv, chosen]);
        let leaves = BTreeSet::from(["rt.flag".to_owned()]);
        assert_eq!(reads(&g, &[out], &Demo { radius: 1.0 }, &leaves).as_deref(), Some("rt.flag"));
    }

    /// `uv + (blend > 0 ? ground : 0)`, with `blend` the material value
    /// `mat.radius` of [`Demo`]: a terrain blend whose ground value a vertex
    /// shader reads from a texture (WOR-1335). Synthetic names.
    fn blend_graph(ground: &str) -> (Graph, Vec<NodeId>) {
        let mut g = Graph::new();
        let (ground, blend) = (g.leaf(Kind::F, ground), g.leaf(Kind::F, "mat.radius"));
        let (uv, zero) = (g.leaf(Kind::F, "in.uv"), g.float(0.0));
        let on = g.op(ScalarOp::FGt, &[blend, zero]);
        let mixed = g.select(on, ground, zero);
        let out = g.op(ScalarOp::Add, &[uv, mixed]);
        (g, vec![out])
    }

    #[test]
    fn a_vertex_texture_value_is_refused_only_when_the_material_reads_it() {
        let textured = BTreeMap::from([("in.ground".to_owned(), vec!["TexB".to_owned(), "TexA".to_owned()])]);
        let (g, roots) = blend_graph("in.ground");
        let reason = vertex_texture_refusal(&g, &roots, &Demo { radius: 1.0 }, &textured, None, "in.").unwrap();
        assert_eq!(reason, vertex_texture_reason(&textured["in.ground"]));
        assert_eq!(vertex_texture_refusal(&g, &roots, &Demo { radius: 0.0 }, &textured, None, "in."), None);
    }

    #[test]
    fn a_vertex_texture_value_of_the_alpha_pass_is_found_under_its_prefixed_leaf() {
        let textured = BTreeMap::from([("in.ground".to_owned(), vec!["TexA".to_owned()])]);
        let (g, roots) = blend_graph("in.alpha_pass.ground");
        let none = BTreeMap::new();
        let reason = vertex_texture_refusal(&g, &roots, &Demo { radius: 1.0 }, &none, Some(&textured), "in.");
        assert_eq!(reason, Some(vertex_texture_reason(&textured["in.ground"])));
        // Without the alpha map, the prefixed leaf is an ordinary mesh input.
        assert_eq!(vertex_texture_refusal(&g, &roots, &Demo { radius: 1.0 }, &none, None, "in."), None);
    }
}
