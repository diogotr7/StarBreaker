//! The surface of a lit forward pass (`tidy::lit`): the role rules, the
//! classes of the light terms, and the picture behind, on small graphs with
//! the shape of the game's glass shader.

use std::collections::BTreeMap;

use starbreaker_shadergraph::graph::{Graph, Kind, NodeId, ScalarOp, TexMode, TexRead};
use starbreaker_shadergraph::light::LightRule;
use starbreaker_shadergraph::binding::Blend;
use starbreaker_shadergraph::tidy::lit::{LitCut, Roles, Signature, cut, glass as glass_surface, surface};

fn sig(with: &[&str], without: &[&str]) -> Signature {
    Signature { with: with.iter().map(|s| s.to_string()).collect(), without: without.iter().map(|s| s.to_string()).collect() }
}

fn roles() -> Roles {
    Roles {
        normal: vec![sig(&["in.n"], &["mat"])],
        smoothness: vec![sig(&["mat.spec.w"], &["mat.spec.x"])],
        reflectance: vec![sig(&["mat.spec.x"], &[])],
        behind: vec!["back".into()],
    }
}

fn light() -> LightRule {
    LightRule { sources: vec!["sun".into()] }
}

/// A glass colour in the form of the game's shader, the same in each channel.
struct Glass {
    g: Graph,
    witness: BTreeMap<NodeId, NodeId>,
    colour: NodeId,
    normal: [NodeId; 3],
    smoothness: NodeId,
    reflectance: NodeId,
    weight: NodeId,
    albedo: NodeId,
}

/// `reflectance`: makes the reflectance from the smoothness and the `R` leaf.
fn glass(reflectance: impl Fn(&mut Graph, NodeId, NodeId) -> NodeId) -> Glass {
    let mut g = Graph::new();
    let mut witness = BTreeMap::new();
    let n = ["in.n.x", "in.n.y", "in.n.z"].map(|name| g.leaf(Kind::F, name));
    let sun = g.leaf(Kind::F, "sun.x");
    let (spec_w, wear, spec_x) = (g.leaf(Kind::F, "mat.spec.w"), g.leaf(Kind::F, "mat.wear"), g.leaf(Kind::F, "mat.spec.x"));
    let weight = g.leaf(Kind::F, "mat.weight");
    let albedo = g.leaf(Kind::F, "mat.albedo");
    let emit = g.leaf(Kind::F, "mat.emit");
    let s = g.op(ScalarOp::Mul, &[spec_w, wear]);
    let r = reflectance(&mut g, s, spec_x);
    // The lighting reads only forms of the smoothness: (1 - s)^2 and 6 - 6 s.
    let one = g.float(1.0);
    let rough = g.op(ScalarOp::Sub, &[one, s]);
    let rough2 = g.op(ScalarOp::Mul, &[rough, rough]);
    let six = g.float(6.0);
    let six_s = g.op(ScalarOp::Mul, &[s, six]);
    let mip = g.op(ScalarOp::Sub, &[six, six_s]);
    // N.L with the sun.
    let lx = g.op(ScalarOp::Mul, &[sun, n[0]]);
    let ly = g.op(ScalarOp::Mul, &[sun, n[1]]);
    let lz = g.op(ScalarOp::Mul, &[sun, n[2]]);
    let ndl = g.op(ScalarOp::Add, &[lx, ly]);
    let ndl = g.op(ScalarOp::Add, &[ndl, lz]);
    // The sun's specular light: a function of N.L, the roughness, the reflectance.
    let x = g.op(ScalarOp::Mul, &[ndl, rough2]);
    let x = g.op(ScalarOp::Mul, &[x, r]);
    let sun_specular = g.op(ScalarOp::Exp, &[x]);
    // A light probe read at the smoothness mip, under the environment
    // Fresnel `R / (40 - 39 s)`, which reads the smoothness.
    let sky = g.leaf(Kind::F, "light:%5.0");
    let probe = g.op(ScalarOp::Mul, &[sky, mip]);
    let probe = g.op(ScalarOp::Exp, &[probe]);
    let forty = g.float(40.0);
    let thirty_nine = g.float(39.0);
    let k = g.op(ScalarOp::Mul, &[s, thirty_nine]);
    let k = g.op(ScalarOp::Sub, &[forty, k]);
    let fresnel = g.op(ScalarOp::Div, &[r, k]);
    // Two outputs of an opaque light loop: specular (its witness reads the
    // roughness) and diffuse (its witness does not).
    let loop_specular = g.leaf(Kind::F, "light:loop%1.%2.0");
    let w = g.op(ScalarOp::Mul, &[ndl, rough2]);
    witness.insert(loop_specular, w);
    let loop_diffuse = g.leaf(Kind::F, "light:loop%1.%3.0");
    let w = g.op(ScalarOp::Mul, &[sun, n[1]]);
    witness.insert(loop_diffuse, w);
    // colour = weight * (sun + loop) + fresnel * weight * probe + albedo * diffuse + emit
    let specular = g.op(ScalarOp::Add, &[sun_specular, loop_specular]);
    let specular = g.op(ScalarOp::Mul, &[weight, specular]);
    let fw = g.op(ScalarOp::Mul, &[fresnel, weight]);
    let probe = g.op(ScalarOp::Mul, &[fw, probe]);
    let diffuse = g.op(ScalarOp::Mul, &[albedo, loop_diffuse]);
    let colour = g.op(ScalarOp::Add, &[specular, probe]);
    let colour = g.op(ScalarOp::Add, &[colour, diffuse]);
    let colour = g.op(ScalarOp::Add, &[colour, emit]);
    Glass { g, witness, colour, normal: n, smoothness: s, reflectance: r, weight, albedo }
}

