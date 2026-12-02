//! Tests of the shader graph export on synthetic material files and
//! synthetic cache entries. Nothing here comes from the game.

use std::collections::{BTreeMap, BTreeSet};

use starbreaker_shadercache::{Masks, Permutation, Stage};

use super::select::best_permutation;
use super::values::{ParamDefaults, material_values, numbers};
use crate::mtl::{MtlFile, parse_mtl};

fn mtl(xml: &str) -> MtlFile {
    parse_mtl(&crate::test_xml::encode(xml)).expect("the synthetic material file parses")
}

const LAYER: &str = r#"<Material Name="paint_a" Shader="Layer" StringGenMask="%DETAIL" Diffuse="0.5,0.25,1" Specular="0.04,0.04,0.04" Shininess="128">
  <PublicParams LayerTiling="4" DetailBump="0.5"/>
</Material>"#;

const HULL: &str = r#"<Material Name="hull" Shader="HardSurface" StringGenMask="%WEAR_LAYER%VERTCOLORS">
  <PublicParams WearBlendBase="0.25" Offset="1,2,3,4" Label="not a number"/>
  <MatLayers>
    <Layer Name="Primary" Path="layers/paint_a.mtl" TintColor="1,0.5,0.25" PaletteTint="2" GlossMult="0.5" UVTiling="2"/>
  </MatLayers>
</Material>"#;

/// Defaults by family, as the decoded shader source would give them.
struct Defaults;

impl ParamDefaults for Defaults {
    fn defaults(&self, family: &str, flags: &BTreeSet<String>) -> BTreeMap<String, Vec<f32>> {
        match family {
            "HardSurface" => BTreeMap::from([
                ("WearBlendBase".to_owned(), vec![0.0]),
                ("MacroTiling".to_owned(), vec![1.0]),
                // A default that the material's flags select.
                ("WearScale".to_owned(), vec![if flags.contains("WEAR_LAYER") { 2.0 } else { 9.0 }]),
            ]),
            "Layer" => BTreeMap::from([
                ("LayerTiling".to_owned(), vec![1.0]),
                ("DetailTiling".to_owned(), vec![if flags.contains("DETAIL") { 8.0 } else { 1.0 }]),
            ]),
            _ => BTreeMap::new(),
        }
    }
}

fn hull() -> crate::mtl::SubMaterial {
    let layer = mtl(LAYER);
    let mut hull = mtl(HULL);
    let mut sub = hull.materials.remove(0);
    sub.layers[0].resolved_material = Some(layer.materials[0].resolved_layer_material());
    sub
}

#[test]
fn numbers_are_read_from_the_text_of_an_attribute() {
    assert_eq!(numbers("0.25"), Some(vec![0.25]));
    assert_eq!(numbers("1, 0.5,0"), Some(vec![1.0, 0.5, 0.0]));
    assert_eq!(numbers("metal_dense"), None);
    assert_eq!(numbers(""), None);
    assert_eq!(numbers("1,,2"), None);
}

#[test]
fn public_parameters_take_the_material_value_then_the_shader_default() {
    let v = material_values(&hull(), &Defaults, true);
    assert_eq!(v.params["WearBlendBase"], [0.25]);
    assert_eq!(v.params["MacroTiling"], [1.0]);
    assert_eq!(v.params["WearScale"], [2.0]);
    assert_eq!(v.params["Offset"], [1.0, 2.0, 3.0, 4.0]);
    assert!(!v.params.contains_key("Label"));
    assert!(v.has_palette);
}

#[test]
fn a_layer_gives_its_own_attributes_and_those_of_its_material() {
    let v = material_values(&hull(), &Defaults, false);
    let primary = &v.layers["Primary"].sources;
    assert_eq!(primary["layer.TintColor"], [1.0, 0.5, 0.25]);
    assert_eq!(primary["layer.PaletteTint"], [2.0]);
    assert_eq!(primary["layer.GlossMult"], [0.5]);
    assert_eq!(primary["material.Diffuse"], [0.5, 0.25, 1.0]);
    assert_eq!(primary["material.Shininess"], [128.0]);
    // From the layer's material file, then from the default of its shader
    // with the flags of that file.
    assert_eq!(primary["param.LayerTiling"], [4.0]);
    assert_eq!(primary["param.DetailTiling"], [8.0]);
    assert_eq!(primary["param.DetailBump"], [0.5]);
    // An attribute that the layer entry does not have is not invented.
    assert!(!primary.contains_key("layer.WearTint"));
    assert!(!v.has_palette);
}

