//! A HardSurface layer that names a file absent from the archive (WOR-2759),
//! and an Organic layer entry that names no file (WOR-4759): the engine keeps
//! the layer over its default block. The live test is gated
//! on `Data.p4k` (found as the CLI finds it; skips when absent).

use std::collections::{BTreeMap, BTreeSet};

use starbreaker_p4k::MappedP4k;
use starbreaker_shadergraph::binding::{Table, TableBinding, tables};
use starbreaker_shadergraph::graph::Kind;
use starbreaker_shadergraph::variant::Binding;

use super::textures::{DefaultTexel, NotOneValue, missing_layer_files, textures_no_slot};
use super::values::{ParamDefaults, fill_missing_layer_files, material_values};
use super::{ShaderGraphs, load_material_file};
use crate::mtl::SubMaterial;

const M60_INTERIOR: &str = "Materials/vehicles/manufacturer/ORIG/orig_int_master_01.mtl";

/// The ejection seat and dashboard metal of the M60 names a Wear file that
/// the archive does not have. The material still draws, so it has a graph.
#[test]
fn a_material_with_a_missing_layer_file_has_a_graph() {
    let Ok(found) = starbreaker_common::discover::find_p4k() else {
        eprintln!("skipping: no Data.p4k installed");
        return;
    };
    let p4k = MappedP4k::open(found.path).expect("open p4k");
    let file = load_material_file(&p4k, M60_INTERIOR).expect("the interior material loads");
    let sub = file.materials.iter().find(|s| s.name == "Panel_Tile_Metal_A").expect("the metal is in the file");
    let mut graphs = ShaderGraphs::open(&p4k, None).expect("the shader cache opens");
    if let Err(why) = graphs.material_graph(&p4k, sub) {
        panic!("{}: {why}", sub.name);
    }
}

fn table_of(family: &str) -> Table {
    tables().expect("the shipped tables parse").into_iter().find(|t| t.family == family).expect("the table of the family")
}

fn hard_surface() -> Table {
    table_of("HardSurface")
}

/// The synthetic hull with one layer whose file did not load.
fn hull(file_missing: bool) -> SubMaterial {
    let mut sub = super::tests::hull();
    sub.layers[0].resolved_material = None;
    sub.layers[0].file_missing = file_missing;
    sub
}

struct NoDefaults;

impl ParamDefaults for NoDefaults {
    fn defaults(&self, _: &str, _: &BTreeSet<String>) -> BTreeMap<String, Vec<f32>> {
        BTreeMap::new()
    }
}

/// The words of the layer entry's own attributes over the default block, not
/// the 8 zero words of a layer that is not there.
#[test]
fn a_layer_with_a_missing_file_packs_its_attributes_over_the_default_block() {
    let table = hard_surface();
    let word = |sub: &SubMaterial, layer: &str, word: &str| {
        let mut values = material_values(sub, &NoDefaults, false);
        fill_missing_layer_files(&mut values, sub, &table);
        TableBinding::new(&table, &values).value(Kind::I, &format!("PER_MATERIAL.{layer}.{word}"))
    };
    // Tint 1, 0.5, 0.25 over white (stored as the square root); specular and
    // gloss 0; falloff 1; tiling 2 over 1.
    for (name, expected) in [
        ("DiffRGB_DetailDiff", 0xFFB4_8080),
        ("SpecRGB_DetailBump", 0x0000_0080),
        ("Gloss_SSS_Falloff_ShadingModel", 0x0000_FF00),
        ("Tiling_DetailTiling", 0x4000_4000),
    ] {
        assert_eq!(word(&hull(true), "Primary", name), Some(expected), "{name}");
        // A file that is there and does not read is a fault: no default block.
        assert_eq!(word(&hull(false), "Primary", name), None, "{name}");
    }
    // A layer that the material does not have keeps the zero words.
    assert_eq!(word(&hull(true), "Wear", "DiffRGB_DetailDiff"), Some(0));
}