#[test]
fn the_roles_classes_and_weights_of_a_glass_colour() {
    let mut x = glass(|_, _, spec_x| spec_x);
    let c = cut(&mut x.g, &light(), &x.witness, &BTreeMap::new(), &roles(), [x.colour; 3]).unwrap();
    assert_eq!(c.normal, x.normal);
    // The common value of (1 - s)^2 and 6 - 6 s.
    assert_eq!(c.smoothness, x.smoothness);
    assert_eq!(c.reflectance, [x.reflectance; 3]);
    // The sun and the specular loop output (by its witness); the probe term
    // is left out: its coefficient holds the environment Fresnel.
    assert_eq!(c.specular[0], vec![x.weight, x.weight]);
    assert_eq!(c.diffuse[0], vec![x.albedo]);
    let s = surface(&mut x.g, &c, &[], None).unwrap();
    assert_eq!(s.specular, [x.weight; 3]);
    assert_eq!(s.albedo, [x.albedo; 3]);
    assert_eq!(x.g.node(s.emission[0]).op, starbreaker_shadergraph::graph::Op::Leaf("mat.emit".into()));
    assert_eq!(x.g.const_bits(s.transmission[0]), Some(0.0f32.to_bits()));
}

#[test]
fn a_reflectance_that_reads_the_smoothness_keeps_the_classes() {
    // A crack mask that reads the smoothness: R = mix(spec.x, 1, s * crack).
    let mut x = glass(|g, s, spec_x| {
        let crack = g.leaf(Kind::F, "mat.crack");
        let one = g.float(1.0);
        let t = g.op(ScalarOp::Mul, &[s, crack]);
        g.op(ScalarOp::Mix, &[spec_x, one, t])
    });
    let c = cut(&mut x.g, &light(), &x.witness, &BTreeMap::new(), &roles(), [x.colour; 3]).unwrap();
    assert_eq!(c.reflectance, [x.reflectance; 3]);
    assert_eq!(c.specular[0], vec![x.weight, x.weight]);
    assert_eq!(c.diffuse[0], vec![x.albedo]);
}