#[test]
fn a_layer_with_no_material_file_gives_only_its_own_attributes() {
    let mut sub = hull();
    sub.layers[0].resolved_material = None;
    let v = material_values(&sub, &Defaults, false);
    let primary = &v.layers["Primary"].sources;
    assert!(primary.contains_key("layer.UVTiling"));
    assert!(!primary.keys().any(|k| k.starts_with("material.") || k.starts_with("param.")));
}

fn perm(entry: &str, gl: u64, rt: Option<u64>, mdv: Option<u64>) -> Permutation {
    Permutation {
        path: format!("Demo@{entry}({gl:x})({rt:?})({mdv:?})"),
        shader: "Demo".to_owned(),
        entry: entry.to_owned(),
        stage: Stage::Pixel,
        api: "Vulkan".to_owned(),
        masks: Masks { gl: Some(gl), rt, mdv },
    }
}

#[test]
fn the_shader_with_the_nearest_flags_and_no_runtime_flag_is_chosen() {
    let perms = [
        perm("DemoZPassPS", 0b0111, Some(0), None),
        perm("DemoZPassPS", 0b0101, Some(4), None),
        perm("DemoZPassPS", 0b0101, Some(0), Some(2)),
        perm("DemoZPassPS", 0b0101, Some(0), None),
        perm("DemoZPassPS", 0b0001, Some(0), None),
        // Another pass with exactly the wanted flags.
        perm("DemoShadowPS", 0b0101, Some(0), None),
    ];
    let best = best_permutation(perms.iter(), "Demo", "DemoZPassPS", 0b0101).unwrap();
    assert_eq!(best.path, perms[3].path);
    // No exact fit: fewest missing flags first, then fewest extra.
    let best = best_permutation(perms.iter(), "Demo", "DemoZPassPS", 0b1101).unwrap();
    assert_eq!(best.path, perms[3].path);
    assert!(best_permutation(perms.iter(), "Demo", "DemoForwardPS", 1).is_none());
    assert!(best_permutation(perms.iter(), "Other", "DemoZPassPS", 1).is_none());
}

// ---- textures ----------------------------------------------------------------

use starbreaker_shadergraph::binding::Table;
use starbreaker_shadergraph::emit::Channel;
use starbreaker_shadergraph::{Encoding, InputClass};

use super::textures::{DdsInfo, material_textures, volume_atlas};

const TEXTURE_TABLE: &str = r#"{
  "family": "Demo", "gbuffer_entry": "DemoPS", "material_block": "MAT.", "stage_input_prefix": "in.",
  "view_prefixes": [], "layer_words": {}, "palette": {"entries_prefix": "PAL[", "words": {}},
  "instance_words": {}, "instance_floats": {}, "instance_textures": {},
  "layer_textures": {
    "Colour": {"slot": "TexSlot1"},
    "Normal": {"slot": "TexSlot2"},
    "Gloss": {"slot": "TexSlot2", "attached": true},
    "Mask": {"slot": "TexSlot8", "absent": [1.0, 1.0, 1.0, 1.0]},
    "Height": {"slot": "TexSlot3"}
  },
  "material_textures": {"MacroMap": {"slot": "TexSlot1"}},
  "engine_textures": {},
  "clamp_samplers": [],
  "lighting_models": {}
}"#;

fn slot(slot: &str, role: &str, source: &str, export: Option<&str>) -> serde_json::Value {
    serde_json::json!({"slot": slot, "role": role, "is_virtual": source.starts_with('$'),
                       "source_path": source, "export_path": export})
}

/// A normal map slot whose exported image has the gloss in its alpha.
fn normal_slot(with_gloss: bool) -> serde_json::Value {
    let mut s = slot("TexSlot2", "normal_gloss", "tex/paint_ddna.tif", Some("Data/tex/paint_ddna_TEX0.png"));
    if with_gloss {
        s["alpha_semantic"] = "smoothness".into();
    }
    s
}

fn record() -> serde_json::Value {
    record_with(normal_slot(true))
}

fn record_with(normal: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "texture_slots": [slot("TexSlot1", "base_color", "tex/macro.tif", Some("Data/tex/macro_TEX0.png"))],
        "layer_manifest": [{
            "name": "Base",
            "texture_slots": [
                slot("TexSlot1", "base_color", "tex/paint_diff.tif", Some("Data/tex/paint_diff_TEX0.png")),
                normal,
                slot("TexSlot3", "height", "$Virtual", None),
            ],
        }],
    })
}

