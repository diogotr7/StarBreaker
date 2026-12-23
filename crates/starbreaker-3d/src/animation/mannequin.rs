//! Mannequin ADB (Animation Database) fragment reading and JSON serialization.
//! Each fragment carries its ControllerDef `scopes` and their `ScopeDefs`
//! (`scope_defs`: context, layer, tags), read by `read_controller_def`.

use std::collections::{HashMap, HashSet};

use super::matching::{caf_path_key, clip_name_lookup_keys, parse_f32_attr, split_tag_list};
use super::{AnimationControllerSource};
use crate::error::Error;

pub fn annotate_animation_fragments_json(
    p4k: &starbreaker_p4k::MappedP4k,
    clips: &mut [serde_json::Value],
    source: &AnimationControllerSource,
) -> Result<(), Error> {
    let controller = read_controller_def(p4k, &source.animation_controller);
    let fragments_by_clip = read_mannequin_fragments_by_clip(p4k, &source.animation_database, &controller)?;

    attach_fragments(clips, &fragments_by_clip);
    Ok(())
}

/// Give each clip the fragments that play it, by its name or by its CAF file name.
///
/// The file name does not count when the clip's rigs already have a clip of exactly that name:
/// their `.chrparams` gives the event to another CAF, and this one is a leftover the game does
/// not play. An event of that name on other rigs only (a gear rig, say) takes nothing from it.
fn attach_fragments(
    clips: &mut [serde_json::Value],
    fragments_by_clip: &HashMap<String, Vec<serde_json::Value>>,
) {
    let rigs_by_name: HashMap<String, HashSet<String>> = clips
        .iter()
        .filter_map(|clip| Some((caf_path_key(clip.get("name")?.as_str()?), clip_rigs(clip))))
        .collect();
    for clip in clips.iter_mut() {
        if clip.get("owner_entity").is_some() { continue; } // already annotated in the child controller namespace
        let Some(name) = clip.get("name").and_then(|value| value.as_str()) else {
            continue;
        };
        let mut keys = clip_name_lookup_keys(name);
        let rigs = clip_rigs(clip);
        // The first key is the clip's own full name.
        if keys.get(1).and_then(|stem| rigs_by_name.get(stem)).is_some_and(|named| rigs.is_subset(named)) {
            keys.truncate(1);
        }
        let mut fragments: Vec<serde_json::Value> = Vec::new();
        for key in keys {
            if let Some(values) = fragments_by_clip.get(&key) {
                for fragment in values {
                    if !fragments.iter().any(|existing| existing == fragment) {
                        fragments.push(fragment.clone());
                    }
                }
            }
        }
        if !fragments.is_empty() {
            clip["fragments"] = serde_json::Value::Array(fragments);
        }
    }
}

/// The rigs a clip animates, from its `sources`. A single rig's clip list carries no `sources`:
/// all its clips then compare as the same rig.
fn clip_rigs(clip: &serde_json::Value) -> HashSet<String> {
    clip.get("sources")
        .and_then(|sources| sources.as_array())
        .into_iter()
        .flatten()
        .filter_map(|source| source.get("skeleton_path")?.as_str())
        .map(|path| caf_path_key(&crate::pipeline::datacore_path_to_p4k(path)))
        .collect()
}

/// Name and speed of each animation in the fragment `fragment` whose FragTags hold `frag_tag`, in
/// play order. The first such option is taken, as the database lists them.
pub(super) fn fragment_animations(
    p4k: &starbreaker_p4k::MappedP4k,
    source: &AnimationControllerSource,
    fragment: &str,
    frag_tag: &str,
) -> Result<Vec<(String, f64)>, Error> {
    let fragments = read_mannequin_fragments(p4k, &source.animation_database, &ControllerDef::default())?;
    Ok(option_animations(&fragments, fragment, frag_tag))
}

