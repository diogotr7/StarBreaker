//! Authored fog volumes of a `.soc` (WOR-1965).
//!
//! A fog volume is a top-level `Entity` with a `FogVolume` render-proxy child.
//! Its `PropertiesDataCore` holds a `FogVolumeComponentParams` node written as a
//! delta (`__fullyInstanced="0"`): only the attributes that differ from the
//! entity class record are present, also inside nested `Vec3` / `RGB` values,
//! and an entity with no `PropertiesDataCore` uses the record unchanged.
//!
//! - [`extract`] reads the volumes of one CryXML entity document,
//!   container-local, with the authored delta kept as strings.
//! - [`FogVolume::resolve`] overlays that delta on the record's
//!   `FogVolumeComponentParams` (DataCore JSON, field names as in DataCore),
//!   typing each authored value after the record value it replaces.
//! - [`ClassDefaults`] reads that component once per entity class GUID;
//!   [`class_component`] reads any component type (the system star uses it).
//!   [`overlay`] and [`authored_delta`] serve any delta-written component.
//! - [`FogVolume::transformed`] applies the non-item-port delta, as for lights.
use std::collections::HashMap;
use std::str::FromStr;

use serde::Serialize;
use serde_json::{Map, Value as Json};
use starbreaker_cryxml::{CryXml, CryXmlNode};
use starbreaker_datacore::database::Database;

/// DataCore type of the fog volume component.
pub(crate) const COMPONENT_TYPE: &str = "FogVolumeComponentParams";

/// A fog volume entity, container-local, CryEngine Z-up.
#[derive(Debug, Clone, Serialize)]
pub struct FogVolume {
    pub name: String,
    /// `EntityCryGUID` of the entity.
    pub entity_id: Option<String>,
    /// `EntityClassGUID`: the record that holds the component defaults.
    pub entity_class_guid: Option<String>,
    pub position: [f64; 3],
    /// Quaternion `[w, x, y, z]`.
    pub rotation: [f64; 4],
    /// Entity `Scale`, as authored.
    pub scale: [f64; 3],
    pub transform_basis: String,
    /// Name of the record whose component gave the defaults; null when it was
    /// not found (then `params` holds the authored delta only).
    pub defaults_record: Option<String>,
    /// Every `FogVolumeComponentParams` field, DataCore names and nesting
    /// (`size: {x,y,z}`, `color: {r,g,b}`), without `_Type_` tags.
    pub params: Map<String, Json>,
    /// The authored delta, attribute strings by DataCore field name.
    #[serde(skip)]
    pub authored: Map<String, Json>,
}

/// The fog volume entities of one entity document.
pub(crate) fn extract(xml: &CryXml) -> Vec<FogVolume> {
    let root = xml.root();
    let is_container = |tag: &str| tag == "Entities" || tag == "SCOC_Entities";
    let container = if is_container(xml.node_tag(root)) {
        Some(root)
    } else {
        xml.node_children(root).find(|child| is_container(xml.node_tag(child)))
    };
    let mut volumes = Vec::new();
    for entity in container.into_iter().flat_map(|c| xml.node_children(c)) {
        if xml.node_tag(entity) != "Entity"
            || !xml.node_children(entity).any(|c| xml.node_tag(c) == "FogVolume")
        {
            continue;
        }
        let attrs: HashMap<&str, &str> = xml.node_attributes(entity).collect();
        let csv = |key: &str, default: &str| super::parse_csv_f64(attrs.get(key).copied().unwrap_or(default));
        let (pos, rot, scale) = (csv("Pos", "0,0,0"), csv("Rotate", "1,0,0,0"), csv("Scale", "1,1,1"));
        let at = |v: &[f64], i: usize, d: f64| v.get(i).copied().unwrap_or(d);
        let component = xml.node_children(entity)
            .filter(|n| xml.node_tag(n) == "PropertiesDataCore")
            .flat_map(|n| xml.node_children(n))
            .find(|n| xml.node_attributes(n).any(|(k, v)| k == "__type" && v == COMPONENT_TYPE));
        volumes.push(FogVolume {
            name: attrs.get("Name").copied().unwrap_or("").to_owned(),
            entity_id: attrs.get("EntityCryGUID").map(|s| s.to_string()),
            entity_class_guid: attrs.get("EntityClassGUID").map(|s| s.to_string()),
            position: [at(&pos, 0, 0.0), at(&pos, 1, 0.0), at(&pos, 2, 0.0)],
            rotation: [at(&rot, 0, 1.0), at(&rot, 1, 0.0), at(&rot, 2, 0.0), at(&rot, 3, 0.0)],
            scale: [at(&scale, 0, 1.0), at(&scale, 1, 1.0), at(&scale, 2, 1.0)],
            transform_basis: "cryengine_z_up".to_owned(),
            defaults_record: None,
            params: Map::new(),
            authored: component.map(|c| authored_delta(xml, c)).unwrap_or_default(),
        });
    }
    volumes
}

/// Attributes and nested class values of one DataCore node, as strings.
pub(crate) fn authored_delta(xml: &CryXml, node: &CryXmlNode) -> Map<String, Json> {
    let mut map: Map<String, Json> = xml.node_attributes(node)
        .filter(|(k, _)| !k.starts_with("__"))
        .map(|(k, v)| (k.to_owned(), Json::String(v.to_owned())))
        .collect();
    for child in xml.node_children(node) {
        map.insert(xml.node_tag(child).to_owned(), Json::Object(authored_delta(xml, child)));
    }
    map
}

