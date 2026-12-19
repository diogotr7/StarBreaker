//! The two-lobe hair cut (`tidy::hair`) on small synthetic graphs with the
//! shape of the compiled old `Hair` cap pass: two Kajiya-Kay lobes
//! `pow(sqrt(max(1 - (T.H)^2, 0.01)), e)`, each on its own shifted tangent,
//! summed and then lit; a wrapped diffuse term under the albedo; the
//! atmosphere as `in + out * colour`. All names and values are synthetic.

use std::collections::BTreeMap;

use starbreaker_shadergraph::binding::Blend;
use starbreaker_shadergraph::graph::{Graph, Kind, NodeId, ScalarOp};
use starbreaker_shadergraph::light::LightRule;
use starbreaker_shadergraph::tidy::hair::{HairLobeRule, HairRoles, cut, surface};
use starbreaker_shadergraph::tidy::lit::Signature;

fn sig(with: &[&str], without: &[&str]) -> Signature {
    Signature { with: with.iter().map(|s| s.to_string()).collect(), without: without.iter().map(|s| s.to_string()).collect() }
}

fn roles() -> HairRoles {
    HairRoles {
        normal: vec![sig(&["in.n"], &["in.t"])],
        lobes: [
            HairLobeRule {
                tangent: vec![sig(&["in.t", "mat.shift"], &["mat.shift2"])],
                exponent: vec![sig(&["mat.gloss"], &["mat.width"])],
                colour: vec![sig(&["mat.r"], &[])],
            },
            HairLobeRule {
                tangent: vec![sig(&["mat.shift2"], &[])],
                exponent: vec![sig(&["mat.width"], &[])],
                colour: vec![sig(&["mat.sec", "mat.alb"], &[])],
            },
        ],
    }
}

fn light() -> LightRule {
    LightRule { sources: vec!["sun".into()] }
}

/// What to change in the hair colour, for the refusal cases.
#[derive(Default, Clone, Copy)]
struct Shape {
    /// The second lobe's base reads both tangents.
    mixed_tangent: bool,
    /// A light-free surface factor multiplies the lobe sum after the join.
    factor_after_join: bool,
    /// The shader has one lobe only.
    one_lobe: bool,
}

struct Hair {
    g: Graph,
    colour: [NodeId; 3],
    normal: [NodeId; 3],
    t1: [NodeId; 3],
    t2: [NodeId; 3],
    e1: NodeId,
    e2: NodeId,
    r: [NodeId; 3],
    sec: [NodeId; 3],
    alb: [NodeId; 3],
    out: NodeId,
    inscatter: NodeId,
}

fn dot(g: &mut Graph, a: [NodeId; 3], b: [NodeId; 3]) -> NodeId {
    let p: Vec<NodeId> = (0..3).map(|i| g.op(ScalarOp::Mul, &[a[i], b[i]])).collect();
    let s = g.op(ScalarOp::Add, &[p[0], p[1]]);
    g.op(ScalarOp::Add, &[s, p[2]])
}

/// `pow(sqrt(max(1 - (T.H)^2, 0.01)), e)`.
fn kajiya_kay(g: &mut Graph, t: [NodeId; 3], h: [NodeId; 3], e: NodeId) -> NodeId {
    let d = dot(g, t, h);
    let d2 = g.op(ScalarOp::Mul, &[d, d]);
    let one = g.float(1.0);
    let s = g.op(ScalarOp::Sub, &[one, d2]);
    let floor = g.float(0.01);
    let s = g.op(ScalarOp::Max, &[s, floor]);
    let s = g.op(ScalarOp::Sqrt, &[s]);
    g.op(ScalarOp::Pow, &[s, e])
}

