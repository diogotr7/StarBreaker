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
