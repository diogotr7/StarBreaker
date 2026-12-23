//! Ordered rig sources and shared tolerant clip collection for export and catalogue.
//!
//! `ClipCollection::append` merges same-named clips of different rigs into one clip. Each rig
//! plays its own animation of that name, so the merged clip lists every contributing
//! animation in `sources` (rig, frame rate, length, start pose) and each channel names the
//! one it came from by index (`source`). `realign_channel_sources` keeps those records true
//! after a channel is moved to the rig that owns its node. `read_source_clips` resolves each rig's CAFs against
//! the tracks databases of every rig in the export (`SceneTracks`).
use serde_json::Value;
use starbreaker_p4k::MappedP4k;
use std::collections::HashMap;

#[derive(Debug, Clone)]
pub(crate) struct RigSource {
    pub owner_entity: String,
    pub skeleton_path: String,
    pub is_root: bool,
    pub namespace: Option<String>,
    pub controller: Option<super::AnimationControllerSource>,
}

/// Preserve exporter order and rootless-interior namespace rules.
pub(crate) fn rig_sources(
    root: Option<(String, String)>,
    children: impl IntoIterator<Item = (String, String)>,
) -> Vec<RigSource> {
    let namespace_children = root.is_none();
    let mut sources = Vec::new();
    if let Some((owner_entity, skeleton_path)) = root {
        sources.push(RigSource {
            owner_entity,
            skeleton_path,
            is_root: true,
            namespace: None,
            controller: None,
        });
    }
    sources.extend(
        children
            .into_iter()
            .map(|(owner_entity, skeleton_path)| RigSource {
                controller: None,
                namespace: namespace_children.then(|| owner_entity.clone()),
                owner_entity,
                skeleton_path,
                is_root: false,
            }),
    );
    sources
}

/// Malformed/missing rig animation data must not hide other rigs' clips.
pub(crate) fn read_source_clips(
    p4k: &MappedP4k,
    source: &RigSource,
    endpoints: bool,
    scene: &super::extraction::SceneTracks,
) -> Option<Vec<Value>> {
    match super::extraction::extract_skeleton_json(
        p4k,
        &source.skeleton_path,
        source.is_root,
        endpoints,
        Some(scene),
    ) {
        Ok(Some(Value::Array(mut clips))) => {
            if let Some(controller) = &source.controller {
                if let Err(error) =
                    super::annotate_animation_fragments_json(p4k, &mut clips, controller)
                {
                    log::warn!("[anim] child controller {}: {error}", source.owner_entity);
                }
            }
            Some(clips)
        }
        Ok(_) => None,
        Err(error) => {
            log::warn!(
                "[anim] failed to extract animations for skeleton '{}': {error}",
                source.skeleton_path
            );
            None
        }
    }
}

/// The animation one rig contributes to a clip: its rig, own frame rate, own length and own
/// start pose. Two rigs sharing a skeleton and animation give equal records, and so one source.
fn source_record(source: &RigSource, clip: &Value) -> Value {
    let mut record = serde_json::json!({ "skeleton_path": source.skeleton_path });
    for key in ["fps", "frame_count", "start_rotation", "start_position"] {
        if let Some(value) = clip.get(key) {
            record[key] = value.clone();
        }
    }
    record
}

/// Name `index` (into the clip's `sources`) on every channel, and every variant of a channel.
fn stamp_channel_source(clip: &mut Value, index: usize) {
    let Some(bones) = clip.get_mut("bones") else {
        return;
    };
    for channel in channels_mut(bones) {
        if let Some(channel) = channel.as_object_mut() {
            channel.insert("source".into(), serde_json::json!(index));
        }
    }
}

/// Every channel (each variant included) of a clip's `bones`.
fn channels_mut(bones: &mut Value) -> impl Iterator<Item = &mut Value> {
    bones.as_object_mut().into_iter().flat_map(|bones| bones.values_mut()).flat_map(|entry| match entry {
        Value::Array(variants) => variants.iter_mut().collect::<Vec<_>>(),
        channel => vec![channel],
    })
}

