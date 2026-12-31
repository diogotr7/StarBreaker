//! The old `Hair` family's two-lobe graphs (lighting type `hair_lobes`).
//!
//! Without game data: the shipped tables have one `Hair` table with the cap
//! pass and the transparent pass, and a `hair_lobes` graph is reported as a
//! compatibility graph, not as a compiled translation.
//!
//! On the user's own game data (`STARBREAKER_TEST_P4K`, else the archive that
//! the CLI finds; skipped when there is none): the cap material `cap_m` of
//! `f_undercut_hair_27.mtl` gets a `hair_lobes` graph through the SRC1_ALPHA
//! cap pass (`HairPS`), and its sorted strand material through the SRC1_ALPHA
//! transparent pass (`HairTransparentPS`), each with target-one alpha as its
//! opacity.

use std::collections::BTreeSet;

use starbreaker_p4k::MappedP4k;
use starbreaker_shadergraph::LightingType;
use starbreaker_shadergraph::binding::Blend;
use starbreaker_shadergraph::graph::Op;

use super::record::{GraphClass, GraphStats, Report};
use super::{ShaderGraphs, SubMaterial, graph_path, load_material_file};

const WITNESS: &str = "Data/Objects/Characters/Human/heads/shared/hair/mtl_var/f_undercut_hair_01/f_undercut_hair_27.mtl";
const INSTANCE_OPACITY: &str = "cbInstanceBuffer.InstanceBuffer[*].forwardInstData.opacity";
const HAIR_OUTPUTS: [&str; 6] = [
    "hair_tangent",
    "hair_exponent",
    "hair_colour",
    "hair_tangent_secondary",
    "hair_exponent_secondary",
    "hair_colour_secondary",
];

#[test]
fn the_shipped_tables_have_the_old_hair_table_with_both_passes() {
    let tables = starbreaker_shadergraph::binding::tables().unwrap();
    let hair: Vec<_> = tables.iter().filter(|t| t.family == "Hair").collect();
    assert_eq!(hair.len(), 1);
    let passes: Vec<_> = hair[0].forward.iter().map(|p| (p.entry.as_str(), p.flag.as_deref(), p.blend)).collect();
    assert_eq!(
        passes,
        [("HairPS", Some("HAIR_CAP"), Blend::Source1Alpha), ("HairTransparentPS", None, Blend::Source1Alpha)]
    );
    let lit = hair[0].lit.as_ref().expect("old Hair is lit");
    assert!(lit.flag.is_none() && lit.roles.hair.is_some(), "both passes are lit with the hair roles");
}

#[test]
fn a_hair_lobes_graph_is_a_compatibility_prototype() {
    assert_eq!(GraphClass::of(LightingType::HairLobes), GraphClass::CompatibilityPrototype);
    for t in [LightingType::Standard, LightingType::Glass, LightingType::Unlit, LightingType::Hair] {
        assert_eq!(GraphClass::of(t), GraphClass::CompiledTranslation, "{t:?}");
    }
    // The report keeps the two apart, per graph file and in the log lines.
    let mut report = Report::default();
    let stats = |class| GraphStats {
        class,
        // Synthetic sizes and proof numbers.
        scalar_nodes: 3,
        tidy_nodes: 2,
        regions: 1,
        texture_reads: 1,
        volume_textures: 0,
        inputs: 1,
        before_encode: None,
        compared: 40,
        set_aside: 0,
        worst_error: 0.0,
    };
    report.graph("Hair", "lobes", stats(GraphClass::of(LightingType::HairLobes)));
    report.graph("Hair", "unlit", stats(GraphClass::of(LightingType::Unlit)));
    let json = report.to_json();
    assert_eq!(json["families"]["Hair"]["graphs"]["lobes"]["class"], "compatibility_prototype");
    assert_eq!(json["families"]["Hair"]["graphs"]["unlit"]["class"], "compiled_translation");
    assert!(report.summary().iter().any(|l| l.contains("1 new graphs are compatibility prototypes")));
}