fn option_animations(fragments: &[serde_json::Value], fragment: &str, frag_tag: &str) -> Vec<(String, f64)> {
    fragments
        .iter()
        .find(|option| {
            option["fragment"].as_str().is_some_and(|name| name.eq_ignore_ascii_case(fragment))
                && option["frag_tags"].as_array().into_iter().flatten()
                    .any(|tag| tag.as_str().is_some_and(|tag| tag.eq_ignore_ascii_case(frag_tag)))
        })
        .and_then(|option| option["animations"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|animation| {
            // An animation without a `speed` plays at the engine's normal rate.
            Some((animation["name"].as_str()?.to_owned(), animation["speed"].as_f64().unwrap_or(1.0)))
        })
        .collect()
}

fn read_mannequin_fragments(
    p4k: &starbreaker_p4k::MappedP4k,
    animation_database: &str,
    controller: &ControllerDef,
) -> Result<Vec<serde_json::Value>, Error> {
    let path = mannequin_adb_p4k_path(animation_database);
    let data = p4k
        .entry_case_insensitive(&path)
        .and_then(|entry| p4k.read(entry).ok())
        .ok_or_else(|| Error::Other(format!("Cannot load Mannequin ADB: {path}")))?
        .to_vec();
    let xml = starbreaker_cryxml::from_bytes(&data)
        .map_err(|error| Error::Other(format!("Mannequin ADB CryXml parse: {error:?}")))?;
    let mut fragments = Vec::new();
    collect_mannequin_fragments(&xml, xml.root(), None, false, controller, &mut fragments);
    Ok(fragments)
}

fn read_mannequin_fragments_by_clip(
    p4k: &starbreaker_p4k::MappedP4k,
    animation_database: &str,
    controller: &ControllerDef,
) -> Result<HashMap<String, Vec<serde_json::Value>>, Error> {
    let fragments = read_mannequin_fragments(p4k, animation_database, controller)?;

    let mut by_clip: HashMap<String, Vec<serde_json::Value>> = HashMap::new();
    for fragment in fragments {
        let animation_names = fragment
            .get("animations")
            .and_then(|value| value.as_array())
            .into_iter()
            .flatten()
            .filter_map(|animation| animation.get("name").and_then(|value| value.as_str()))
            .flat_map(clip_name_lookup_keys)
            .collect::<Vec<_>>();
        for key in animation_names {
            by_clip.entry(key).or_default().push(fragment.clone());
        }
    }

    Ok(by_clip)
}

/// What a ControllerDef says about fragments and scopes: the `scopes` of each
/// `FragmentDefs` entry, and each scope's `ScopeDefs` entry (the `context`, the
/// `layer` the scope stacks on, and the `tags` Mannequin adds when it picks the
/// fragment option for that scope). Fragment, scope and attribute names match in
/// any case, as in the engine: both maps are keyed by lower-cased name.
#[derive(Debug, Default)]
struct ControllerDef {
    fragment_scopes: HashMap<String, Vec<String>>,
    scope_defs: HashMap<String, serde_json::Value>,
}

impl ControllerDef {
    /// One `scope_defs` record per name in the fragment's `scopes`, same order and
    /// spelling (a ScopeDefs entry can differ in case, WOR-3055). A scope the ControllerDef does not define carries only its name.
    fn scope_defs_for(&self, scopes: &[String]) -> Vec<serde_json::Value> {
        scopes
            .iter()
            .map(|name| {
                let mut record = self
                    .scope_defs
                    .get(&name.to_ascii_lowercase())
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({ "tags": [] }));
                record["name"] = serde_json::json!(name);
                record
            })
            .collect()
    }
}

fn read_controller_def(
    p4k: &starbreaker_p4k::MappedP4k,
    animation_controller: &str,
) -> ControllerDef {
    let path = mannequin_adb_p4k_path(animation_controller);
    let Some(data) = p4k
        .entry_case_insensitive(&path)
        .and_then(|entry| p4k.read(entry).ok())
        .map(|bytes| bytes.to_vec())
    else {
        return ControllerDef::default();
    };
    let Ok(xml) = starbreaker_cryxml::from_bytes(&data) else {
        return ControllerDef::default();
    };
    controller_def_from_xml(&xml)
}

fn controller_def_from_xml(xml: &starbreaker_cryxml::CryXml) -> ControllerDef {
    let mut def = ControllerDef::default();
    collect_controller_fragment_scopes(xml, xml.root(), &mut def.fragment_scopes);
    for section in xml.node_children(xml.root()) {
        if xml.node_tag(section) != "ScopeDefs" {
            continue;
        }
        for scope in xml.node_children(section) {
            let name = xml.node_tag(scope);
            // The engine reads XML attributes case-insensitively; game ScopeDefs
            // write `tags`, `context` and `layer` in lower case.
            let attrs = xml
                .node_attributes(scope)
                .map(|(key, value)| (key.to_ascii_lowercase(), value))
                .collect::<HashMap<_, _>>();
            let mut record = serde_json::json!({
                "tags": split_tag_list(attrs.get("tags").copied().unwrap_or_default()),
            });
            if let Some(context) = attrs.get("context") {
                record["context"] = serde_json::json!(context);
            }
            if let Some(layer) = attrs.get("layer").and_then(|raw| raw.parse::<i64>().ok()) {
                record["layer"] = serde_json::json!(layer);
            }
            def.scope_defs.insert(name.to_ascii_lowercase(), record);
        }
    }
    def
}

