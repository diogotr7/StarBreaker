//! The clip assets of the character builder (WOR-2076): one body clip of the
//! clip catalogue ([`super::clip_catalogue`]) as bone-local keyframes on the
//! player skeleton, a shared file of the export root that the add-on plays
//! on a character's armature (contract `docs/decomposed-export-contract.md`,
//! "Character clips").
//!
//! - [`clip_asset_path`]: `Data/<id without extension>.clip.json`, with the
//!   `.aim` extension retained to distinguish a CAF with the same stem.
//! - [`clip_asset_json`]: the file's JSON for a catalogue entry and its
//!   [`Clip`] ([`crate::animation::shared_clip`] over the skeleton's bone
//!   names: values parent-relative, as `Clip::bones` holds them).
//! - [`ensure_clip_assets`]: the assets of some clip ids, written when
//!   missing (decoding each source file once), kept when present.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Value, json};
use starbreaker_p4k::MappedP4k;

use super::build::{BuildError, ExportRootLock, WriteReport, write_atomic};
use super::clip_catalogue::{ClipCatalogue, ClipEntry, is_aim_path, read};
use crate::animation::caf::parse_aim;
use crate::animation::{AnimationClip, parse_caf, parse_dba, shared_clip};
use crate::clip::{Clip, Keys};

/// Version of the clip asset form.
pub const CLIP_ASSET_VERSION: u32 = 1;

/// The export-root path of the asset of the clip `id` (case kept).
pub fn clip_asset_path(id: &str) -> String {
    let id = id.replace('\\', "/");
    if is_aim_path(&id) {
        return format!("Data/{id}.clip.json");
    }
    let file = id.rfind('/').map_or(0, |i| i + 1);
    let stem = match id[file..].rfind('.') {
        Some(dot) if dot > 0 => &id[..file + dot],
        _ => &id[..],
    };
    format!("Data/{stem}.clip.json")
}

fn keys<const N: usize>(keys: &Keys<[f32; N]>) -> Value {
    let values: Vec<&[f32]> = keys.values.iter().map(|v| v.as_slice()).collect();
    json!({"times": keys.times, "values": values})
}

/// The asset JSON of `entry` with its decoded `clip`.
pub fn clip_asset_json(entry: &ClipEntry, clip: &Clip) -> Value {
    let last = entry.frames.checked_sub(1).filter(|_| entry.fps > 0);
    let duration = last.map(|last| f64::from(last) / f64::from(entry.fps));
    let bones: Vec<Value> = clip
        .bones
        .iter()
        .map(|track| {
            let mut bone = json!({"bone": track.bone});
            if let Some(r) = &track.rotation {
                bone["rotation"] = keys(r);
            }
            if let Some(t) = &track.translation {
                bone["translation"] = keys(t);
            }
            bone
        })
        .collect();
    json!({
        "version": CLIP_ASSET_VERSION,
        "id": entry.id,
        "name": entry.name,
        "fps": entry.fps,
        "frames": entry.frames,
        "duration": duration,
        "additive": entry.additive,
        "bones": bones,
    })
}

/// The decoded clips of one source file, by normalised id.
fn decode_source(p4k: &MappedP4k, entry: &ClipEntry) -> Result<BTreeMap<String, AnimationClip>, BuildError> {
    let failed = |m: String| BuildError::new("export_failed", format!("{}: {m}", entry.source));
    let bytes = read(p4k, &entry.source).map_err(|m| BuildError::new("game_data", m))?;
    if entry.source.to_ascii_lowercase().ends_with(".dba") {
        let db = parse_dba(&bytes).map_err(|e| failed(e.to_string()))?;
        Ok(db.clips.into_iter().map(|c| (c.name.replace('\\', "/").to_lowercase(), c)).collect())
    } else {
        let decoded = if is_aim_path(&entry.source) {
            parse_aim(&bytes)
        } else {
            parse_caf(&bytes)
        };
        let clip = decoded
            .map_err(|e| failed(e.to_string()))?
            .clips
            .into_iter()
            .next();
        let mut clip = clip.ok_or_else(|| failed("no clip block".into()))?;
        clip.name = entry.id.clone();
        Ok(BTreeMap::from([(entry.id.clone(), clip)]))
    }
}