fn p4k() -> Option<MappedP4k> {
    let path = std::env::var_os("STARBREAKER_TEST_P4K")
        .map(std::path::PathBuf::from)
        .or_else(|| starbreaker_common::discover::find_p4k().ok().map(|p| p.path));
    let Some(path) = path else {
        eprintln!("skipping: no Data.p4k");
        return None;
    };
    Some(MappedP4k::open(path).expect("open p4k"))
}

/// The `hair_lobes` graph of `sub`: the pass it selects (`entry`, SRC1_ALPHA),
/// every hair output, and target-one alpha (the instance opacity) as its
/// opacity root.
fn assert_two_lobe_graph(p4k: &MappedP4k, graphs: &mut ShaderGraphs, sub: &SubMaterial, entry: &str) {
    let (record, files) = graphs.material_graph_files(p4k, sub).unwrap_or_else(|e| panic!("{}: {e}", sub.name));
    let key = record["variant_key"].as_str().expect("a variant key");
    let path = graph_path(key);
    let (_, bytes) = files.iter().find(|(p, _)| *p == path).expect("the graph file is written");
    // The file is a valid contract graph.
    let graph = starbreaker_shadergraph::parse_graph(std::str::from_utf8(bytes).unwrap())
        .unwrap_or_else(|e| panic!("the graph file does not validate: {e:?}"));
    assert_eq!(graph.outputs.lighting_type, LightingType::HairLobes);
    let written: BTreeSet<&str> =
        graph.outputs.values().into_iter().filter(|(_, _, r)| r.is_some()).map(|(name, _, _)| name).collect();
    for name in HAIR_OUTPUTS.iter().chain(&["albedo", "normal", "emission", "transmission"]) {
        assert!(written.contains(name), "{}: no output {name}: {written:?}", sub.name);
    }

    // The SRC1_ALPHA pass; its opacity root is target-one alpha, which reads
    // the instance opacity (target-zero alpha is depth metadata).
    let table = graphs.shared.table(sub).unwrap();
    let prepared = graphs.prepare(table, sub).unwrap();
    assert_eq!(prepared.selected.colour.entry, entry, "{}", sub.name);
    assert_eq!(prepared.selected.blend, Some(Blend::Source1Alpha));
    let translated = prepared.translated.as_ref().as_ref().unwrap();
    assert!(translated.hair.is_some(), "the hair cut, not the glass cut");
    let opacity = translated.roots[translated.roots.len() - 2];
    let leaves: BTreeSet<&str> = translated
        .graph
        .live(&[opacity])
        .into_iter()
        .filter_map(|n| match &translated.graph.node(n).op {
            Op::Leaf(leaf) => Some(leaf.as_str()),
            _ => None,
        })
        .collect();
    assert!(leaves.contains(INSTANCE_OPACITY), "the opacity root is not target-one alpha: {leaves:?}");
}

#[test]
fn the_cap_gets_a_two_lobe_graph_through_the_cap_pass() {
    let Some(p4k) = p4k() else { return };
    let file = load_material_file(&p4k, WITNESS).expect("the witness material file loads");
    let sub = file.materials.iter().find(|s| s.name == "cap_m").expect("the witness has cap_m");
    assert_eq!(sub.shader, "Hair");
    let mut graphs = ShaderGraphs::open(&p4k, None).unwrap();
    assert_two_lobe_graph(&p4k, &mut graphs, sub, "HairPS");
}

#[test]
fn a_sorted_strand_material_gets_a_two_lobe_graph_through_the_transparent_pass() {
    let Some(p4k) = p4k() else { return };
    let mut graphs = ShaderGraphs::open(&p4k, None).unwrap();
    let file = load_material_file(&p4k, WITNESS).expect("the witness material file loads");
    let table = graphs.shared.table(file.materials.iter().find(|s| s.shader == "Hair").expect("a hair material")).unwrap();
    let source = graphs.shared.opened().unwrap();
    let sorted: Vec<_> = file
        .materials
        .iter()
        .filter(|s| s.shader == "Hair")
        .filter(|s| !graphs.shared.flags(source, table, s).iter().any(|f| f == "HAIR_CAP"))
        .cloned()
        .collect();
    assert!(!sorted.is_empty(), "the witness file has a sorted old Hair submaterial");
    for sub in &sorted {
        assert_two_lobe_graph(&p4k, &mut graphs, sub, "HairTransparentPS");
    }
}
