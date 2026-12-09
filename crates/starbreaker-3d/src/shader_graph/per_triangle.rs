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
//! the engine sets at run time (`Table::runtime_values`, WOR-1130).

use std::collections::BTreeSet;

use starbreaker_shadergraph::graph::{Deriv, Graph, Kind, NodeId};
use starbreaker_shadergraph::variant::{Binding, Live, LiveClass, Unpack, specialize};

use super::select::GEOMETRY_STAGE;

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
    fn moving(&self, leaf: &str) -> Option<starbreaker_shadergraph::time::TimeExpr> {
        self.inner.moving(leaf)
    }
    fn packed_word(&self, leaf: &str) -> bool {
        self.inner.packed_word(leaf)
    }
    fn view_field(&self, leaf: &str, shift: u32, width: u32) -> Option<String> {
        self.inner.view_field(leaf, shift, width).filter(|_| !self.leaves.contains(leaf))
    }
    fn value(&self, kind: Kind, leaf: &str) -> Option<u32> {
        if self.leaves.contains(leaf) {
            return None;
        }
        self.inner.value(kind, leaf)
    }
    fn no_value_reason(&self, leaf: &str) -> Option<String> {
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
}