/// Make every channel's `sources` record name the rig the channel names.
///
/// The hull reads component tracks of a shared database, and a later pass moves such a channel
/// to the rig that owns its node (`source_skeleton_path`). It still plays the same animation,
/// so its record is the old one with the owning rig. A record no channel names is dropped.
pub(crate) fn realign_channel_sources(clip: &mut Value) {
    let Some(old) = clip["sources"].as_array().filter(|sources| !sources.is_empty()).cloned() else {
        return;
    };
    let key = |path: &Value| path.as_str().map(crate::pipeline::animation_sources::geometry_key);
    let same_rig = |a: &Value, b: &Value| key(a) == key(b);
    let mut records = old.clone();
    let mut used = std::collections::BTreeSet::new();
    for channel in channels_mut(&mut clip["bones"]) {
        let Some(index) = channel["source"].as_u64().map(|index| index as usize) else {
            continue;
        };
        let rig = channel["source_skeleton_path"].clone();
        let Some(record) = old.get(index) else {
            continue;
        };
        let mut target = index;
        if rig.is_string() && !same_rig(&record["skeleton_path"], &rig) {
            let mut moved = record.clone();
            moved["skeleton_path"] = rig;
            let known = records.iter().position(|known| {
                let mut known_as_moved = known.clone();
                known_as_moved["skeleton_path"] = moved["skeleton_path"].clone();
                same_rig(&known["skeleton_path"], &moved["skeleton_path"]) && known_as_moved == moved
            });
            target = known.unwrap_or_else(|| {
                records.push(moved);
                records.len() - 1
            });
            channel["source"] = serde_json::json!(target);
        }
        used.insert(target);
    }
    let used: Vec<usize> = used.into_iter().collect();
    for channel in channels_mut(&mut clip["bones"]) {
        let index = channel["source"].as_u64().map(|index| index as usize);
        if let Some(position) = index.and_then(|index| used.binary_search(&index).ok()) {
            channel["source"] = serde_json::json!(position);
        }
    }
    clip["sources"] = used.into_iter().map(|index| records[index].clone()).collect();
}

/// `frames` of an animation running at `own_fps`, in frames of a clip running at `clip_fps`
/// (rounded up, so the clip never ends before the animation). `None` when a rate is unusable.
fn frames_at_clip_rate(frames: u64, own_fps: Option<u64>, clip_fps: Option<u64>) -> Option<u64> {
    match (own_fps, clip_fps) {
        (own, clip) if own == clip => Some(frames),
        (Some(own), Some(clip)) if own > 0 => Some((frames * clip).div_ceil(own)),
        _ => None,
    }
}

