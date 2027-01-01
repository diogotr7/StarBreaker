//! Synthetic UV expressions must retain their material transform on a re-probe.
use super::*;

/// The static proof (no symbolic cell): the five coefficients.
fn proof(g: &Graph, root: NodeId, streams: &[(String, Stream)], uniform: UniformValue) -> Option<[f32; 5]> {
    affine::uv_affine(g, root, streams, uniform, &|_| false).map(|a| {
        assert!(a.cells.is_empty());
        a.base
    })
}

#[test]
fn material_matrix_reprobe_retains_an_affine_uv() {
    let mut g = Graph::default();
    let u = g.leaf(Kind::F, "in.TEXCOORD0.x");
    let v = g.leaf(Kind::F, "in.TEXCOORD0.y");
    let x = g.leaf(Kind::F, "MAT.Matrix[0].x");
    let y = g.leaf(Kind::F, "MAT.Matrix[1].x");
    let offset = g.leaf(Kind::F, "MAT.Matrix[3].x");
    let ux = g.op(ScalarOp::Mul, &[u, x]);
    let vy = g.op(ScalarOp::Mul, &[v, y]);
    let sum = g.op(ScalarOp::Add, &[ux, vy]);
    let root = g.op(ScalarOp::Add, &[sum, offset]);
    let outputs = BTreeMap::from([("out.uv".into(), vec![root])]);
    let locations = BTreeMap::from([("out.uv".into(), 0)]);
    let streams = vec![("in.TEXCOORD0".into(), Stream::Uv)];
    let uniform = |_: Kind, name: &str| Some(match name {
        "MAT.Matrix[0].x" => 3.0f32,
        "MAT.Matrix[1].x" => -2.0,
        "MAT.Matrix[3].x" => 0.125,
        _ => return None,
    }.to_bits());
    let actual = layout(&g, &outputs, &locations, &streams, &uniform, &|_| false, &BTreeSet::new());
    assert_eq!(actual.outputs[&0][0], Component::UvAffine([3.0, -2.0, 0.0, 0.0, 0.125]));
    // The proof does not guess a value for an absent matrix cell.
    let missing = layout(&g, &outputs, &locations, &streams, &|_, _| None, &|_| false, &BTreeSet::new());
    assert!(!matches!(missing.outputs[&0][0], Component::UvAffine(_)));
}

#[test]
fn a_small_material_uv_scale_is_not_rounded_back_to_mesh_uv() {
    let mut g = Graph::new();
    let u = g.leaf(Kind::F, "in.TEXCOORD0.x");
    let scale = g.leaf(Kind::F, "MAT.Matrix[0].x");
    let root = g.op(ScalarOp::Mul, &[u, scale]);
    let outputs = BTreeMap::from([("out.uv".into(), vec![root])]);
    let locations = BTreeMap::from([("out.uv".into(), 0)]);
    let streams = vec![("in.TEXCOORD0".into(), Stream::Uv)];
    let uniform = |_: Kind, _: &str| Some(1.0001f32.to_bits());
    let actual = layout(&g, &outputs, &locations, &streams, &uniform, &|_| false, &BTreeSet::new());
    assert_eq!(actual.outputs[&0][0], Component::UvAffine([1.0001, 0.0, 0.0, 0.0, 0.0]));
}

#[test]
fn affine_uv_proof_keeps_uv2_and_refuses_nonlinear_or_unbound_inputs() {
    let mut g = Graph::new();
    let u = g.leaf(Kind::F, "in.TEXCOORD0.x");
    let v2 = g.leaf(Kind::F, "in.SECOND_UV.y");
    let streams = vec![("in.TEXCOORD0".into(), Stream::Uv), ("in.SECOND_UV".into(), Stream::Uv2)];
    let mixed = g.op(ScalarOp::Sub, &[u, v2]);
    assert_eq!(proof(&g, mixed, &streams, &|_, _| None), Some([1.0, 0.0, 0.0, -1.0, 0.0]));
    let nonlinear = g.op(ScalarOp::Mul, &[u, v2]);
    assert_eq!(proof(&g, nonlinear, &streams, &|_, _| None), None);
    let matrix = g.leaf(Kind::F, "MAT.Matrix[0].x");
    let missing = g.op(ScalarOp::Mul, &[u, matrix]);
    assert_eq!(proof(&g, missing, &streams, &|_, _| None), None);
    // A scalar public parameter remains symbolic, even if it has a value.
    let parameter = g.leaf(Kind::F, "MAT.LiveScale");
    let live = g.op(ScalarOp::Mul, &[u, parameter]);
    assert_eq!(proof(&g, live, &streams, &|_, _| Some(3.0f32.to_bits())), None);
}