fn collect_controller_fragment_scopes(
    xml: &starbreaker_cryxml::CryXml,
    node: &starbreaker_cryxml::CryXmlNode,
    scopes: &mut HashMap<String, Vec<String>>,
) {
    let tag = xml.node_tag(node);
    if tag != "ControllerDef" && tag != "Tags" && tag != "Fragments" && tag != "FragmentDefs" {
        let attrs = xml.node_attributes(node).collect::<HashMap<_, _>>();
        if let Some(raw_scopes) = attrs.get("scopes") {
            scopes.insert(tag.to_ascii_lowercase(), split_tag_list(raw_scopes));
        }
    }
    for child in xml.node_children(node) {
        collect_controller_fragment_scopes(xml, child, scopes);
    }
}

fn collect_mannequin_fragments(
    xml: &starbreaker_cryxml::CryXml,
    node: &starbreaker_cryxml::CryXmlNode,
    current_fragment_group: Option<String>,
    in_fragment_list: bool,
    controller: &ControllerDef,
    out: &mut Vec<serde_json::Value>,
) {
    let tag = xml.node_tag(node);
    let now_in_fragment_list = in_fragment_list || tag == "FragmentList";
    let group = if now_in_fragment_list && tag != "FragmentList" && tag != "Fragment" {
        Some(tag.to_string())
    } else {
        current_fragment_group
    };

    if tag == "Fragment" {
        if let Some(fragment) = mannequin_fragment_json(xml, node, group.as_deref(), controller) {
            out.push(fragment);
        }
    }

    for child in xml.node_children(node) {
        collect_mannequin_fragments(xml, child, group.clone(), now_in_fragment_list, controller, out);
    }
}

fn mannequin_fragment_json(
    xml: &starbreaker_cryxml::CryXml,
    node: &starbreaker_cryxml::CryXmlNode,
    group: Option<&str>,
    controller: &ControllerDef,
) -> Option<serde_json::Value> {
    let group = group.unwrap_or("");
    let attrs = xml.node_attributes(node).collect::<HashMap<_, _>>();
    let animations = collect_fragment_animations(xml, node);
    if animations.is_empty() {
        return None;
    }
    let procedurals = collect_fragment_procedurals(xml, node);

    let mut fragment = serde_json::json!({
        "fragment": group,
        "guid": attrs.get("GUID").copied().unwrap_or_default(),
        "tags": split_tag_list(attrs.get("Tags").copied().unwrap_or_default()),
        "frag_tags": split_tag_list(attrs.get("FragTags").copied().unwrap_or_default()),
        "blend_out_duration": parse_f32_attr(attrs.get("BlendOutDuration").copied()),
        "animations": animations,
    });
    // Absent when the ADB sets no weight; a `null` broke consumers that read a number (WOR-1856).
    if let Some(weight) = parse_f32_attr(attrs.get("OptionWeight").copied()) {
        fragment["option_weight"] = serde_json::json!(weight);
    }
    if let Some(scope_list) = controller.fragment_scopes.get(&group.to_ascii_lowercase()) {
        fragment["scopes"] = serde_json::json!(scope_list);
        fragment["scope_defs"] = serde_json::json!(controller.scope_defs_for(scope_list));
    }
    if !procedurals.is_empty() {
        fragment["procedurals"] = serde_json::Value::Array(procedurals);
    }
    Some(fragment)
}

fn collect_fragment_animations(
    xml: &starbreaker_cryxml::CryXml,
    node: &starbreaker_cryxml::CryXmlNode,
) -> Vec<serde_json::Value> {
    let mut values = Vec::new();
    for child in xml.node_children(node) {
        if xml.node_tag(child) == "AnimLayer" {
            let mut blend = serde_json::json!({});
            for layer_child in xml.node_children(child) {
                let child_tag = xml.node_tag(layer_child);
                let attrs = xml.node_attributes(layer_child).collect::<HashMap<_, _>>();
                if child_tag == "Blend" {
                    blend = serde_json::json!({
                        "exit_time": parse_f32_attr(attrs.get("ExitTime").copied()),
                        "start_time": parse_f32_attr(attrs.get("StartTime").copied()),
                        "duration": parse_f32_attr(attrs.get("Duration").copied()),
                    });
                } else if child_tag == "Animation" {
                    let mut animation = serde_json::json!({
                        "name": attrs.get("name").copied().unwrap_or_default(),
                        "blend": blend,
                    });
                    if let Some(flags) = attrs.get("flags") {
                        animation["flags"] = serde_json::json!(flags);
                    }
                    if let Some(speed) = parse_f32_attr(attrs.get("speed").copied()) {
                        animation["speed"] = serde_json::json!(speed);
                    }
                    values.push(animation);
                }
            }
        }
        values.extend(collect_fragment_animations(xml, child));
    }
    values
}

