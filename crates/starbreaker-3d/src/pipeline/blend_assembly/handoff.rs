//! What the package root of `scene.blend` tells the add-on about the work that is done:
//! [`root_properties`]. `runtime/material_handoff.py` in the add-on has the rules.

use serde_json::{json, Map, Value};
use starbreaker_blend::IdPropValue;
use starbreaker_nodes::to_python_json;

use super::fog_volumes::FogVolumes;
use super::holo_volumes::HoloVolumes;
use super::scene_materials::SceneMaterials;
use super::skin_media::SkinMedia;

const READY_SCHEMA: u32 = 1;
/// The versions of the passes that the exporter does (`PACKAGE_PASSES` in the add-on).
const HOLO_VOLUMES: (&str, u32) = ("holo_volumes", 1);
const FOG_VOLUMES: (&str, u32) = ("fog_volumes", 1);
const SKIN_MEDIA: (&str, u32) = ("skin_media", 1);

/// The marks and the reports of the finished work. `holo` is `None` when the add-on makes the
/// holograms, and `skin_media` has no mark when the add-on makes one of its media. A file with
/// nothing finished gets no mark: the add-on opens it as an old file.
pub(super) fn root_properties(
    materials: &SceneMaterials, fog: &FogVolumes, holo: Option<&HoloVolumes>, skin_media: &SkinMedia,
) -> Vec<(String, IdPropValue)> {
    let cards = holo.map_or(0, |holo| holo.objects.len());
    let has_materials = !materials.is_empty() || cards > 0;
    if !has_materials && fog.objects.is_empty() {
        return Vec::new();
    }
    let passes = [Some(FOG_VOLUMES), holo.map(|_| HOLO_VOLUMES), skin_media.is_finished().then_some(SKIN_MEDIA)];
    let passes: Map<String, Value> = passes.into_iter().flatten().map(|(name, version)| (name.to_string(), json!(version))).collect();
    let text = |value: Value| IdPropValue::String(to_python_json(&value));
    let mut properties = vec![("starbreaker_ready".to_string(), text(json!({"passes": passes, "schema": READY_SCHEMA})))];
    if has_materials {
        // The add-on adds the materials that it builds itself (`with_exporter_report`).
        let counts = materials.counts();
        let report = json!({"fallbacks": [], "missing_data": counts.missing_data, "missing_data_examples": counts.examples, "translated": counts.translated + cards});
        properties.push(("starbreaker_translation_report".to_string(), text(report)));
    }
    if let Some(report) = &fog.report {
        properties.push(("starbreaker_fog_volume_report".to_string(), IdPropValue::String(report.clone())));
    }
    properties.extend(materials.scope_properties());
    properties
}
