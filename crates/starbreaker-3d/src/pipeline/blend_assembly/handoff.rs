//! What the package root of `scene.blend` tells the add-on about the work that is done:
//! [`root_properties`]. `runtime/material_handoff.py` in the add-on has the rules.

use serde_json::{json, Map, Value};
use starbreaker_blend::IdPropValue;
use starbreaker_nodes::to_python_json;

use super::holo_volumes::HoloVolumes;
use super::scene_materials::SceneMaterials;

const READY_SCHEMA: u32 = 1;
/// The versions of the passes that the exporter does (`PACKAGE_PASSES` in the add-on).
const HOLO_VOLUMES: (&str, u32) = ("holo_volumes", 1);

/// The marks and the reports of the finished work. `holo` is `None` when the add-on makes the
/// holograms. A file with nothing finished gets no mark: the add-on opens it as an old file.
pub(super) fn root_properties(materials: &SceneMaterials, holo: Option<&HoloVolumes>) -> Vec<(String, IdPropValue)> {
    let cards = holo.map_or(0, |holo| holo.objects.len());
    if materials.is_empty() && cards == 0 {
        return Vec::new();
    }
    let passes: Map<String, Value> = holo.map(|_| HOLO_VOLUMES).into_iter().map(|(name, version)| (name.to_string(), json!(version))).collect();
    let text = |value: Value| IdPropValue::String(to_python_json(&value));
    let mut properties = vec![("starbreaker_ready".to_string(), text(json!({"passes": passes, "schema": READY_SCHEMA})))];
    // The add-on adds the materials that it builds itself (`with_exporter_report`).
    let counts = materials.counts();
    let report = json!({"fallbacks": [], "missing_data": counts.missing_data, "missing_data_examples": {}, "translated": counts.translated + cards});
    properties.push(("starbreaker_translation_report".to_string(), text(report)));
    properties.extend(materials.scope_properties());
    properties
}