fn hair(shape: Shape) -> Hair {
    let mut g = Graph::new();
    let xyz = |g: &mut Graph, p: &str| ["x", "y", "z"].map(|c| g.leaf(Kind::F, &format!("{p}.{c}")));
    let n = xyz(&mut g, "in.n");
    let t = xyz(&mut g, "in.t");
    let v = xyz(&mut g, "in.v");
    let l = xyz(&mut g, "sun.dir");
    let sun = g.leaf(Kind::F, "sun.colour");
    let r = xyz(&mut g, "mat.r");
    let sec = xyz(&mut g, "mat.sec");
    let alb = xyz(&mut g, "mat.alb");
    let (shift, shift2) = (g.leaf(Kind::F, "mat.shift"), g.leaf(Kind::F, "mat.shift2"));
    let (gloss, width) = (g.leaf(Kind::F, "mat.gloss"), g.leaf(Kind::F, "mat.width"));
    let wrap = g.leaf(Kind::F, "mat.wrap");
    let extra = g.leaf(Kind::F, "mat.extra");
    let out = g.leaf(Kind::F, "scat.out");
    let inscatter = g.leaf(Kind::F, "scat.in");
    // Shifted tangents: T + shift * N.
    let shift2 = g.op(ScalarOp::Add, &[shift, shift2]);
    let t1 = [0, 1, 2].map(|i| {
        let s = g.op(ScalarOp::Mul, &[shift, n[i]]);
        g.op(ScalarOp::Add, &[t[i], s])
    });
    let t2 = [0, 1, 2].map(|i| {
        let s = g.op(ScalarOp::Mul, &[shift2, n[i]]);
        let base = if shape.mixed_tangent { g.op(ScalarOp::Add, &[t[i], t1[i]]) } else { t[i] };
        g.op(ScalarOp::Add, &[base, s])
    });
    // Exponents: 2^(10 g + 1) and 2^(10 g / width + 1).
    let (lo, hi, ten, one) = (g.float(0.5), g.float(0.9), g.float(10.0), g.float(1.0));
    let gc = g.op(ScalarOp::Clamp, &[gloss, lo, hi]);
    let g10 = g.op(ScalarOp::Mul, &[gc, ten]);
    let a1 = g.op(ScalarOp::Add, &[one, g10]);
    let e1 = g.op(ScalarOp::Exp2, &[a1]);
    let gw = g.op(ScalarOp::Div, &[g10, width]);
    let a2 = g.op(ScalarOp::Add, &[one, gw]);
    let e2 = g.op(ScalarOp::Exp2, &[a2]);
    // Half vector and N.L read the light.
    let h = [0, 1, 2].map(|i| g.op(ScalarOp::Add, &[l[i], v[i]]));
    let p1 = kajiya_kay(&mut g, t1, h, e1);
    let p2 = kajiya_kay(&mut g, t2, h, e2);
    let ndl = dot(&mut g, n, l);
    let lit = g.op(ScalarOp::Mul, &[ndl, sun]);
    let half = g.float(0.5);
    let wrapped = g.op(ScalarOp::Add, &[ndl, wrap]);
    let wrapped = g.op(ScalarOp::Mul, &[wrapped, half]);
    let diffuse = g.op(ScalarOp::Mul, &[wrapped, sun]);
    let colour = [0, 1, 2].map(|c| {
        let lobe1 = g.op(ScalarOp::Mul, &[p1, r[c]]);
        let lobe2 = g.op(ScalarOp::Mul, &[sec[c], p2]);
        let lobe2 = g.op(ScalarOp::Mul, &[lobe2, alb[c]]);
        let mut lobes = if shape.one_lobe { lobe1 } else { g.op(ScalarOp::Add, &[lobe1, lobe2]) };
        if shape.factor_after_join {
            lobes = g.op(ScalarOp::Mul, &[lobes, extra]);
        }
        let spec = g.op(ScalarOp::Mul, &[lobes, lit]);
        let diff = g.op(ScalarOp::Mul, &[alb[c], diffuse]);
        let sum = g.op(ScalarOp::Add, &[spec, diff]);
        let scaled = g.op(ScalarOp::Mul, &[out, sum]);
        g.op(ScalarOp::Add, &[inscatter, scaled])
    });
    Hair { g, colour, normal: n, t1, t2, e1, e2, r, sec, alb, out, inscatter }
}

fn equal(g: &Graph, a: &[NodeId], b: &[NodeId]) -> bool {
    (0..16u64).all(|seed| {
        let values = |roots: &[NodeId]| -> Vec<f32> {
            g.evaluate(roots, &mut starbreaker_shadergraph::difftest::RandomInputs { seed }).into_iter().map(f32::from_bits).collect()
        };
        let (x, y) = (values(a), values(b));
        x.iter().zip(&y).all(|(p, q)| (p - q).abs() <= 1e-4 * p.abs().max(q.abs()).max(1.0) || (p.is_nan() && q.is_nan()))
    })
}

