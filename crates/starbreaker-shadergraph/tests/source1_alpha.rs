//! Regression checks for SRC1_ALPHA blending, where target zero alpha is metadata.
//! Synthetic values distinguish colour, depth metadata and the second target alpha.

use starbreaker_shadergraph::binding::Blend;
use starbreaker_shadergraph::graph::Graph;
use starbreaker_shadergraph::tidy::surface::unlit;
use starbreaker_shadergraph::tidy::lit::{LitCut, glass, opacity_roots};

#[test]
fn source_one_alpha_scales_colour_and_background() {
    let blend: Blend = serde_json::from_str("\"source1_alpha\"").expect("SRC1_ALPHA blend state");
    let mut graph = Graph::new();
    let rgb = [graph.float(0.125), graph.float(0.25), graph.float(0.375)];
    let metadata = graph.float(-8.0);
    let unused = graph.float(0.875);
    let alpha = graph.float(0.625);
    let discard = graph.boolean(false);
    let roots = [rgb[0], rgb[1], rgb[2], metadata, unused, unused, unused, alpha, discard];
    let surface = unlit(&mut graph, blend, &roots).unwrap();
    assert_eq!(surface.alpha, Some(alpha));
    for (channel, root) in surface.emission.unwrap().into_iter().enumerate() {
        assert_eq!(graph.const_bits(root), Some(([0.125f32, 0.25, 0.375][channel] * 0.625).to_bits()));
    }
    assert!(unlit(&mut graph, blend, &roots[..5]).is_err());
    // Exercise the existing wire contract as well as the scalar blend. The
    // captured JSON can also be rendered by the add-on's headless probe.
    let bindings = starbreaker_shadergraph::tidy::Bindings::default();
    let meta = starbreaker_shadergraph::tidy::Meta {
        source: starbreaker_shadergraph::Source {
            spirv_hash: "synthetic-source1-alpha".into(),
            translator_version: "synthetic".into(),
        },
        family: "Synthetic".into(),
        variant_key: "source1-alpha-probe".into(),
        lighting_type: starbreaker_shadergraph::LightingType::Unlit,
    };
    let document = starbreaker_shadergraph::tidy::tidy(&graph, &surface, &bindings, &meta).unwrap();
    starbreaker_shadergraph::validate(&document).unwrap();
    assert!(starbreaker_shadergraph::tidy::check::check(&graph, &surface, &bindings, &document, 40, 1e-4).unwrap().equal());
    println!("source1_alpha_graph={}", serde_json::to_string(&document).unwrap());
}

#[test]
fn lit_source_one_alpha_scales_each_light_weight() {
    let blend: Blend = serde_json::from_str("\"source1_alpha\"").unwrap();
    let mut graph = Graph::new();
    // All values are synthetic; the exporter selects the opacity root
    // from target one's alpha before constructing this cut.
    let zero = graph.float(0.0);
    let one = graph.float(1.0);
    let weight = graph.float(0.25);
    let alpha = graph.float(0.625);
    let discard = graph.boolean(false);
    let cut = LitCut {
        normal: [zero, zero, one],
        smoothness: weight,
        reflectance: [weight; 3],
        diffuse: std::array::from_fn(|_| vec![weight]),
        specular: std::array::from_fn(|_| vec![weight]),
        rest: [weight; 3],
    };
    let mut roots = cut.roots();
    roots.extend([alpha, discard]);
    assert_eq!(opacity_roots(blend), 1);
    let surface = glass(&mut graph, &cut, blend, &roots, &[]).unwrap();
    for vector in [surface.albedo, surface.specular_weight, surface.emission] {
        for root in vector.unwrap() {
            assert_eq!(graph.const_bits(root), Some((0.25f32 * 0.625).to_bits()));
        }
    }
    for root in surface.transmission.unwrap() {
        assert_eq!(graph.const_bits(root), Some((1.0f32 - 0.625).to_bits()));
    }
}
