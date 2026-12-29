//! What the package root of `scene.blend` tells the add-on about the work that is done:
//! [`root_properties`]. `runtime/material_handoff.py` in the add-on has the rules.

use serde_json::{json, Map, Value};
use starbreaker_blend::IdPropValue;
use starbreaker_nodes::to_python_json;

use super::fog_volumes::FogVolumes;
use super::game_match::GameMatch;
use super::holo_volumes::HoloVolumes;
use super::material_source::WRITER_VERSION;
use super::projected_decal_objects::{ProjectedDecals, REPORT_PROPERTY};
use super::scene_materials::SceneMaterials;
use super::scene_world::SceneWorld;
use super::skin_media::SkinMedia;

const READY_SCHEMA: u32 = 1;
/// The version of the per-object step (`MATERIALS_STEP` in the add-on).
const MATERIALS: u32 = 1;
// The versions of the passes that the exporter does (`PACKAGE_PASSES` in the add-on). An open pass
// that the add-on cannot run (`package_passes.py`) is a fault of the export.
/// The file has the engines off, and the root has the control (`engine_glow_root.rs`).
const ENGINE_GLOW: (&str, u32) = ("engine_glow", 1);
/// The file has the slider at 0, so no slot shows a glow copy. `shared_glow_root.rs` lists the targets.
const SHARED_GLOW: (&str, u32) = ("shared_glow", 1);
pub(super) const POM_FOREIGN_HOSTS: (&str, u32) = ("pom_foreign_hosts", 1);
const PROJECTED_DECALS: (&str, u32) = ("projected_decals", 1);
pub(super) const RAISED_SHEETS: (&str, u32) = ("raised_sheets", 1);
const HOLO_VOLUMES: (&str, u32) = ("holo_volumes", 1);
pub(super) const FOG_VOLUMES: (&str, u32) = ("fog_volumes", 2);
/// In the Realistic mode there is no probe box. `game_match.rs` has the materials of the other mode.
pub(super) const ENVIRONMENT_PROBES: (&str, u32) = ("environment_probes", 1);
const AREA_LIGHTS: (&str, u32) = ("area_lights", 1);
const SKIN_MEDIA: (&str, u32) = ("skin_media", 1);
const GAME_MATCH: (&str, u32) = ("game_match", 1);
const WORLD: (&str, u32) = ("world", 1);
/// Each scene file has it (`TRANSPARENT_DEPTH` in `blend_assembly.rs`).
const TRANSPARENT_DEPTH: (&str, u32) = ("transparent_depth", 1);

/// The marks and the reports of the finished work. A pass that lost something has no mark: `holo`, `decals` and the
/// others say so (`is_complete`), and the add-on tells the user. `game_match` has the passes that lost something and
/// have a mark: it is for the Realistic mode. `skin_media`
/// has no mark when the add-on makes one of its media, and `world` none when the skybox cannot be made.
/// `glows_sampled`: each glow has its emission sampling, the last part of the Game match pass for the Realistic mode.
/// `foreign_hosts_bound`: the relief decals over other objects have their hosts. `decals`: `None` when the file has no
/// projected decals. `sheets_raised`: the raised sheets cast no shadow. `area_lights`: the report of the lamps,
/// `None` when the add-on finds their blockers. `engine_glow`: the root has the control, or there is none.
/// `objects_finished`: the per-object step is finished on each object ([`super::face_modifiers::have_finished_slots`],
/// the modifiers and the UI marks). `material_version` is there also when a step is open: it says that the export is
/// not an old one. The caller does not call it for a package whose files cannot be read: the add-on opens a file with
/// no mark as an old one.
pub(super) fn root_properties(
    materials: &SceneMaterials, fog: &FogVolumes, holo: &HoloVolumes, game_match: &GameMatch, skin_media: &SkinMedia, world: &SceneWorld,
    glows_sampled: bool, foreign_hosts_bound: bool, decals: Option<&ProjectedDecals>, sheets_raised: bool, area_lights: Option<String>,
    engine_glow: bool, objects_finished: bool,
) -> Vec<(String, IdPropValue)> {
    let cards = holo.objects.len();
    let has_materials = !materials.is_empty() || cards > 0;
    let passes = [
        engine_glow.then_some(ENGINE_GLOW),
        Some(SHARED_GLOW),
        foreign_hosts_bound.then_some(POM_FOREIGN_HOSTS),
        decals.filter(|decals| decals.is_complete).map(|_| PROJECTED_DECALS),
        sheets_raised.then_some(RAISED_SHEETS),
        Some(ENVIRONMENT_PROBES),
        Some(FOG_VOLUMES),
        holo.is_complete.then_some(HOLO_VOLUMES),
        area_lights.as_ref().map(|_| AREA_LIGHTS),
        skin_media.is_finished().then_some(SKIN_MEDIA),
        glows_sampled.then_some(GAME_MATCH),
        world.is_finished().then_some(WORLD),
        Some(TRANSPARENT_DEPTH),
    ];
    let passes: Map<String, Value> = passes.into_iter().flatten().map(|(name, version)| (name.to_string(), json!(version))).collect();
    let text = |value: Value| IdPropValue::String(to_python_json(&value));
    let mut ready = json!({"material_version": WRITER_VERSION, "passes": passes, "schema": READY_SCHEMA});
    if objects_finished {
        ready["materials"] = json!(MATERIALS);
    }
    if !game_match.unfinished.is_empty() {
        ready["unfinished"] = json!(game_match.unfinished);
    }
    let mut properties = vec![("starbreaker_ready".to_string(), text(ready))];
    if has_materials {
        // The add-on changes the counts at a paint change (`with_paint_counts`).
        let counts = materials.counts();
        let report = json!({"fallbacks": counts.fallbacks, "missing_data": counts.missing_data, "missing_data_examples": counts.examples, "translated": counts.translated + cards});
        properties.push(("starbreaker_translation_report".to_string(), text(report)));
    }
    if let Some(report) = &fog.report {
        properties.push(("starbreaker_fog_volume_report".to_string(), IdPropValue::String(report.clone())));
    }
    if let Some(report) = decals.and_then(|decals| decals.reports.first()) {
        properties.push((REPORT_PROPERTY.to_string(), IdPropValue::String(report.clone())));
    }
    properties.extend(area_lights.map(|report| ("starbreaker_area_light_report".to_string(), IdPropValue::String(report))));
    properties.extend(materials.scope_properties());
    properties
}
