//! The opt-in old `Hair` two-lobe prototype (`ShaderGraphOptions::hair_prototype`).
//!
//! Without game data: the option alone adds the prototype table, and a
//! `hair_lobes` graph is reported as a compatibility prototype, not as a
//! compiled translation.
//!
//! On the user's own game data (`STARBREAKER_TEST_P4K`, else the archive that
//! the CLI finds; skipped when there is none): the witness cap material
//! `cap_m` of `f_undercut_hair_27.mtl` gets a `hair_lobes` graph only with the
//! option, through the SRC1_ALPHA cap pass with target-one alpha as its
//! opacity; a sorted old `Hair` material is refused also with the option.

use std::collections::BTreeSet;

use starbreaker_p4k::MappedP4k;
use starbreaker_shadergraph::LightingType;
use starbreaker_shadergraph::binding::Blend;
use starbreaker_shadergraph::graph::Op;

use super::record::{GraphClass, GraphStats, Report};
use super::{ShaderGraphOptions, ShaderGraphs, export_tables, graph_path, load_material_file};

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

fn prototype() -> ShaderGraphOptions {
    ShaderGraphOptions { hair_prototype: true }
}

#[test]
fn only_the_option_adds_the_old_hair_table() {
    let families = |options: &ShaderGraphOptions| -> Vec<String> {
        export_tables(options).unwrap().into_iter().map(|t| t.family).collect()
    };
    let production = families(&ShaderGraphOptions::default());
    assert!(!production.iter().any(|f| f == "Hair"), "production routing has no old Hair table");
    let with = families(&prototype());
    assert_eq!(with.iter().filter(|f| *f == "Hair").count(), 1);
    assert_eq!(with.len(), production.len() + 1, "the option changes nothing else");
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

#[test]
fn the_witness_cap_gets_a_two_lobe_graph_only_with_the_option() {
    let Some(p4k) = p4k() else { return };
    let file = load_material_file(&p4k, WITNESS).expect("the witness material file loads");
    let sub = file.materials.iter().find(|s| s.name == "cap_m").expect("the witness has cap_m");
    assert_eq!(sub.shader, "Hair");

    // Without the option: no table, no graph (as before).
    let mut production = ShaderGraphs::open(&p4k, None).unwrap();
    let refused = production.material_graph(&p4k, sub).unwrap_err();
    assert!(refused.contains("no binding table for the family Hair"), "{refused}");

    let mut graphs = ShaderGraphs::open_with(&p4k, &prototype(), None).unwrap();
    let (record, files) = graphs.material_graph_files(&p4k, sub).unwrap_or_else(|e| panic!("cap_m: {e}"));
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
        assert!(written.contains(name), "no output {name}: {written:?}");
    }

    // The SRC1_ALPHA cap pass; its opacity root is target-one alpha, which
    // reads the instance opacity (target-zero alpha is depth metadata).
    let table = graphs.shared.table("Hair").unwrap();
    let prepared = graphs.prepare(table, sub).unwrap();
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
fn a_sorted_old_hair_material_is_refused_with_the_option() {
    let Some(p4k) = p4k() else { return };
    let mut graphs = ShaderGraphs::open_with(&p4k, &prototype(), None).unwrap();
    let table = graphs.shared.table("Hair").unwrap();
    let file = load_material_file(&p4k, WITNESS).expect("the witness material file loads");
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
        let refused = graphs.material_graph(&p4k, sub).unwrap_err();
        assert!(refused.contains("no pass for the flags"), "{}: {refused}", sub.name);
    }
}