/// `uv * matrix * lerp(1, length(row of the object), tiling)`: with the tiling
/// off the scale of the object has no part in it.
#[test]
fn a_parameter_that_is_off_takes_the_scale_of_the_object_out_of_the_uv() {
    let mut g = Graph::new();
    let u = g.leaf(Kind::F, "in.TEXCOORD0.x");
    let streams = vec![("in.TEXCOORD0".into(), Stream::Uv)];
    let matrix = g.leaf(Kind::F, "MAT.Matrix[0].x");
    let object = g.leaf(Kind::F, "INST.world[0].x");
    let square = g.op(ScalarOp::Mul, &[object, object]);
    let length = g.op(ScalarOp::Sqrt, &[square]);
    let one = g.float(1.0);
    let tiling = g.leaf(Kind::F, "MAT.WorldTiling");
    let scale = g.op(ScalarOp::Mix, &[one, length, tiling]);
    let base = g.op(ScalarOp::Mul, &[u, matrix]);
    let root = g.op(ScalarOp::Mul, &[base, scale]);
    let with = |tiling: f32| {
        move |_: Kind, name: &str| match name {
            "MAT.Matrix[0].x" => Some(0.5f32.to_bits()),
            "MAT.WorldTiling" => Some(tiling.to_bits()),
            _ => None,
        }
    };
    assert_eq!(proof(&g, root, &streams, &with(0.0)), Some([0.5, 0.0, 0.0, 0.0, 0.0]));
    // With the tiling on, the size of the object counts: no proof.
    assert_eq!(proof(&g, root, &streams, &with(1.0)), None);
}

/// `uv * lerp(1, length(row of the object), tiling)`, as `CalcLayerTC` of
/// `Organic`: the size of the object is a symbol of the proof (WOR-4758).
#[test]
fn a_parameter_that_is_on_makes_the_size_of_the_object_a_factor_of_the_uv() {
    let streams = vec![("in.TEXCOORD0".into(), Stream::Uv)];
    let takes_size = |name: &str| name == OBJECT_SIZE;
    // `matrix` is the name of the matrix, `square` the third term of the sum.
    let prove = |matrix: &str, third: &str, tiling: f32, cell: &dyn Fn(&str) -> bool| {
        let mut g = Graph::new();
        let u = g.leaf(Kind::F, "in.TEXCOORD0.x");
        let [x, y, z] = ["x", "y", third].map(|c| g.leaf(Kind::F, &format!("INST.data[0].{matrix}[0].{c}")));
        let sum = g.op(ScalarOp::Mul, &[x, x]);
        let sum = g.op(ScalarOp::Fma, &[y, y, sum]);
        let sum = g.op(ScalarOp::Fma, &[z, z, sum]);
        let length = g.op(ScalarOp::Sqrt, &[sum]);
        let one = g.float(1.0);
        let switch = g.leaf(Kind::F, "MAT.WorldTiling");
        let scale = g.op(ScalarOp::Mix, &[one, length, switch]);
        let root = g.op(ScalarOp::Mul, &[u, scale]);
        // The matrix has values too, as in a probe: they are not those of the object.
        let uniform = |_: Kind, name: &str| Some(if name == "MAT.WorldTiling" { tiling } else { 1.0f32 }.to_bits());
        affine::uv_affine(&g, root, &streams, &uniform, cell).map(|a| (a.base[0], a.cells.get(OBJECT_SIZE).map(|c| c[0])))
    };
    assert_eq!(prove("matWorld", "z", 1.0, &takes_size), Some((0.0, Some(1.0))));
    assert_eq!(prove("matWorld", "z", 0.25, &takes_size), Some((0.75, Some(0.25))));
    assert_eq!(prove("matWorld", "z", 0.0, &takes_size), Some((1.0, None)));
    // Another matrix, and a sum that is not the length of the row.
    assert_eq!(prove("matOther", "z", 1.0, &takes_size), None);
    assert_eq!(prove("matWorld", "w", 1.0, &takes_size), None);
    // No table rule takes the size: no proof.
    assert_eq!(prove("matWorld", "z", 1.0, &|_| false), None);
}

#[test]
fn fused_matrix_dot_and_constant_projective_divisor_bind_affine_uv() {
    let mut g = Graph::new();
    let u = g.leaf(Kind::F, "in.TEXCOORD0.x");
    let v = g.leaf(Kind::F, "in.TEXCOORD0.y");
    let x = g.leaf(Kind::F, "MAT.Matrix[0].x");
    let y = g.leaf(Kind::F, "MAT.Matrix[1].x");
    let offset = g.leaf(Kind::F, "MAT.Matrix[3].x");
    let w = g.leaf(Kind::F, "MAT.Matrix[3].w");
    let inner = g.op(ScalarOp::Fma, &[v, y, offset]);
    let numerator = g.op(ScalarOp::Fma, &[u, x, inner]);
    let root = g.op(ScalarOp::Div, &[numerator, w]);
    let streams = vec![("in.TEXCOORD0".into(), Stream::Uv)];
    let uniform = |_: Kind, name: &str| Some(match name {
        "MAT.Matrix[0].x" => 3.0f32, "MAT.Matrix[1].x" => -2.0,
        "MAT.Matrix[3].x" => 0.125, "MAT.Matrix[3].w" => 2.0,
        _ => return None,
    }.to_bits());
    assert_eq!(proof(&g, root, &streams, &uniform), Some([1.5, -1.0, 0.0, 0.0, 0.0625]));
}

