//! The surface of a lit forward pass (`tidy::lit`): the role rules, the
//! classes of the light terms, and the picture behind, on small graphs with
//! the shape of the game's glass shader.

use std::collections::BTreeMap;

use starbreaker_shadergraph::graph::{Graph, Kind, NodeId, ScalarOp, TexMode, TexRead};
use starbreaker_shadergraph::light::LightRule;
use starbreaker_shadergraph::binding::Blend;
use starbreaker_shadergraph::tidy::lit::{LitCut, RoleConstant, RoleConstants, Roles, Signature, cut, glass as glass_surface, surface};

fn sig(with: &[&str], without: &[&str]) -> Signature {
    Signature { with: with.iter().map(|s| s.to_string()).collect(), without: without.iter().map(|s| s.to_string()).collect() }
}

fn roles() -> Roles {
    Roles {
        normal: vec![sig(&["in.n"], &["mat"])],
        smoothness: vec![sig(&["mat.spec.w"], &["mat.spec.x"])],
        reflectance: vec![sig(&["mat.spec.x"], &[])],
        behind: vec!["back".into()],
        ..Roles::default()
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
    assert_eq!(x.g.const_bits(s.refraction[0]), Some(0.0f32.to_bits()));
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

/// The light callback of `%TRANSMITTANCE_LIGHTING` lights the diffuse part
/// with `DiffuseApproxOrenNayar`: `N.L * max(A + B * x, 0)`, where `A` and
/// `B` read the roughness. The engine still multiplies all diffuse light by
/// the one albedo (`(Diffuse + Ambient) * Albedo`): the term is diffuse
/// light, as its coefficient says.
#[test]
fn a_diffuse_term_that_reads_the_roughness_is_diffuse_light() {
    let mut x = glass(|_, _, spec_x| spec_x);
    let g = &mut x.g;
    let sun = g.leaf(Kind::F, "sun.y");
    let one = g.float(1.0);
    let rough = g.op(ScalarOp::Sub, &[one, x.smoothness]);
    let a = g.op(ScalarOp::Add, &[one, rough]);
    let a = g.op(ScalarOp::Div, &[one, a]);
    let b = g.op(ScalarOp::Mul, &[rough, a]);
    let ndl = g.op(ScalarOp::Mul, &[sun, x.normal[0]]);
    let on = g.op(ScalarOp::Mul, &[b, ndl]);
    let on = g.op(ScalarOp::Add, &[a, on]);
    let zero = g.float(0.0);
    let on = g.op(ScalarOp::Max, &[on, zero]);
    let on = g.op(ScalarOp::Mul, &[ndl, on]);
    let diffuse = g.op(ScalarOp::Mul, &[x.albedo, on]);
    let colour = g.op(ScalarOp::Add, &[x.colour, diffuse]);
    let c = cut(&mut x.g, &light(), &x.witness, &BTreeMap::new(), &roles(), [colour; 3]).unwrap();
    assert_eq!(c.specular[0], vec![x.weight, x.weight]);
    assert_eq!(c.diffuse[0], vec![x.albedo, x.albedo]);
    let s = surface(&mut x.g, &c, &[], None).unwrap();
    assert_eq!(s.albedo, [x.albedo; 3]);
    assert_eq!(s.specular, [x.weight; 3]);
}

/// A term that reads the reflectance is specular light, even if its
/// coefficient is the albedo.
#[test]
fn a_term_that_reads_the_reflectance_stays_specular_light() {
    let mut x = glass(|_, _, spec_x| spec_x);
    let g = &mut x.g;
    let sun = g.leaf(Kind::F, "sun.y");
    let ndl = g.op(ScalarOp::Mul, &[sun, x.normal[0]]);
    let t = g.op(ScalarOp::Mul, &[ndl, x.smoothness]);
    let t = g.op(ScalarOp::Mul, &[t, x.reflectance]);
    let t = g.op(ScalarOp::Exp, &[t]);
    let term = g.op(ScalarOp::Mul, &[x.albedo, t]);
    let colour = g.op(ScalarOp::Add, &[x.colour, term]);
    let c = cut(&mut x.g, &light(), &x.witness, &BTreeMap::new(), &roles(), [colour; 3]).unwrap();
    assert_eq!(c.diffuse[0], vec![x.albedo]);
    assert_eq!(c.specular[0].len(), 3);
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

/// A colour that reads no light (flags of the material turn the lighting of
/// the pass off, `LightingResult lighting = 0`) is the rest alone: no light
/// term, smoothness and reflectance 0 (nothing reads them). The normal is the
/// pixel input that fits the normal rule, which the refraction of the material reads. With no input
/// that fits, the shader is refused.
#[test]
fn a_colour_that_reads_no_light_has_the_normal_of_the_mesh_inputs() {
    use starbreaker_shadergraph::MeshAttribute;
    use starbreaker_shadergraph::binding::MeshSource;
    let mesh = |attribute: MeshAttribute| -> BTreeMap<String, MeshSource> {
        (0..3u8).map(|c| (format!("in.n.{}", ["x", "y", "z"][c as usize]), MeshSource::Attribute { attribute, component: c })).collect()
    };
    let mut r = roles();
    r.normal = vec![sig(&["mesh:normal"], &["mat"])];
    let mut g = Graph::new();
    let (tint, emit) = (g.leaf(Kind::F, "mat.tint"), g.leaf(Kind::F, "mat.emit"));
    let b = back(&mut g, 0.0, 0);
    let through = g.op(ScalarOp::Mul, &[tint, b]);
    let colour = g.op(ScalarOp::Add, &[through, emit]);
    let c = cut(&mut g, &light(), &BTreeMap::new(), &mesh(MeshAttribute::Normal), &r, [colour; 3]).unwrap();
    let n = ["in.n.x", "in.n.y", "in.n.z"].map(|name| g.leaf(Kind::F, name));
    assert_eq!(c.normal, n);
    assert_eq!(g.const_bits(c.smoothness), Some(0.0f32.to_bits()));
    assert_eq!(c.reflectance.map(|r| g.const_bits(r)), [Some(0.0f32.to_bits()); 3]);
    assert!(c.diffuse.iter().chain(&c.specular).all(Vec::is_empty));
    assert_eq!(c.rest, [colour; 3]);
    let e = cut(&mut g, &light(), &BTreeMap::new(), &mesh(MeshAttribute::Position), &r, [colour; 3]).unwrap_err();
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
    let v = g.evaluate(&[s.refraction[1], tint], &mut starbreaker_shadergraph::difftest::RandomInputs { seed: 3 });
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
fn the_blend_factor_of_a_dual_source_blend_is_the_transmission() {
    let mut g = Graph::new();
    let emit = g.leaf(Kind::F, "mat.emit");
    let o = g.leaf(Kind::F, "mat.opacity");
    let c = rest_only(&mut g, [emit; 3]);
    let s = surface(&mut g, &c, &["back".into()], Some([o; 3])).unwrap();
    let v = g.evaluate(&[s.transmission[2], o], &mut starbreaker_shadergraph::difftest::RandomInputs { seed: 5 });
    assert_eq!(f32::from_bits(v[0]), 1.0 - f32::from_bits(v[1]));
    assert_eq!(g.const_bits(s.refraction[2]), Some(0.0f32.to_bits()));
}

/// The picture behind reaches the colour two ways: the reads of it (the
/// refraction read of `GlassPBR`, bent by the surface) and the blend share
/// `1 - opacity` (straight through, never bent). The reads are the
/// `refraction`; the blend share alone is the `transmission`.
#[test]
fn reads_of_the_picture_behind_are_the_refraction_and_the_blend_share_is_the_transmission() {
    let mut g = Graph::new();
    let (k, emit, o) = (g.leaf(Kind::F, "mat.k"), g.leaf(Kind::F, "mat.emit"), g.leaf(Kind::F, "mat.opacity"));
    let never = g.constant(Kind::B, 0);
    let rest: [NodeId; 3] = std::array::from_fn(|c| {
        let read = back(&mut g, 0.0, c as u8);
        let through = g.op(ScalarOp::Mul, &[k, read]);
        g.op(ScalarOp::Add, &[through, emit])
    });
    let c = rest_only(&mut g, rest);
    let mut roots = c.roots();
    roots.extend([o, o, o, never]);
    let s = glass_surface(&mut g, &c, Blend::DualSource, &roots, &["back".into()]).unwrap();
    assert_eq!(s.emission, Some([emit; 3]));
    let (r, t) = (s.refraction.expect("a refraction output"), s.transmission.unwrap());
    for ch in 0..3 {
        let v = values(&g, &[r[ch], t[ch], k, o], 19);
        assert_eq!(v[0], v[2], "refraction {ch}");
        assert_eq!(v[1], 1.0 - v[3], "transmission {ch}");
    }
}

/// The `HairPBR` cap (`%HAIR_CAP`) is a decal with a plain alpha blend and
/// no read of the picture behind: `a * colour + (1 - a) * behind`. All the
/// light from behind goes straight through: `transmission` is `1 - a`, and
/// there is no `refraction` output.
#[test]
fn an_alpha_blend_with_no_reads_of_the_picture_behind_has_no_refraction() {
    let mut g = Graph::new();
    let (albedo, emit, a) = (g.leaf(Kind::F, "mat.albedo"), g.leaf(Kind::F, "mat.emit"), g.leaf(Kind::F, "mat.alpha"));
    let never = g.constant(Kind::B, 0);
    let c = diffuse_and_rest(&mut g, albedo, emit);
    let mut roots = c.roots();
    roots.extend([a, never]);
    let s = glass_surface(&mut g, &c, Blend::Alpha, &roots, &["back".into()]).unwrap();
    assert_eq!(s.refraction, None);
    let t = s.transmission.unwrap();
    for ch in 0..3 {
        let v = values(&g, &[t[ch], a], 23);
        assert_eq!(v[0], 1.0 - v[1], "transmission {ch}");
    }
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
    // Roots of another count (here: those of a blend with one opacity) are refused.
    let e = glass_surface(&mut g, &c, Blend::Alpha, &roots, &[]).unwrap_err();
    assert!(e.contains("roots"), "{e}");
    let e = glass_surface(&mut g, &c, Blend::DualSource, &roots[1..], &[]).unwrap_err();
    assert!(e.contains("roots"), "{e}");
}

/// A cut with one diffuse term of weight `albedo` and the rest `emit`.
fn diffuse_and_rest(g: &mut Graph, albedo: NodeId, emit: NodeId) -> LitCut {
    let mut c = rest_only(g, [emit; 3]);
    c.diffuse = [vec![albedo], vec![albedo], vec![albedo]];
    c
}

fn values(g: &Graph, roots: &[NodeId], seed: u64) -> Vec<f32> {
    g.evaluate(roots, &mut starbreaker_shadergraph::difftest::RandomInputs { seed }).into_iter().map(f32::from_bits).collect()
}

/// An alpha blend (`UIMeshPS`) draws `a * colour + (1 - a) * behind`: the
/// weights and the emission are multiplied by the alpha, and `1 - a` passes.
#[test]
fn the_glass_surface_of_an_alpha_blend() {
    let mut g = Graph::new();
    let (albedo, emit, a) = (g.leaf(Kind::F, "mat.albedo"), g.leaf(Kind::F, "mat.emit"), g.leaf(Kind::F, "mat.alpha"));
    let never = g.constant(Kind::B, 0);
    let c = diffuse_and_rest(&mut g, albedo, emit);
    let mut roots = c.roots();
    roots.extend([a, never]);
    let s = glass_surface(&mut g, &c, Blend::Alpha, &roots, &[]).unwrap();
    let v = values(&g, &[s.albedo.unwrap()[0], s.emission.unwrap()[1], s.transmission.unwrap()[2], albedo, emit, a], 11);
    let (albedo, emit, a) = (v[3], v[4], v[5]);
    assert_eq!(v[0], albedo * a);
    assert_eq!(v[1], emit * a);
    assert_eq!(v[2], 1.0 - a);
}

/// An additive pass (`UIMeshAdditivePS`) adds its colour: all of what is
/// behind passes, and the weights are those of the colour.
#[test]
fn the_glass_surface_of_an_additive_pass() {
    let mut g = Graph::new();
    let (albedo, emit, a) = (g.leaf(Kind::F, "mat.albedo"), g.leaf(Kind::F, "mat.emit"), g.leaf(Kind::F, "mat.alpha"));
    let never = g.constant(Kind::B, 0);
    let c = diffuse_and_rest(&mut g, albedo, emit);
    let mut roots = c.roots();
    roots.extend([a, never]);
    let s = glass_surface(&mut g, &c, Blend::Additive, &roots, &[]).unwrap();
    assert_eq!(s.albedo, Some([albedo; 3]));
    assert_eq!(s.emission, Some([emit; 3]));
    assert_eq!(values(&g, &[s.transmission.unwrap()[0]], 13), vec![1.0]);
}

/// The roles of a shader that lights a default surface layer (`UIMesh`):
/// the smoothness and the reflectance are constants that fold into the light
/// code, so the table gives them, and the coefficient names the class.
fn constant_roles() -> Roles {
    let constant = |value| Some(RoleConstant { value, assumed: "assumed: a test value".into() });
    Roles {
        normal: vec![sig(&["in.n"], &["mat"])],
        constants: RoleConstants { smoothness: constant(0.9), reflectance: constant(0.0) },
        diffuse: vec![sig(&["mat.albedo"], &[])],
        ..Roles::default()
    }
}

#[test]
fn constant_roles_and_the_class_by_the_coefficient() {
    let mut g = Graph::new();
    let n = ["in.n.x", "in.n.y", "in.n.z"].map(|name| g.leaf(Kind::F, name));
    let (albedo, blend, emit) = (g.leaf(Kind::F, "mat.albedo"), g.leaf(Kind::F, "mat.blend"), g.leaf(Kind::F, "mat.emit"));
    // Two light loop outputs that read the normal: diffuse light under the
    // albedo, specular light under the blend factor only.
    let mut witness = BTreeMap::new();
    let (diffuse, specular) = (g.leaf(Kind::F, "light:loop%1.%2.0"), g.leaf(Kind::F, "light:loop%1.%3.0"));
    let sun = g.leaf(Kind::F, "sun.x");
    let [lx, ly, lz] = n.map(|axis| g.op(ScalarOp::Mul, &[sun, axis]));
    witness.insert(diffuse, lx);
    let w = g.op(ScalarOp::Add, &[ly, lz]);
    witness.insert(specular, w);
    let weight = g.op(ScalarOp::Mul, &[blend, albedo]);
    let d = g.op(ScalarOp::Mul, &[weight, diffuse]);
    let s = g.op(ScalarOp::Mul, &[blend, specular]);
    let colour = g.op(ScalarOp::Add, &[d, s]);
    let colour = g.op(ScalarOp::Add, &[colour, emit]);
    let c = cut(&mut g, &light(), &witness, &BTreeMap::new(), &constant_roles(), [colour; 3]).unwrap();
    assert_eq!(c.normal, n);
    assert_eq!(g.const_bits(c.smoothness), Some(0.9f32.to_bits()));
    assert_eq!(c.reflectance.map(|r| g.const_bits(r)), [Some(0.0f32.to_bits()); 3]);
    assert_eq!(c.diffuse[0], vec![weight]);
    assert_eq!(c.specular[0], vec![blend]);
    // A constant smoothness with no diffuse rule cannot name the classes.
    let mut r = constant_roles();
    r.diffuse.clear();
    let e = cut(&mut g, &light(), &witness, &BTreeMap::new(), &r, [colour; 3]).unwrap_err();
    assert!(e.contains("diffuse rule"), "{e}");
}

/// A `HairPBR` cap: `HairShading` multiplies each light by the hair colour
/// inside the light loop (`lerp(wrap(N.L), KajiyaKay, 0.5) * colour * 0.5`),
/// and the probe light by `0.375 * colour` outside it. Each term is diffuse
/// light, and the weight is the hair colour, not a light model factor.
#[test]
fn the_albedo_rule_takes_the_colour_out_of_a_light_loop() {
    let mut g = Graph::new();
    let n = ["in.n.x", "in.n.y", "in.n.z"].map(|name| g.leaf(Kind::F, name));
    let (map, tint, emit) = (g.leaf(Kind::F, "tex.map"), g.leaf(Kind::F, "mat.dif"), g.leaf(Kind::F, "mat.emit"));
    let raw = g.op(ScalarOp::Mul, &[map, tint]);
    let (lo, hi) = (g.float(0.0001), g.float(0.99));
    let colour = g.op(ScalarOp::Clamp, &[raw, lo, hi]);
    // The loop output: its witness is one light times the colour times 0.5.
    let sun = g.leaf(Kind::F, "sun.x");
    let [lx, ly, lz] = n.map(|axis| g.op(ScalarOp::Mul, &[sun, axis]));
    let ndl = g.op(ScalarOp::Add, &[lx, ly]);
    let ndl = g.op(ScalarOp::Add, &[ndl, lz]);
    let half = g.float(0.5);
    let w = g.op(ScalarOp::Mul, &[ndl, colour]);
    let w = g.op(ScalarOp::Mul, &[w, half]);
    let mut witness = BTreeMap::new();
    let lights = g.leaf(Kind::F, "light:loop%1.%2.0");
    witness.insert(lights, w);
    // The probe light outside the loop: 0.375 * colour * probe.
    let probe = g.leaf(Kind::F, "light:%5.0");
    let k = g.float(0.375);
    let kc = g.op(ScalarOp::Mul, &[colour, k]);
    let ambient = g.op(ScalarOp::Mul, &[kc, probe]);
    let total = g.op(ScalarOp::Add, &[lights, ambient]);
    let total = g.op(ScalarOp::Add, &[total, emit]);
    let constant = |value| Some(RoleConstant { value, assumed: "assumed: a test value".into() });
    let roles = Roles {
        normal: vec![sig(&["in.n"], &["mat"])],
        constants: RoleConstants { smoothness: constant(0.0), reflectance: constant(0.0) },
        albedo: vec![sig(&["mat.dif"], &[])],
        ..Roles::default()
    };
    let c = cut(&mut g, &light(), &witness, &BTreeMap::new(), &roles, [total; 3]).unwrap();
    assert_eq!(c.diffuse[0], vec![colour]);
    assert!(c.specular[0].is_empty());
    assert_eq!(c.rest[0], emit);
    // The albedo rule needs constant roles: the light model has no specular lobe.
    let mut r = roles.clone();
    r.constants.reflectance = None;
    r.reflectance = vec![sig(&["mat.dif"], &[])];
    let e = cut(&mut g, &light(), &witness, &BTreeMap::new(), &r, [total; 3]).unwrap_err();
    assert!(e.contains("constant roles"), "{e}");
    // A term that does not read the colour has no albedo.
    let other = g.leaf(Kind::F, "light:%6.0");
    let bad = g.op(ScalarOp::Add, &[total, other]);
    let e = cut(&mut g, &light(), &witness, &BTreeMap::new(), &roles, [bad; 3]).unwrap_err();
    assert!(e.contains("albedo rule"), "{e}");
}

/// A factor of the smoothness that the compiler folds into each form
/// (`Eye`: `SmoothnessTex * 0.85`): the classes follow the role value, and
/// the surface gets the role value times the factor of the table.
#[test]
fn the_smoothness_scale_multiplies_the_role_value_after_the_classes() {
    let mut x = glass(|_, _, spec_x| spec_x);
    let mut r = roles();
    r.smoothness_scale = Some(RoleConstant { value: 0.85, assumed: "assumed: a test value".into() });
    let c = cut(&mut x.g, &light(), &x.witness, &BTreeMap::new(), &r, [x.colour; 3]).unwrap();
    let node = x.g.node(c.smoothness).clone();
    assert_eq!(node.op, starbreaker_shadergraph::graph::Op::Scalar(ScalarOp::Mul));
    assert_eq!(node.args[0], x.smoothness);
    assert_eq!(x.g.const_bits(node.args[1]), Some(0.85f32.to_bits()));
    assert_eq!(c.specular[0], vec![x.weight, x.weight]);
    assert_eq!(c.diffuse[0], vec![x.albedo]);
}

/// The wet layer of `Eye` (`ONE, SRC_ALPHA`) draws `colour + a * behind`:
/// the weights are those of the colour, and `a` of what is behind passes.
#[test]
fn the_glass_surface_of_a_one_src_alpha_blend() {
    let mut g = Graph::new();
    let (albedo, emit, a) = (g.leaf(Kind::F, "mat.albedo"), g.leaf(Kind::F, "mat.emit"), g.leaf(Kind::F, "mat.alpha"));
    let never = g.constant(Kind::B, 0);
    let c = diffuse_and_rest(&mut g, albedo, emit);
    let mut roots = c.roots();
    roots.extend([a, never]);
    let s = glass_surface(&mut g, &c, Blend::OneSrcAlpha, &roots, &[]).unwrap();
    assert_eq!(s.albedo, Some([albedo; 3]));
    assert_eq!(s.emission, Some([emit; 3]));
    let v = values(&g, &[s.transmission.unwrap()[0], a], 17);
    assert!((v[0] - v[1]).abs() < 1e-6, "{v:?}");
}

/// DisplayScreen clamps outgoing radiance to zero after frag_basic. The
/// storage clamp must not turn diffuse + specular + emission into one
/// specular term with coefficient one.
#[test]
fn a_terminal_zero_radiance_clamp_keeps_the_light_coefficients_and_emission() {
    let mut x = glass(|_, _, r| r);
    let plain = cut(&mut x.g, &light(), &x.witness, &BTreeMap::new(), &roles(), [x.colour; 3]).unwrap();
    let zero = x.g.float(0.0);
    let clamped = x.g.op(ScalarOp::Max, &[x.colour, zero]);
    let after = cut(&mut x.g, &light(), &x.witness, &BTreeMap::new(), &roles(), [clamped; 3]).unwrap();
    assert_eq!(after, plain);
}

/// `Reflectance_SingleColourBlend` limits the colour to the half-float range
/// after `max(colour, 0)` of the material (`HoloDevice_ApplyInterference`):
/// `min(max(colour, 0), 64512)`, in either order (WOR-3875).
#[test]
fn a_zero_radiance_clamp_inside_the_range_limit_keeps_the_light_coefficients_and_emission() {
    let mut x = glass(|_, _, r| r);
    let plain = cut(&mut x.g, &light(), &x.witness, &BTreeMap::new(), &roles(), [x.colour; 3]).unwrap();
    let (zero, limit) = (x.g.float(0.0), x.g.float(64512.0));
    let low = x.g.op(ScalarOp::Max, &[x.colour, zero]);
    let inside = x.g.op(ScalarOp::Min, &[low, limit]);
    let high = x.g.op(ScalarOp::Min, &[x.colour, limit]);
    let outside = x.g.op(ScalarOp::Max, &[high, zero]);
    for colour in [inside, outside] {
        assert_eq!(cut(&mut x.g, &light(), &x.witness, &BTreeMap::new(), &roles(), [colour; 3]).unwrap(), plain);
    }
    // A limit inside the picture's range is a step of the look, not a storage limit.
    let one = x.g.float(1.0);
    let saturated = x.g.op(ScalarOp::Min, &[low, one]);
    let after = cut(&mut x.g, &light(), &x.witness, &BTreeMap::new(), &roles(), [saturated; 3]);
    assert_ne!(after.ok(), Some(plain));
}
