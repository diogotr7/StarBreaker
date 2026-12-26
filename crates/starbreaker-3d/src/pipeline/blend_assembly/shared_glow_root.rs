//! The shared glow of a package on the root of `scene.blend`: [`root_properties`].
//!
//! The add-on's shared glow pass (`_shared_glow_control_payload` in `runtime/package_ops.py`) gives the root the
//! list of the decals with a glow texture and the value of the slider, 0. A package with a table of paints does
//! not get them here: its list follows the paint, and the add-on makes it when the panel asks.

use std::collections::{BTreeMap, HashMap};

use serde_json::{json, Map, Value};
use starbreaker_blend::IdPropValue;
use starbreaker_nodes::to_compact_python_json;

use super::package_files::{text, PackageFiles, ReadFiles};

/// Empty when no material of `sidecars` (the material files of the objects) has a shared glow.
pub(super) fn root_properties<'s>(files: &PackageFiles, sidecars: impl Iterator<Item = &'s str>) -> Vec<(String, IdPropValue)> {
    let mut read = HashMap::new();
    let mut targets = BTreeMap::new();
    for path in sidecars.filter(|path| !path.is_empty()) {
        let normalized = path.replace('\\', "/").to_lowercase();
        let records = ReadFiles::sidecar(&mut read, files, path).into_iter().flat_map(|sidecar| &sidecar.records);
        for record in records.filter(|record| is_target(record)) {
            let index = record.get("index").and_then(Value::as_u64).unwrap_or(0);
            targets.entry((normalized.clone(), index)).or_insert_with(|| {
                json!({
                    "material_sidecar": path, "source_material_index": index,
                    "submaterial_name": text(record, "submaterial_name").unwrap_or_default(),
                    "blender_material_name": text(record, "blender_material_name"),
                })
            });
        }
    }
    if targets.is_empty() {
        return Vec::new();
    }
    let control = json!({
        "label": "Shared Glow", "units": "emission_strength_delta", "min_strength": 0.0, "max_strength": 10.0,
        "default_strength": 0.0, "targets": targets.into_values().collect::<Vec<_>>(),
    });
    vec![
        ("starbreaker_shared_glow_control".to_string(), IdPropValue::String(to_compact_python_json(&control))),
        ("starbreaker_shared_glow_strength".to_string(), IdPropValue::Double(0.0)),
    ]
}

/// `_shared_glow_target_submaterial`: a decal with a glow texture, no relief and no stencil.
fn is_target(record: &Map<String, Value>) -> bool {
    let has_flag = |name: &str| record.get("decoded_feature_flags").and_then(|flags| flags.get(name)).and_then(Value::as_bool) == Some(true);
    let slots = record.get("texture_slots").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_object);
    let texture = slots.filter(|slot| text(slot, "slot") == Some("TexSlot1")).find_map(|slot| text(slot, "export_path").filter(|path| !path.is_empty()));
    text(record, "shader_family") == Some("MeshDecal")
        && !has_flag("has_parallax_occlusion_mapping")
        && !has_flag("has_stencil_map")
        && texture.is_some_and(|path| path.replace('\\', "/").to_lowercase().contains("/glows/"))
}

#[cfg(test)]
mod tests {
    use super::super::tests_scene_materials::file;
    use super::*;

    const GLOW: &str = "Data/Textures/Glows/strip_diff.png";

    fn decal(index: u32, texture: &str) -> Value {
        json!({
            "index": index, "submaterial_name": format!("glow_{index}"), "blender_material_name": format!("room:glow_{index}"), "shader_family": "MeshDecal",
            "texture_slots": [{"slot": "TexSlot1", "export_path": texture}],
        })
    }

    fn of(sidecars: &[(&str, Vec<Value>)], objects: &[&str]) -> Vec<(String, IdPropValue)> {
        let files: Vec<_> = sidecars.iter().map(|(path, records)| file(path, json!({"submaterials": records}).to_string())).collect();
        root_properties(&PackageFiles::new(&files, None, None, None), objects.iter().copied())
    }

    /// The text that the add-on writes (`test_shared_glow_control_enabled_discovers_mesh_decal_glow_targets`
    /// has its side), in the order of the material files, not of the objects.
    #[test]
    fn the_root_has_the_list_of_the_add_on() {
        let files = [("Data/b.json", vec![decal(7, GLOW), decal(2, GLOW)]), ("Data/A.json", vec![decal(0, GLOW)])];
        let target = |sidecar: &str, index: u32| {
            format!(r#"{{"blender_material_name":"room:glow_{index}","material_sidecar":"{sidecar}","source_material_index":{index},"submaterial_name":"glow_{index}"}}"#)
        };
        let targets = [target("Data/A.json", 0), target("Data/b.json", 2), target("Data/b.json", 7)].join(",");
        let text = format!(r#"{{"default_strength":0.0,"label":"Shared Glow","max_strength":10.0,"min_strength":0.0,"targets":[{targets}],"units":"emission_strength_delta"}}"#);
        assert_eq!(
            of(&files, &["Data/b.json", "Data/A.json", "Data/b.json", "Data/gone.json"]),
            [
                ("starbreaker_shared_glow_control".to_string(), IdPropValue::String(text)),
                ("starbreaker_shared_glow_strength".to_string(), IdPropValue::Double(0.0)),
            ]
        );
    }

    #[test]
    fn a_surface_with_no_shared_glow_is_not_in_the_list() {
        let with = |field: &str, value: Value| {
            let mut record = decal(0, GLOW);
            record[field] = value;
            record
        };
        let records = vec![
            decal(0, "Data/Textures/strip_diff.png"),
            with("shader_family", json!("Illum")),
            with("decoded_feature_flags", json!({"has_parallax_occlusion_mapping": true})),
            with("decoded_feature_flags", json!({"has_stencil_map": true})),
            with("texture_slots", json!([{"slot": "TexSlot2", "export_path": GLOW}])),
        ];
        assert_eq!(of(&[("Data/a.json", records)], &["Data/a.json"]), []);
    }
}
