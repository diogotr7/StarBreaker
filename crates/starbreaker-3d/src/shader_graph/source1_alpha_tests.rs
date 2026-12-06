//! Forward opacity selection: SRC1_ALPHA uses the second target's alpha,
//! independently of colour alpha metadata and the unused second RGB values.

use super::*;

#[test]
fn source_one_opacity_is_not_depth_metadata_or_rgb() {
    let mut graph = Graph::new();
    let unused = graph.float(0.875); // Synthetic unused output.
    let depth = graph.float(-8.0); // Synthetic encoded depth metadata.
    let alpha = graph.float(0.625); // Synthetic opacity.
    let discard = graph.boolean(false);
    let t = starbreaker_shadergraph::Translation {
        graph,
        outputs: BTreeMap::from([
            ("out.var.SV_Target0".into(), vec![unused, unused, unused, depth]),
            ("out.var.SV_Target1".into(), vec![unused, unused, unused, alpha]),
        ]),
        discard,
        stats: Default::default(),
        witness: BTreeMap::new(),
    };
    assert_eq!(forward_opacity(&t, Blend::Source1Alpha).unwrap(), vec![alpha]);
    assert_eq!(forward_opacity(&t, Blend::Alpha).unwrap(), vec![depth]);
    assert_eq!(forward_opacity(&t, Blend::DualSource).unwrap(), vec![unused; 3]);
}

#[test]
fn source_one_opacity_refuses_a_missing_second_target() {
    let mut graph = Graph::new();
    let zero = graph.float(0.0);
    let discard = graph.boolean(false);
    let t = starbreaker_shadergraph::Translation {
        graph,
        outputs: BTreeMap::from([("out.var.SV_Target0".into(), vec![zero; 4])]),
        discard,
        stats: Default::default(),
        witness: BTreeMap::new(),
    };
    assert!(forward_opacity(&t, Blend::Source1Alpha).unwrap_err().contains("SV_TARGET1"));
}

#[test]
fn source_one_unlit_roots_do_not_bind_unused_depth_metadata() {
    let mut graph = Graph::new();
    let colour = graph.float(0.25); // Synthetic colour.
    let alpha = graph.float(0.625); // Synthetic opacity.
    let unavailable = graph.leaf(Kind::F, "unavailable-depth-metadata");
    let discard = graph.boolean(false);
    let mut t = starbreaker_shadergraph::Translation {
        graph,
        outputs: BTreeMap::from([
            ("out.var.SV_Target0".into(), vec![colour, colour, colour, unavailable]),
            ("out.var.SV_Target1".into(), vec![unavailable, unavailable, unavailable, alpha]),
        ]),
        discard,
        stats: Default::default(),
        witness: BTreeMap::new(),
    };
    let roots = forward_roots(&mut t, Blend::Source1Alpha).unwrap();
    assert!(!t.graph.live(&roots).contains(&unavailable));
    let surface = unlit(&mut t.graph, Blend::Source1Alpha, &roots).unwrap();
    assert_eq!(surface.alpha, Some(alpha));
}