#[test]
fn no_value_for_a_role_refuses_the_shader() {
    let mut x = glass(|_, _, spec_x| spec_x);
    let mut r = roles();
    r.normal = vec![sig(&["in.other"], &[])];
    let e = cut(&mut x.g, &light(), &x.witness, &BTreeMap::new(), &r, [x.colour; 3]).unwrap_err();
    assert!(e.contains("normal"), "{e}");
}

/// A `mesh:<attribute>` pattern names a pixel input by the mesh attribute
/// that the vertex stage makes it from, not by its interpolator: a shader
/// variant can put the position in the slot where another has the normal.
#[test]
fn a_mesh_pattern_follows_the_binding_of_the_pixel_inputs() {
    use starbreaker_shadergraph::MeshAttribute;
    use starbreaker_shadergraph::binding::MeshSource;
    let mesh = |attribute: MeshAttribute| -> BTreeMap<String, MeshSource> {
        (0..3u8).map(|c| (format!("in.n.{}", ["x", "y", "z"][c as usize]), MeshSource::Attribute { attribute, component: c })).collect()
    };
    let mut r = roles();
    r.normal = vec![sig(&["mesh:normal"], &["mat"])];
    let mut x = glass(|_, _, spec_x| spec_x);
    let c = cut(&mut x.g, &light(), &x.witness, &mesh(MeshAttribute::Normal), &r, [x.colour; 3]).unwrap();
    assert_eq!(c.normal, x.normal);
    let mut x = glass(|_, _, spec_x| spec_x);
    let e = cut(&mut x.g, &light(), &x.witness, &mesh(MeshAttribute::Position), &r, [x.colour; 3]).unwrap_err();
    assert!(e.contains("normal"), "{e}");
}

/// A cut with no light terms: its rest is `rest`.
fn rest_only(g: &mut Graph, rest: [NodeId; 3]) -> LitCut {
    let z = g.float(0.0);
    LitCut { normal: [z; 3], smoothness: z, reflectance: [z; 3], diffuse: Default::default(), specular: Default::default(), rest }
}

fn back(g: &mut Graph, level: f32, channel: u8) -> NodeId {
    let (u, v) = (g.leaf(Kind::F, "in.uv.x"), g.leaf(Kind::F, "in.uv.y"));
    let level = g.float(level);
    let read = TexRead { image: "back".into(), sampler: "s".into(), mode: TexMode::Lod, coords: 2 };
    let t = g.tex(read, &[u, v], Some(level));
    g.tex_channel(t, channel)
}

#[test]
fn reads_of_the_picture_behind_at_two_blur_levels_pass_the_sum_of_their_weights() {
    let mut g = Graph::new();
    let (glare, tint, emit) = (g.leaf(Kind::F, "mat.glare"), g.leaf(Kind::F, "mat.tint"), g.leaf(Kind::F, "mat.emit"));
    let one = g.float(1.0);
    let keep = g.op(ScalarOp::Sub, &[one, glare]);
    let rest: [NodeId; 3] = std::array::from_fn(|c| {
        let sharp = back(&mut g, 0.0, c as u8);
        let soft = back(&mut g, 4.0, c as u8);
        let a = g.op(ScalarOp::Mul, &[keep, sharp]);
        let b = g.op(ScalarOp::Mul, &[glare, soft]);
        let sum = g.op(ScalarOp::Add, &[a, b]);
        let sum = g.op(ScalarOp::Mul, &[tint, sum]);
        g.op(ScalarOp::Add, &[sum, emit])
    });
    let c = rest_only(&mut g, rest);
    let s = surface(&mut g, &c, &["back".into()], None).unwrap();
    assert_eq!(s.emission, [emit; 3]);
    // tint * (1 - glare) + tint * glare = tint
    let v = g.evaluate(&[s.transmission[1], tint], &mut starbreaker_shadergraph::difftest::RandomInputs { seed: 3 });
    let (got, want) = (f32::from_bits(v[0]), f32::from_bits(v[1]));
    assert!((got - want).abs() <= 1e-5 * want.abs().max(1.0), "{got} {want}");
}