#[test]
fn material_only_matrix_guard_selects_the_proven_uv_branch() {
    let mut g = Graph::new();
    let u = g.leaf(Kind::F, "in.TEXCOORD0.x");
    let scale = g.leaf(Kind::F, "MAT.Matrix[0].x");
    let w = g.leaf(Kind::F, "MAT.Matrix[3].w");
    let zero = g.float(0.0);
    let enabled = g.op(ScalarOp::FNe, &[w, zero]);
    let transformed = g.op(ScalarOp::Mul, &[u, scale]);
    let root = g.select(enabled, transformed, u);
    let streams = vec![("in.TEXCOORD0".into(), Stream::Uv)];
    let on = |_: Kind, name: &str| Some(match name {
        "MAT.Matrix[0].x" => 5.0f32, "MAT.Matrix[3].w" => 1.0, _ => return None,
    }.to_bits());
    assert_eq!(proof(&g, root, &streams, &on), Some([5.0, 0.0, 0.0, 0.0, 0.0]));
    // Unused matrix cells may stay unknown when a known guard disables them.
    let off = |_: Kind, name: &str| (name=="MAT.Matrix[3].w").then_some(0.0f32.to_bits());
    assert_eq!(proof(&g, root, &streams, &off), Some([1.0, 0.0, 0.0, 0.0, 0.0]));
    assert_eq!(proof(&g, root, &streams, &|_,_| None), None);
}

#[test]
fn a_matrix_cell_that_moves_with_time_stays_a_symbol_of_the_proof() {
    let mut g = Graph::new();
    let u = g.leaf(Kind::F, "in.TEXCOORD0.x");
    let v = g.leaf(Kind::F, "in.TEXCOORD0.y");
    let x = g.leaf(Kind::F, "MAT.Matrix[0].x");
    let offset = g.leaf(Kind::F, "MAT.Matrix[3].x");
    let w = g.leaf(Kind::F, "MAT.Matrix[3].w");
    let two = g.float(2.0);
    let inner = g.op(ScalarOp::Fma, &[u, x, offset]);
    let numerator = g.op(ScalarOp::Fma, &[v, two, inner]);
    let root = g.op(ScalarOp::Div, &[numerator, w]);
    let streams = vec![("in.TEXCOORD0".into(), Stream::Uv)];
    // The scale is static (3), the offset and nothing else moves with time.
    let uniform = |_: Kind, name: &str| Some(match name {
        "MAT.Matrix[0].x" => 3.0f32, "MAT.Matrix[3].w" => 2.0, _ => return None,
    }.to_bits());
    let cell = |name: &str| name == "MAT.Matrix[3].x";
    let proof = affine::uv_affine(&g, root, &streams, &uniform, &cell).expect("affine in the moving cell");
    assert_eq!(proof.base, [1.5, 1.0, 0.0, 0.0, 0.0]);
    assert_eq!(proof.cells, BTreeMap::from([("MAT.Matrix[3].x".to_owned(), [0.0, 0.0, 0.0, 0.0, 0.5])]));
    // A moving scale: the cell scales the UV.
    let scale = |name: &str| name == "MAT.Matrix[0].x";
    let off = |_: Kind, name: &str| Some(match name { "MAT.Matrix[3].x" => 0.25f32, "MAT.Matrix[3].w" => 1.0, _ => return None }.to_bits());
    let proof = affine::uv_affine(&g, root, &streams, &off, &scale).expect("affine in the moving scale");
    assert_eq!(proof.cells, BTreeMap::from([("MAT.Matrix[0].x".to_owned(), [1.0, 0.0, 0.0, 0.0, 0.0])]));
    // A product of two moving cells is not affine in the cells.
    let y = g.leaf(Kind::F, "MAT.Matrix[1].x");
    let xy = g.op(ScalarOp::Mul, &[x, y]);
    let squared = g.op(ScalarOp::Mul, &[u, xy]);
    let both = |name: &str| name == "MAT.Matrix[0].x" || name == "MAT.Matrix[1].x";
    assert!(affine::uv_affine(&g, squared, &streams, &|_, _| None, &both).is_none());
    // The re-probe layout names it.
    let outputs = BTreeMap::from([("out.uv".into(), vec![root])]);
    let locations = BTreeMap::from([("out.uv".into(), 0)]);
    let layout = layout(&g, &outputs, &locations, &streams, &uniform, &cell, &BTreeSet::new());
    assert!(matches!(&layout.outputs[&0][0], Component::UvAffineCells(a) if a.cells.len() == 1));
}

/// A mesh value that is the same on all probes gives its name to each constant
/// with that value.
#[test]
fn no_packed_value_of_the_probe_colours_is_a_constant() {
    let values: Vec<[f32; 4]> = probes().iter().map(|p| unpack_color(p.color.map(|c| (c * 255.0) as u8))).collect();
    for field in 0..4 {
        assert!(values.iter().any(|v| v[field] != values[0][field]), "field {field}: {values:?}");
    }
    for (a, b) in [(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)] {
        assert!(values.iter().any(|v| (v[a] - v[b]).abs() > TOLERANCE), "fields {a} and {b}: {values:?}");
    }
}