#[test]
fn the_two_lobes_their_tangents_exponents_and_colours() {
    let mut h = hair(Shape::default());
    let c = cut(&mut h.g, &light(), &BTreeMap::new(), &BTreeMap::new(), &roles(), h.colour).unwrap();
    assert_eq!(c.normal, h.normal);
    assert_eq!(c.tangent, [h.t1, h.t2]);
    assert_eq!(c.exponent, [h.e1, h.e2]);
    for ch in 0..3 {
        let primary = h.g.op(ScalarOp::Mul, &[h.r[ch], h.out]);
        let secondary = h.g.op(ScalarOp::Mul, &[h.sec[ch], h.alb[ch]]);
        let secondary = h.g.op(ScalarOp::Mul, &[secondary, h.out]);
        let albedo = h.g.op(ScalarOp::Mul, &[h.alb[ch], h.out]);
        assert!(equal(&h.g, &[c.colour[0][ch]], &[primary]), "primary colour of channel {ch}");
        assert!(equal(&h.g, &[c.colour[1][ch]], &[secondary]), "secondary colour of channel {ch}");
        assert!(equal(&h.g, &[c.albedo[ch]], &[albedo]), "albedo of channel {ch}");
        assert_eq!(c.rest[ch], h.inscatter);
    }
}

#[test]
fn a_lobe_on_both_tangents_is_refused() {
    let mut h = hair(Shape { mixed_tangent: true, ..Shape::default() });
    let e = cut(&mut h.g, &light(), &BTreeMap::new(), &BTreeMap::new(), &roles(), h.colour).unwrap_err();
    assert!(e.contains("tangent"), "{e}");
}

#[test]
fn a_surface_factor_after_the_lobe_sum_is_refused() {
    let mut h = hair(Shape { factor_after_join: true, ..Shape::default() });
    let e = cut(&mut h.g, &light(), &BTreeMap::new(), &BTreeMap::new(), &roles(), h.colour).unwrap_err();
    assert!(e.contains("after the lobes"), "{e}");
}

#[test]
fn a_shader_with_one_lobe_is_refused() {
    let mut h = hair(Shape { one_lobe: true, ..Shape::default() });
    let e = cut(&mut h.g, &light(), &BTreeMap::new(), &BTreeMap::new(), &roles(), h.colour).unwrap_err();
    assert!(e.contains("lobe"), "{e}");
}

#[test]
fn the_source_one_alpha_surface_scales_the_light_weights_and_passes_the_rest() {
    let mut h = hair(Shape::default());
    let c = cut(&mut h.g, &light(), &BTreeMap::new(), &BTreeMap::new(), &roles(), h.colour).unwrap();
    let alpha = h.g.leaf(Kind::F, "mat.alpha");
    let discard = h.g.leaf(Kind::B, "mat.discard");
    let mut roots = c.roots();
    roots.extend([alpha, discard]);
    let s = surface(&mut h.g, &c, Blend::Source1Alpha, &roots).unwrap();
    let colour = [s.hair_colour.expect("primary colour"), s.hair_colour_secondary.expect("secondary colour")];
    for ch in 0..3 {
        let want = h.g.op(ScalarOp::Mul, &[c.albedo[ch], alpha]);
        assert!(equal(&h.g, &[s.albedo.unwrap()[ch]], &[want]), "albedo {ch}");
        for lobe in 0..2 {
            let want = h.g.op(ScalarOp::Mul, &[c.colour[lobe][ch], alpha]);
            assert!(equal(&h.g, &[colour[lobe][ch]], &[want]), "lobe {lobe} colour {ch}");
        }
        let one = h.g.float(1.0);
        let want = h.g.op(ScalarOp::Sub, &[one, alpha]);
        assert!(equal(&h.g, &[s.transmission.unwrap()[ch]], &[want]), "transmission {ch}");
        let want = h.g.op(ScalarOp::Mul, &[h.inscatter, alpha]);
        assert!(equal(&h.g, &[s.emission.unwrap()[ch]], &[want]), "emission {ch}");
    }
    assert_eq!([s.hair_tangent, s.hair_tangent_secondary], [Some(h.t1), Some(h.t2)]);
    assert_eq!([s.hair_exponent, s.hair_exponent_secondary], [Some(h.e1), Some(h.e2)]);
    assert_eq!(s.normal, Some(h.normal));
    assert_eq!(s.discard, Some(discard));
}

#[test]
fn a_blend_other_than_alpha_is_refused() {
    let mut h = hair(Shape::default());
    let c = cut(&mut h.g, &light(), &BTreeMap::new(), &BTreeMap::new(), &roles(), h.colour).unwrap();
    let mut roots = c.roots();
    let (a, d) = (h.g.float(1.0), h.g.leaf(Kind::B, "mat.discard"));
    roots.extend([a, d]);
    assert!(surface(&mut h.g, &c, Blend::Additive, &roots).is_err());
}
