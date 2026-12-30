//! The engine glow of a package on the root of `scene.blend`: [`root_properties`].
//!
//! The add-on's `sync_engine_glow` (`runtime/package_ops.py`) gives a ship with engines that are
//! off (the exported state) these three properties and changes no material: the control of
//! scene.json, the value of the slider for the next "on", and that the engines are off.

use serde_json::Value;
use starbreaker_blend::IdPropValue;
use starbreaker_nodes::to_compact_python_json;

use super::package_files::PackageFiles;

/// Empty for a package with no engine glow. `None` for a control that this cannot write (`default_strength` is null
/// when no glow link has a bound): the add-on then does its pass.
pub(super) fn root_properties(package_name: &str, files: &PackageFiles) -> Option<Vec<(String, IdPropValue)>> {
    let scene = files.json(&format!("Packages/{package_name}/scene.json"));
    let control = scene.as_ref().and_then(|scene| scene.pointer("/controls/engine_glow"));
    control.map_or(Some(Vec::new()), of_control)
}

fn of_control(control: &Value) -> Option<Vec<(String, IdPropValue)>> {
    let has_sidecar = |target: &Value| target.get("material_sidecar").and_then(Value::as_str).is_some_and(|path| !path.is_empty());
    if !control.get("targets")?.as_array()?.iter().any(has_sidecar) {
        return None;
    }
    let strength = control.get("default_strength")?.as_f64()?;
    Some(vec![
        ("starbreaker_engine_glow_control".to_string(), IdPropValue::String(to_compact_python_json(control))),
        ("starbreaker_engine_glow_strength".to_string(), IdPropValue::Double(strength)),
        ("starbreaker_engine_glow_on".to_string(), IdPropValue::Bool(false)),
    ])
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::pipeline::{ExportedFile, ExportedFileKind};

    fn of_scene(scene: Value) -> Option<Vec<(String, IdPropValue)>> {
        let file = ExportedFile {
            relative_path: "Packages/Ship/scene.json".into(),
            bytes: scene.to_string().into_bytes(),
            kind: ExportedFileKind::PackageManifest,
        };
        root_properties("Ship", &PackageFiles::new([&file], None, None, None))
    }

    #[test]
    fn a_ship_with_engine_glow_has_its_control_and_is_off() {
        let control = json!({"targets": [{"material_sidecar": "Data/a.materials.json", "static_glow": 0.0}], "default_strength": 1.5});
        let made = of_scene(json!({"controls": {"engine_glow": control}}));
        let text = r#"{"default_strength":1.5,"targets":[{"material_sidecar":"Data/a.materials.json","static_glow":0.0}]}"#;
        assert_eq!(
            made.unwrap(),
            [
                ("starbreaker_engine_glow_control".to_string(), IdPropValue::String(text.into())),
                ("starbreaker_engine_glow_strength".to_string(), IdPropValue::Double(1.5)),
                ("starbreaker_engine_glow_on".to_string(), IdPropValue::Bool(false)),
            ]
        );
    }

    #[test]
    fn a_ship_with_no_engine_glow_has_nothing() {
        assert_eq!(of_scene(json!({})), Some(Vec::new()));
    }

    #[test]
    fn a_control_that_is_not_complete_is_for_the_add_on() {
        for control in [
            json!({"targets": [], "default_strength": 1.5}),
            json!({"targets": [{"material_sidecar": null}], "default_strength": 1.5}),
            json!({"targets": [{"material_sidecar": "Data/a.materials.json"}], "default_strength": null}),
        ] {
            assert_eq!(of_scene(json!({"controls": {"engine_glow": control}})), None, "{control}");
        }
    }
}