pub(crate) struct CollectedClip {
    pub value: Value,
    pub owner_entity: String,
    pub contributors: Vec<String>,
}
#[derive(Default)]
pub(crate) struct ClipCollection {
    pub clips: Vec<CollectedClip>,
    indices: HashMap<String, usize>,
}
impl ClipCollection {
    pub fn append(&mut self, source: &RigSource, mut clip: Value) {
        let original = clip["name"].as_str().unwrap_or("").to_owned();
        let name = match &source.namespace {
            Some(owner) if !original.is_empty() => {
                let key = crate::decomposed::interior_clip_key(owner, &original);
                // Resolve each controller-local animation ID in the same namespace as its clip.
                if let Some(fragments) = clip.get_mut("fragments").and_then(Value::as_array_mut) {
                    for fragment in fragments {
                        if let Some(animations) = fragment["animations"].as_array_mut() {
                            for animation in animations {
                                if let Some(name) = animation["name"].as_str() {
                                    animation["name"] = serde_json::json!(
                                        crate::decomposed::interior_clip_key(owner, name)
                                    );
                                }
                            }
                        }
                    }
                }
                clip["owner_entity"] = serde_json::json!(source.owner_entity);
                clip["name"] = serde_json::json!(key);
                clip["display_name"] = serde_json::json!(
                    crate::decomposed::humanize_animation_label(&source.owner_entity, &original)
                );
                key
            }
            _ => original,
        };
        let contributes = clip["bones"]
            .as_object()
            .is_some_and(|bones| !bones.is_empty());
        let mut contributors = Vec::new();
        if contributes {
            contributors.push(source.owner_entity.clone());
        }
        let record = source_record(source, &clip);
        // Empty names are left alone and never merged, exactly as in scene export.
        if let Some(&index) = self.indices.get(&name).filter(|_| !name.is_empty()) {
            let Some(existing) = self.clips.get_mut(index) else {
                return;
            };
            if !clip["bones"].is_object() {
                return;
            }
            // Each rig plays its own animation of this name; the merged clip must run until
            // the longest of them has finished, measured in the clip's own frame rate.
            if let Some(frames) = clip["frame_count"].as_u64() {
                let (own_fps, clip_fps) = (clip["fps"].as_u64(), existing.value["fps"].as_u64());
                match frames_at_clip_rate(frames, own_fps, clip_fps) {
                    Some(frames) if Some(frames) > existing.value["frame_count"].as_u64() => {
                        existing.value["frame_count"] = serde_json::json!(frames);
                    }
                    Some(_) => {}
                    None => log::warn!(
                        "[anim] clip '{name}' of {}: frame rate {own_fps:?} cannot be related to \
                         the merged clip's {clip_fps:?}; its length does not extend the clip",
                        source.skeleton_path
                    ),
                }
            }
            if contributes {
                let Some(sources) = existing.value["sources"].as_array_mut() else {
                    return;
                };
                let known = sources.iter().position(|known| *known == record);
                let source_index = known.unwrap_or_else(|| {
                    sources.push(record);
                    sources.len() - 1
                });
                stamp_channel_source(&mut clip, source_index);
            }
            let Some(incoming_bones) = clip["bones"].as_object() else {
                return;
            };
            let Some(existing_bones) = existing.value["bones"].as_object_mut() else {
                return;
            };
            for (key, value) in incoming_bones {
                if let Some(old) = existing_bones.get_mut(key) {
                    crate::decomposed::merge_animation_channel_values(
                        old,
                        value.clone(),
                        &name,
                        key,
                    );
                } else {
                    existing_bones.insert(key.clone(), value.clone());
                }
            }
            for contributor in contributors {
                if !existing.contributors.contains(&contributor) {
                    existing.contributors.push(contributor);
                }
            }
        } else {
            if !name.is_empty() {
                self.indices.insert(name, self.clips.len());
            }
            clip["sources"] = Value::Array(contributes.then_some(record).into_iter().collect());
            stamp_channel_source(&mut clip, 0);
            self.clips.push(CollectedClip {
                value: clip,
                owner_entity: source.owner_entity.clone(),
                contributors,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn child_fragment_animation_ids_follow_namespaced_clip() {
        let source =
            rig_sources(None, [("synthetic_door".into(), "synthetic.chr".into())]).remove(0);
        let mut collection = ClipCollection::default();
        collection.append(
            &source,
            serde_json::json!({"name":"open", "bones":{},
            "fragments":[{"fragment":"Door", "animations":[{"name":"open"}]}]}),
        );
        let clip = &collection.clips[0].value;
        assert_eq!(clip["fragments"][0]["animations"][0]["name"], clip["name"]);
    }
    #[test]
    fn rootless_names_and_empty_names_preserve_export_rules() {
        let sources = rig_sources(
            None,
            [
                ("door_a".into(), "a.chr".into()),
                ("door_b".into(), "b.chr".into()),
            ],
        );
        let mut collection = ClipCollection::default();
        for source in &sources {
            collection.append(source, serde_json::json!({"name":"open", "bones":{}}));
            collection.append(source, serde_json::json!({"name":"", "bones":{}}));
        }
        assert!(
            collection
                .clips
                .iter()
                .all(|c| c.value.get("fragments").is_none())
        );
        assert_eq!(
            collection
                .clips
                .iter()
                .map(|c| c.value["name"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["door_a__open", "", "door_b__open", ""]
        );
    }
    #[test]
    fn merged_doors_keep_all_contributors_without_changing_ids() {
        let sources = rig_sources(
            Some(("ship".into(), "root.chr".into())),
            [
                ("door_a".into(), "a.chr".into()),
                ("door_b".into(), "b.chr".into()),
            ],
        );
        let mut collection = ClipCollection::default();
        for source in &sources[1..] {
            collection.append(source, serde_json::json!({"name":"door_open", "bones":{"0x1":{"source_node_name":source.owner_entity}}}));
        }
        assert_eq!(collection.clips.len(), 1);
        assert_eq!(collection.clips[0].value["name"], "door_open");
        assert_eq!(collection.clips[0].contributors, ["door_a", "door_b"]);
        assert_eq!(
            collection.clips[0].value["bones"]["0x1"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
    }
    #[test]
    fn merged_clip_runs_as_long_as_its_longest_contributor() {
        let sources = rig_sources(
            Some(("ship".into(), "root.chr".into())),
            [
                ("port_a".into(), "a.chr".into()),
                ("port_b".into(), "b.chr".into()),
                ("port_c".into(), "c.chr".into()),
            ],
        );
        let mut collection = ClipCollection::default();
        for (source, (bone, frames)) in sources[1..].iter().zip([("0x1", 40), ("0x2", 70), ("0x3", 55)]) {
            collection.append(source, serde_json::json!({"name":"open", "frame_count":frames, "bones":{bone:{}}}));
        }
        assert_eq!(collection.clips.len(), 1);
        assert_eq!(collection.clips[0].value["frame_count"], 70);
    }

    fn timed(frames: u64, fps: u64, start: [f64; 4], bone: &str) -> Value {
        serde_json::json!({"name":"open", "fps":fps, "frame_count":frames, "start_rotation":start,
            "bones":{bone:{"rotation":[[1.0, 0.0, 0.0, 0.0]]}}})
    }
    #[test]
    fn merged_clip_records_each_contributing_animation() {
        let sources = rig_sources(
            Some(("ship".into(), "root.chr".into())),
            [("port_a".into(), "a.chr".into()), ("port_b".into(), "b.chr".into())],
        );
        let mut collection = ClipCollection::default();
        collection.append(&sources[1], timed(40, 30, [1.0, 0.0, 0.0, 0.0], "0x1"));
        collection.append(&sources[2], timed(70, 30, [0.5, 0.5, 0.5, 0.5], "0x2"));
        let clip = &collection.clips[0].value;
        assert_eq!(
            clip["sources"],
            serde_json::json!([
                {"skeleton_path":"a.chr", "fps":30, "frame_count":40, "start_rotation":[1.0, 0.0, 0.0, 0.0]},
                {"skeleton_path":"b.chr", "fps":30, "frame_count":70, "start_rotation":[0.5, 0.5, 0.5, 0.5]},
            ])
        );
        assert_eq!(clip["bones"]["0x1"]["source"], 0);
        assert_eq!(clip["bones"]["0x2"]["source"], 1);
        // Clip-level values stay what they were: the first contributor's, and the longest length.
        assert_eq!(clip["frame_count"], 70);
        assert_eq!(clip["start_rotation"], serde_json::json!([1.0, 0.0, 0.0, 0.0]));
    }
    #[test]
    fn one_animation_on_two_entities_is_one_source() {
        let sources = rig_sources(
            Some(("ship".into(), "root.chr".into())),
            [("door_left".into(), "door.chr".into()), ("door_right".into(), "door.chr".into())],
        );
        let mut collection = ClipCollection::default();
        for source in &sources[1..] {
            collection.append(source, timed(40, 30, [1.0, 0.0, 0.0, 0.0], "0x1"));
        }
        let clip = &collection.clips[0].value;
        assert_eq!(clip["sources"].as_array().unwrap().len(), 1);
        assert!(clip["bones"]["0x1"].is_object(), "identical channels stay one channel");
        assert_eq!(collection.clips[0].contributors, ["door_left", "door_right"]);
    }
    #[test]
    fn merged_length_is_the_longest_duration_at_the_clip_rate() {
        let sources = rig_sources(
            Some(("ship".into(), "root.chr".into())),
            [("port_a".into(), "a.chr".into()), ("port_b".into(), "b.chr".into())],
        );
        let mut collection = ClipCollection::default();
        // 2 s at 30 fps, then 2.5 s at 60 fps: 75 frames of the clip's 30 fps, not 150.
        collection.append(&sources[1], timed(60, 30, [1.0, 0.0, 0.0, 0.0], "0x1"));
        collection.append(&sources[2], timed(150, 60, [1.0, 0.0, 0.0, 0.0], "0x2"));
        let clip = &collection.clips[0].value;
        assert_eq!((&clip["fps"], &clip["frame_count"]), (&serde_json::json!(30), &serde_json::json!(75)));
        assert_eq!(clip["sources"][1]["fps"], 60);
        assert_eq!(clip["sources"][1]["frame_count"], 150);
    }
    #[test]
    fn every_channel_variant_of_a_single_rig_names_its_source() {
        let source = rig_sources(Some(("ship".into(), "root.chr".into())), []).remove(0);
        let mut collection = ClipCollection::default();
        collection.append(
            &source,
            serde_json::json!({"name":"open", "fps":30, "frame_count":10,
                "bones":{"0x1":[{"position":[[0.0, 0.0, 0.0]]}, {"position":[[1.0, 0.0, 0.0]]}]}}),
        );
        let clip = &collection.clips[0].value;
        assert_eq!(clip["sources"], serde_json::json!([{"skeleton_path":"root.chr", "fps":30, "frame_count":10}]));
        assert_eq!(clip["bones"]["0x1"][0]["source"], 0);
        assert_eq!(clip["bones"]["0x1"][1]["source"], 0);
    }
    #[test]
    fn a_rig_with_channel_variants_joins_a_merged_clip_flat() {
        let sources = rig_sources(
            Some(("ship".into(), "root.chr".into())),
            [("port_a".into(), "a.chr".into()), ("port_b".into(), "b.chr".into())],
        );
        let mut collection = ClipCollection::default();
        collection.append(&sources[1], timed(40, 30, [1.0, 0.0, 0.0, 0.0], "0x1"));
        collection.append(
            &sources[2],
            serde_json::json!({"name":"open", "fps":30, "frame_count":70,
                "bones":{"0x1":[{"position":[[0.0, 0.0, 0.0]]}, {"position":[[1.0, 0.0, 0.0]]}]}}),
        );
        let variants = collection.clips[0].value["bones"]["0x1"].as_array().unwrap();
        let named: Vec<_> = variants.iter().map(|variant| variant["source"].as_u64()).collect();
        assert_eq!(named, [Some(0), Some(1), Some(1)], "every variant is a channel that names its source");
    }
}