/// The assets of the clips `ids` of `catalogue` in the export root `root`:
/// each written when missing, kept when present, under the export root lock.
/// Returns the asset path of each clip (by catalogue id) and the files. An
/// id the catalogue lacks is an error (`invalid_input`) and nothing is written.
pub fn ensure_clip_assets(
    p4k: &MappedP4k,
    catalogue: &ClipCatalogue,
    root: &Path,
    ids: &[String],
) -> Result<(BTreeMap<String, String>, WriteReport), BuildError> {
    let entries: Vec<&ClipEntry> = ids
        .iter()
        .map(|id| catalogue.clip(id).ok_or_else(|| BuildError::new("invalid_input", format!("no clip {id:?} in the {} clip catalogue", catalogue.gender))))
        .collect::<Result<_, _>>()?;
    let io = |e: std::io::Error| BuildError::new("io", format!("{}: {e}", root.display()));
    let _lock = ExportRootLock::acquire(root).map_err(io)?;
    let mut paths = BTreeMap::new();
    let mut report = WriteReport::default();
    let mut bone_names: Option<Vec<String>> = None;
    let mut decoded: BTreeMap<String, BTreeMap<String, AnimationClip>> = BTreeMap::new();
    for entry in entries {
        let relative = clip_asset_path(&entry.id);
        paths.insert(entry.id.clone(), relative.clone());
        let path = root.join(&relative);
        if path.try_exists().map_err(io)? {
            if !report.kept.contains(&relative) {
                report.kept.push(relative);
            }
            continue;
        }
        if bone_names.is_none() {
            bone_names = Some(skeleton_bone_names(p4k, &catalogue.skeleton)?);
        }
        if !decoded.contains_key(&entry.source) {
            decoded.insert(entry.source.clone(), decode_source(p4k, entry)?);
        }
        let clip = decoded[&entry.source].get(&entry.id).ok_or_else(|| {
            BuildError::new("export_failed", format!("{}: the block of {} does not decode", entry.source, entry.id))
        })?;
        let shared = shared_clip(clip, bone_names.as_ref().expect("loaded above"));
        let bytes = serde_json::to_vec(&clip_asset_json(entry, &shared)).expect("serialize clip asset");
        write_atomic(&path, &bytes).map_err(io)?;
        report.written.push(relative);
    }
    Ok((paths, report))
}

/// The bone names of the skeleton `.chr` at the engine path `skeleton`.
fn skeleton_bone_names(p4k: &MappedP4k, skeleton: &str) -> Result<Vec<String>, BuildError> {
    let bytes = read(p4k, skeleton).map_err(|m| BuildError::new("game_data", m))?;
    let bones = crate::skeleton::parse_skeleton(&bytes)
        .filter(|b| !b.is_empty())
        .ok_or_else(|| BuildError::new("game_data", format!("{skeleton}: no CompiledBones")))?;
    Ok(bones.into_iter().map(|b| b.name).collect())
}

#[cfg(test)]
#[path = "clip_archive_tests.rs"]
mod archive_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clip::BoneTrack;

    #[test]
    fn the_asset_path_keeps_the_id_and_drops_its_extension() {
        assert_eq!(clip_asset_path("animations/synthetic/rig/wave.caf"), "Data/animations/synthetic/rig/wave.clip.json");
        assert_eq!(clip_asset_path("animations/v1.2/Wave"), "Data/animations/v1.2/Wave.clip.json");
    }

    #[test]
    fn the_asset_json_has_the_contract_fields() {
        let entry = ClipEntry {
            id: "animations/synthetic/rig/wave.caf".into(),
            name: "wave".into(),
            group: "rig".into(),
            source: "Animations/Synthetic/rig.dba".into(),
            fps: 30,
            frames: 61,
            additive: false,
        };
        let clip = Clip {
            name: entry.id.clone(),
            bones: vec![BoneTrack {
                bone: "Hips".into(),
                rotation: Some(Keys { times: vec![0.0, 2.0], values: vec![[1.0, 0.0, 0.0, 0.0]; 2] }),
                translation: None,
            }],
            ..Default::default()
        };
        let value = clip_asset_json(&entry, &clip);
        assert_eq!(value["version"], CLIP_ASSET_VERSION);
        assert_eq!(value["duration"], 2.0);
        assert_eq!(value["additive"], false);
        assert_eq!(value["bones"][0]["bone"], "Hips");
        assert_eq!(value["bones"][0]["rotation"]["values"][1], json!([1.0, 0.0, 0.0, 0.0]));
        assert!(value["bones"][0].get("translation").is_none(), "an absent track is left out");
    }
}