fn collect_fragment_procedurals(
    xml: &starbreaker_cryxml::CryXml,
    node: &starbreaker_cryxml::CryXmlNode,
) -> Vec<serde_json::Value> {
    let mut values = Vec::new();
    for child in xml.node_children(node) {
        if xml.node_tag(child) == "Procedural" {
            let attrs = xml.node_attributes(child).collect::<HashMap<_, _>>();
            let mut params = serde_json::json!({});
            for proc_child in xml.node_children(child) {
                if xml.node_tag(proc_child) != "ProceduralParams" {
                    continue;
                }
                for param in xml.node_children(proc_child) {
                    let param_attrs = xml.node_attributes(param).collect::<HashMap<_, _>>();
                    if let Some(value) = param_attrs.get("value") {
                        params[xml.node_tag(param)] = serde_json::json!(value);
                    }
                }
            }
            values.push(serde_json::json!({
                "type": attrs.get("type").copied().unwrap_or_default(),
                "params": params,
            }));
        }
        values.extend(collect_fragment_procedurals(xml, child));
    }
    values
}

fn mannequin_adb_p4k_path(path: &str) -> String {
    let normalized = path.trim_start_matches("Data/").trim_start_matches("Data\\");
    let with_prefix = if normalized.to_ascii_lowercase().starts_with("animations/")
        || normalized.to_ascii_lowercase().starts_with("animations\\")
    {
        normalized.to_string()
    } else {
        format!("Animations/Mannequin/ADB/{normalized}")
    };
    format!("Data/{}", with_prefix).replace('/', "\\")
}

/// Structured dump of a Mannequin ADB plus its companion ControllerDef
/// XML for diagnostic / debug tooling. Returns a JSON value with one
/// entry per Mannequin Fragment containing `fragment` (group name),
/// `guid`, `tags`, `frag_tags`, `blend_out_duration`, `option_weight`,
/// `animations`, `scopes` and `scope_defs` (resolved from the ControllerDef), and any
/// `procedurals`. Used by the StarBreaker MCP `mannequin_dump` tool.
///
/// Phase 37 conclusion: ADB fragment metadata is captured at
/// fragment scope only — there is no per-bone blend-mode flag.
/// CAF/DBA `Controller` chunks expose `rot_format_flags` and
/// `pos_format_flags` per bone (now visible via `dba_dump`), but
/// these encode keyframe compression format, not additive/override
/// blend mode. Both are surfaced via MCP so empirical inspection can
/// be done from agent sessions; the canonical fallback when neither
/// distinguishes a bone is the geometric convex-hull test (Phase 38).
pub fn dump_mannequin_adb_to_json(
    p4k: &starbreaker_p4k::MappedP4k,
    source: &AnimationControllerSource,
    filter: Option<&str>,
) -> Result<serde_json::Value, Error> {
    let controller = read_controller_def(p4k, &source.animation_controller);
    let adb_path = mannequin_adb_p4k_path(&source.animation_database);
    let data = p4k
        .entry_case_insensitive(&adb_path)
        .and_then(|entry| p4k.read(entry).ok())
        .ok_or_else(|| Error::Other(format!("Cannot load Mannequin ADB: {adb_path}")))?
        .to_vec();
    let xml = starbreaker_cryxml::from_bytes(&data)
        .map_err(|error| Error::Other(format!("Mannequin ADB CryXml parse: {error:?}")))?;
    let mut fragments = Vec::new();
    collect_mannequin_fragments(&xml, xml.root(), None, false, &controller, &mut fragments);

    let filter_lc = filter.map(|f| f.to_ascii_lowercase());
    let filtered: Vec<serde_json::Value> = fragments
        .into_iter()
        .filter(|f| {
            let Some(needle) = filter_lc.as_ref() else {
                return true;
            };
            // Match against fragment group name, GUID, or any animation name.
            if let Some(group) = f.get("fragment").and_then(|v| v.as_str()) {
                if group.to_ascii_lowercase().contains(needle) {
                    return true;
                }
            }
            if let Some(guid) = f.get("guid").and_then(|v| v.as_str()) {
                if guid.to_ascii_lowercase().contains(needle) {
                    return true;
                }
            }
            if let Some(anims) = f.get("animations").and_then(|v| v.as_array()) {
                for a in anims {
                    if let Some(n) = a.get("name").and_then(|v| v.as_str()) {
                        if n.to_ascii_lowercase().contains(needle) {
                            return true;
                        }
                    }
                }
            }
            false
        })
        .collect();

    Ok(serde_json::json!({
        "animation_database": source.animation_database,
        "animation_controller": source.animation_controller,
        "adb_path": adb_path,
        "fragment_count": filtered.len(),
        "fragments": filtered,
    }))
}


#[cfg(test)]
#[path = "mannequin_tests.rs"]
mod tests;