/// `authored` over `defaults`: each authored string takes the JSON type of the
/// value it replaces; fields the delta omits keep the record value. DataCore
/// `_Type_` tags are dropped at every level.
pub(crate) fn overlay(defaults: &Map<String, Json>, authored: &Map<String, Json>) -> Map<String, Json> {
    let mut out = Map::new();
    for (key, value) in defaults.iter().filter(|(key, _)| *key != "_Type_") {
        let value = match value {
            Json::Object(nested) => Json::Object(overlay(nested, &Map::new())),
            other => other.clone(),
        };
        out.insert(key.clone(), value);
    }
    for (key, value) in authored {
        let merged = match (defaults.get(key), value) {
            (Some(Json::Object(base)), Json::Object(delta)) => Json::Object(overlay(base, delta)),
            (base, Json::String(text)) => typed(text, base),
            (_, other) => other.clone(),
        };
        out.insert(key.clone(), merged);
    }
    out
}

/// An authored attribute string typed like `base` (the record value), or by
/// its own form when the record has no such field.
fn typed(text: &str, base: Option<&Json>) -> Json {
    let text = text.trim();
    let boolean = || match text {
        "1" | "true" | "True" => Some(true),
        "0" | "false" | "False" => Some(false),
        _ => None,
    };
    let value = match base {
        Some(Json::Bool(_)) => boolean().map(Json::Bool),
        Some(Json::Number(n)) if n.is_i64() || n.is_u64() => text.parse::<i64>().ok().map(Json::from),
        Some(Json::String(_)) => None,
        _ => text.parse::<f64>().ok().and_then(|v| serde_json::Number::from_f64(v).map(Json::Number)),
    };
    value.unwrap_or_else(|| Json::String(text.to_owned()))
}

impl FogVolume {
    /// Fill `params` from the class record's component (`record_name`,
    /// `defaults`) overlaid with the authored delta; `None` keeps the delta only.
    pub(crate) fn resolve(&mut self, defaults: Option<(&str, &Map<String, Json>)>) {
        let empty = Map::new();
        self.defaults_record = defaults.map(|(name, _)| name.to_owned());
        self.params = overlay(defaults.map_or(&empty, |(_, d)| d), &self.authored);
    }

    /// Apply a container delta to the volume frame (as for lights).
    pub(crate) fn transformed(mut self, delta: [[f32; 4]; 4]) -> Self {
        let delta = glam::DMat4::from_cols_array_2d(&delta.map(|c| c.map(f64::from)));
        let (_, delta_rotation, _) = delta.to_scale_rotation_translation();
        self.position = delta.transform_point3(glam::DVec3::from_array(self.position)).to_array();
        let [w, x, y, z] = self.rotation;
        let rotation = (delta_rotation * glam::DQuat::from_xyzw(x, y, z, w)).normalize();
        self.rotation = [rotation.w, rotation.x, rotation.y, rotation.z];
        self
    }
}

/// The component of DataCore type `component_type` in one record's DataCore JSON.
fn component_of(record: &Json, component_type: &str) -> Option<Map<String, Json>> {
    record["_RecordValue_"]["Components"].as_array()?.iter()
        .find(|c| c["_Type_"] == component_type)?
        .as_object()
        .cloned()
}

/// The class record's name and fog component, per entity class GUID.
#[derive(Default)]
pub(crate) struct ClassDefaults(HashMap<String, Option<(String, Map<String, Json>)>>);

impl ClassDefaults {
    pub(crate) fn get(&mut self, db: &Database, guid: Option<&str>) -> Option<(&str, &Map<String, Json>)> {
        let guid = guid?;
        self.0.entry(guid.to_owned())
            .or_insert_with(|| {
                let found = load_class_defaults(db, guid);
                if found.is_none() {
                    log::warn!("[fog] no {COMPONENT_TYPE} on entity class {guid}; fog volume keeps its authored delta only");
                }
                found
            })
            .as_ref()
            .map(|(name, component)| (name.as_str(), component))
    }
}

fn load_class_defaults(db: &Database, guid: &str) -> Option<(String, Map<String, Json>)> {
    class_component(db, guid, COMPONENT_TYPE)
}

/// Name of the entity class record `guid` and its component of DataCore type
/// `component_type` (the defaults an authored delta overlays).
pub(crate) fn class_component(db: &Database, guid: &str, component_type: &str) -> Option<(String, Map<String, Json>)> {
    let record = db.record_by_id(&starbreaker_common::CigGuid::from_str(guid).ok()?)?;
    let bytes = starbreaker_datacore::export::to_json_compact(db, record)
        .map_err(|error| log::warn!("[entity class] record JSON for {guid}: {error}"))
        .ok()?;
    let json: Json = serde_json::from_slice(&bytes).ok()?;
    let name = json["_RecordName_"].as_str().map(str::to_owned)
        .unwrap_or_else(|| db.resolve_string2(record.name_offset).to_owned());
    Some((name, component_of(&json, component_type)?))
}

#[cfg(test)]
#[path = "fog_volume_tests.rs"]
mod tests;