/// Each slot of the layer reads the engine's default texture, not the assumed
/// value of the table, and a default that does not read is not replaced.
#[test]
fn a_layer_with_a_missing_file_reads_the_engine_default_textures() {
    let table = hard_surface();
    let record = serde_json::json!({"layer_manifest": [{"name": "Primary", "texture_slots": []}]});
    let bound = |sub: &SubMaterial| {
        let mut out = textures_no_slot(&table, &record, &mut |_| unreachable!("no slot has a file"));
        missing_layer_files(&mut out, &table, sub, &mut |file| match file.rsplit('/').next() {
            Some("Grey.dds") => Err(NotOneValue::Image("two values".to_owned())),
            Some("GreyAlpha.dds") => Err(NotOneValue::Refused("synthetic failure".to_owned())),
            _ => Ok(DefaultTexel { file: file.to_owned(), channels: [0.125; 4], size: (4, 4) }),
        });
        out
    };
    let out = bound(&hull(true));
    for slot in ["Diffuse", "Normal", "Gloss", "Height", "Specular"] {
        let name = format!("Primary_{slot}");
        assert_eq!((out.constants[&name], out.sizes[&name]), ([0.125; 4], (4, 4)), "{name}");
        assert!(out.defaults.contains_key(&name) && !out.no_default.contains_key(&name), "{name}");
    }
    assert!(out.images["Primary_Blend"].ends_with("/Grey.dds") && !out.constants.contains_key("Primary_Blend"));
    assert!(out.missing["Primary_Detail"].contains("synthetic failure") && !out.constants.contains_key("Primary_Detail"));
    // The other layers, and a file that is there, keep the table's values.
    assert!(out.no_default.contains_key("Wear_Diffuse"));
    assert!(bound(&hull(false)).no_default.contains_key("Primary_Diffuse"));
}

/// An entry with no file, with the attributes of a dead tree of microTech.
fn stump(shader: &str) -> SubMaterial {
    let xml = format!(
        r#"<Material MtlFlags="524544" Shader="{shader}" StringGenMask="" Name="bark"><MatLayers>
            <Layer Name="Layer2" Path="" Submtl="variation" TintColor="1,1,1" WearTint="1,1,1" GlossMult="1"
                WearGloss="1" UVTiling="5" HeightBias="-1" HeightScale="0" PaletteTint="0"/>
        </MatLayers></Material>"#
    );
    super::tests::mtl(&xml).materials.remove(0)
}

/// The 8 words of the draws 4831 and 4889 of the frame of WOR-4745.
#[test]
fn a_layer_entry_with_no_file_has_the_words_of_the_captured_draw() {
    let words = |family: &str| {
        let (table, sub) = (table_of(family), stump(family));
        assert!(sub.layers.is_empty(), "an entry with no file is no layer for the other readers");
        let mut values = material_values(&sub, &NoDefaults, false);
        fill_missing_layer_files(&mut values, &sub, &table);
        let binding = TableBinding::new(&table, &values);
        [
            "DiffRGB_DetailDiff",
            "SpecRGB_DetailBump",
            "Tiling_DetailTiling",
            "Gloss_SSS_Falloff_ShadingModel",
            "WearDiffRGB_DetailGloss",
            "WearSpecRGB_WearGloss",
            "HeightScaleBias",
            "Padding_TintIdx",
        ]
        .map(|word| binding.value(Kind::I, &format!("PER_MATERIAL.Layer2.{word}")))
    };
    let captured = [0xFFFF_FF80, 0x80, 0x4500_4500, 0xFF00, 0xFFFF_FF80, 0, 0xBC00, 0];
    assert_eq!(words("Organic"), captured.map(Some));
    // The engine was not read for this case of the other family.
    assert_ne!(words("HardSurface"), captured.map(Some));
}

/// The images of the same draws.
#[test]
fn a_layer_entry_with_no_file_reads_the_images_of_the_captured_draw() {
    let table = table_of("Organic");
    let mut out = textures_no_slot(&table, &serde_json::json!({}), &mut |_| unreachable!("no slot has a file"));
    missing_layer_files(&mut out, &table, &stump("Organic"), &mut |file| {
        if file.ends_with("/ReplaceMeRelease.dds") {
            return Err(NotOneValue::Image("a pattern".to_owned()));
        }
        Ok(DefaultTexel { file: file.to_owned(), channels: [0.25; 4], size: (4, 4) })
    });
    assert_eq!(out.images["Layer2_Diffuse"], starbreaker_shadergraph::binding::NO_TEXTURE);
    for (slot, file) in [("Normal", "White_ddn"), ("Gloss", "White"), ("Detail", "GreyAlpha")] {
        let name = format!("Layer2_{slot}");
        assert!(out.defaults[&name].ends_with(&format!("/{file}.dds")) && out.constants.contains_key(&name), "{name}");
    }
}

/// An entry with no file does not hide an entry of the same name with a file.
#[test]
fn an_entry_with_no_file_does_not_replace_a_layer_that_has_one() {
    let table = table_of("Organic");
    let mut sub = super::tests::hull();
    let mut empty = stump("Organic").layers_without_file.remove(0);
    empty.name = sub.layers[0].name.clone();
    let name = empty.name.clone();
    sub.layers_without_file.push(empty);
    let before = material_values(&sub, &NoDefaults, false);
    let mut values = material_values(&sub, &NoDefaults, false);
    fill_missing_layer_files(&mut values, &sub, &table);
    assert!(before.layers[&name].has_material && values.layers[&name].has_material);
    assert_eq!(values.layers[&name].sources, before.layers[&name].sources);
}