fn info(path: &str) -> Option<DdsInfo> {
    Some(DdsInfo { srgb: path.contains("diff"), signed: path.contains("ddna") })
}

#[test]
fn the_textures_of_a_material_come_from_the_slots_of_its_record() {
    let table = Table::parse(TEXTURE_TABLE).unwrap();
    let t = material_textures(&table, &record(), &mut info);

    let colour = &t.inputs["Base_Colour"];
    assert_eq!((colour.class, colour.encoding), (InputClass::Texture, Encoding::Srgb));
    assert_eq!(colour.channels, [Channel::Color(0), Channel::Color(1), Channel::Color(2), Channel::Alpha]);
    assert_eq!(t.paths["Base_Colour"], "Data/tex/paint_diff_TEX0.png");

    // A normal map: two signed channels. The exported image has no fourth one for it.
    let normal = &t.inputs["Base_Normal"];
    assert_eq!(normal.encoding, Encoding::Signed);
    assert_eq!(normal.channels[..2], [Channel::Color(0), Channel::Color(1)]);
    // The gloss is the image attached to the normal map: the alpha of the same file.
    let gloss = &t.inputs["Base_Gloss"];
    assert_eq!((gloss.encoding, gloss.channels[0]), (Encoding::Linear, Channel::Alpha));
    assert_eq!(t.paths["Base_Gloss"], t.paths["Base_Normal"]);

    let macro_map = &t.inputs["MacroMap"];
    assert_eq!((macro_map.encoding, t.paths["MacroMap"].as_str()), (Encoding::Linear, "Data/tex/macro_TEX0.png"));

    // No file in the slot: the rule's value if it has one, else nothing.
    assert_eq!(t.constants, BTreeMap::from([("Base_Mask".to_owned(), [1.0; 4])]));
    assert!(!t.inputs.contains_key("Base_Mask"));
    assert!(!t.inputs.contains_key("Base_Height") && !t.constants.contains_key("Base_Height"));
}

#[test]
fn a_texture_whose_format_is_not_known_has_no_input() {
    let table = Table::parse(TEXTURE_TABLE).unwrap();
    let t = material_textures(&table, &record(), &mut |_| None);
    assert!(t.inputs.is_empty() && t.paths.is_empty());
    // An attached image that the exported file does not have.
    let t = material_textures(&table, &record_with(normal_slot(false)), &mut info);
    assert!(t.inputs.contains_key("Base_Normal") && !t.inputs.contains_key("Base_Gloss"));
}

/// A synthetic volume file: 2 x 2 x 3, 24 bits, the colour masks of a
/// blue-green-red byte order.
fn volume_dds() -> Vec<u8> {
    let mut d = Vec::new();
    d.extend(b"DDS ");
    let mut header = [0u32; 31];
    header[0] = 124;
    (header[2], header[3], header[5]) = (2, 2, 3); // height, width, depth
    header[18] = 32; // pixel format: size
    header[19] = 0x40; // RGB
    header[21] = 24; // bits
    (header[22], header[23], header[24]) = (0x00FF_0000, 0x0000_FF00, 0x0000_00FF);
    for word in header {
        d.extend(word.to_le_bytes());
    }
    // Each pixel: blue = slice, green = row, red = column.
    for slice in 0..3u8 {
        for row in 0..2u8 {
            for column in 0..2u8 {
                d.extend([slice, row, column]);
            }
        }
    }
    d
}

#[test]
fn a_volume_texture_becomes_an_atlas_of_its_slices() {
    let atlas = volume_atlas(&volume_dds()).unwrap();
    assert_eq!((atlas.width, atlas.height, atlas.depth), (2, 2, 3));
    // 6 x 2 pixels, RGBA. Pixel (x, y) is column x % 2 of slice x / 2.
    assert_eq!(atlas.rgba.len(), 6 * 2 * 4);
    for y in 0..2usize {
        for x in 0..6usize {
            let p = &atlas.rgba[(y * 6 + x) * 4..][..4];
            assert_eq!(p, [(x % 2) as u8, y as u8, (x / 2) as u8, 255], "pixel {x},{y}");
        }
    }
    let mut flat = volume_dds();
    flat[4 + 5 * 4] = 1; // depth 1: not a volume
    assert!(volume_atlas(&flat).is_err());
    let mut compressed = volume_dds();
    compressed[4 + 19 * 4] = 0x04; // a compressed format
    assert!(volume_atlas(&compressed).is_err());
}