#[test]
fn a_read_of_another_channel_of_the_picture_behind_is_refused() {
    let mut g = Graph::new();
    let k = g.leaf(Kind::F, "mat.k");
    let rest: [NodeId; 3] = std::array::from_fn(|c| {
        let other = back(&mut g, 0.0, ((c + 1) % 3) as u8);
        g.op(ScalarOp::Mul, &[k, other])
    });
    let c = rest_only(&mut g, rest);
    let e = surface(&mut g, &c, &["back".into()], None).unwrap_err();
    assert!(e.contains("not as its channel"), "{e}");
}

#[test]
fn the_blend_factor_of_a_dual_source_blend_adds_to_the_transmission() {
    let mut g = Graph::new();
    let emit = g.leaf(Kind::F, "mat.emit");
    let o = g.leaf(Kind::F, "mat.opacity");
    let c = rest_only(&mut g, [emit; 3]);
    let s = surface(&mut g, &c, &["back".into()], Some([o; 3])).unwrap();
    let v = g.evaluate(&[s.transmission[2], o], &mut starbreaker_shadergraph::difftest::RandomInputs { seed: 5 });
    assert_eq!(f32::from_bits(v[0]), 1.0 - f32::from_bits(v[1]));
}

#[test]
fn terms_of_one_class_with_two_coefficients_are_refused() {
    let mut g = Graph::new();
    let (a, b) = (g.leaf(Kind::F, "mat.a"), g.leaf(Kind::F, "mat.b"));
    let mut c = rest_only(&mut g, [a; 3]);
    c.specular = [vec![a, b], vec![a], vec![a]];
    let e = surface(&mut g, &c, &[], None).unwrap_err();
    assert!(e.contains("specular terms of colour channel 0"), "{e}");
    // The same value by two nodes is one coefficient.
    let one = g.float(1.0);
    let same = g.op(ScalarOp::Mul, &[a, one]);
    let twice = g.op(ScalarOp::Add, &[a, a]);
    let half = g.float(0.5);
    let again = g.op(ScalarOp::Mul, &[twice, half]);
    c.specular = [vec![same, again], vec![a], vec![a]];
    assert!(surface(&mut g, &c, &[], None).is_ok());
}

/// The contract surface of a lit pass: the roots of the cut after the
/// material values, the three opacities, the discard. The light that passes
/// is the transmission; there is no alpha.
#[test]
fn the_glass_surface_of_a_dual_source_pass() {
    let mut g = Graph::new();
    let emit = g.leaf(Kind::F, "mat.emit");
    let o = g.leaf(Kind::F, "mat.opacity");
    let never = g.constant(Kind::B, 0);
    let c = rest_only(&mut g, [emit; 3]);
    let mut roots = c.roots();
    roots.extend([o, o, o, never]);
    let s = glass_surface(&mut g, &c, Blend::DualSource, &roots, &["back".into()]).unwrap();
    assert_eq!(s.emission, Some([emit; 3]));
    assert_eq!(s.alpha, None);
    assert_eq!(s.discard, None, "a pass that never discards has no discard value");
    assert!(s.specular_weight.is_some() && s.albedo.is_some());
    let t = s.transmission.unwrap();
    let v = g.evaluate(&[t[0], o], &mut starbreaker_shadergraph::difftest::RandomInputs { seed: 7 });
    assert_eq!(f32::from_bits(v[0]), 1.0 - f32::from_bits(v[1]));
    // Another blend, or roots of another count, is refused.
    let e = glass_surface(&mut g, &c, Blend::Alpha, &roots, &[]).unwrap_err();
    assert!(e.contains("dual-source"), "{e}");
    let e = glass_surface(&mut g, &c, Blend::DualSource, &roots[1..], &[]).unwrap_err();
    assert!(e.contains("roots"), "{e}");
}
