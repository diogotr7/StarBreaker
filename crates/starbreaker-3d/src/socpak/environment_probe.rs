//! Baked environment probes of a `.soc` (WOR-1823).
//!
//! A light group's `BakedInLights` holds `EnvironmentProbe` nodes next to its
//! lamps. Each carries an `EntityComponentEnvironmentLight`: an influence box,
//! intensity and colour per light state, and a baked specular cube
//! (`miscParams.cubemapTexture`, `*_cm.dds`) whose diffuse irradiance cube is the
//! `*_cm_diff.dds` beside it. With GI off the engine's indoor fill is
//! `DiffuseCube(projectorMatrix · n) · intensity · probeWeight`
//! (`TiledLight_SampleDiffuseProbe_Default`), so the export carries both cubes.
//!
//! - [`extract`] reads the probes of one CryXML entity document, in the same
//!   container-local space as the lights.
//! - [`attach_cubes`] reads the two cube files from the socpak, which mounts at its
//!   own directory (`…/<name>.socpak` serves `…/<name>/…`).
//! - [`EnvironmentProbe::transformed`] applies the non-item-port delta, as for lights.
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use serde::Serialize;
use starbreaker_cryxml::{CryXml, CryXmlNode};
use starbreaker_p4k::P4kArchive;

/// One authored light state of a probe.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EnvironmentProbeState {
    pub intensity: Option<f32>,
    /// Linear RGB `color` child.
    pub color: Option<[f32; 3]>,
    /// `cubemapTextureOverride`; null when empty.
    pub cubemap_override: Option<String>,
}

/// A baked environment probe, container-local, CryEngine Z-up.
#[derive(Debug, Clone, Serialize)]
pub struct EnvironmentProbe {
    pub name: String,
    /// `EntityCryGUID` of the probe node.
    pub entity_id: Option<String>,
    /// Name of the light group entity that bakes the probe in.
    pub group: String,
    pub position: [f64; 3],
    /// Quaternion `[w, x, y, z]`.
    pub rotation: [f64; 4],
    pub transform_basis: String,
    /// Component `active`.
    pub active: Option<bool>,
    /// `runtimeParams.enable`: the engine captures the cube at run time.
    pub runtime: Option<bool>,
    pub affects_this_area_only: Option<bool>,
    pub sort_priority: Option<i32>,
    /// `sizeParams` `sizeX/Y/Z`, metres, as authored.
    pub box_size_m: Option<[f32; 3]>,
    /// `sizeParams.global`.
    pub global: Option<bool>,
    /// `miscParams.attenuationFalloffMax`.
    pub attenuation_falloff_max: Option<f32>,
    /// `miscParams.specularMultiplier`.
    pub specular_multiplier: Option<f32>,
    /// `projectionParams.boxProject`.
    pub box_projection: Option<bool>,
    /// `projectionParams` `boxSizeX/Y/Z`, metres.
    pub box_projection_size_m: Option<[f32; 3]>,
    /// `defaultState` when authored, else empty.
    pub active_state: String,
    pub intensity: Option<f32>,
    pub color: Option<[f32; 3]>,
    /// Every authored state, keyed by its element name (`defaultState`, …).
    pub states: BTreeMap<String, EnvironmentProbeState>,
    /// `miscParams.cubemapTexture` as authored; null when empty.
    pub cubemap_source: Option<String>,
    #[serde(skip)]
    pub specular_cube_dds: Option<Arc<[u8]>>,
    #[serde(skip)]
    pub diffuse_cube_dds: Option<Arc<[u8]>>,
}

const STATES: [&str; 4] = ["defaultState", "auxiliaryState", "emergencyState", "cinematicState"];

/// The probes baked into the light groups of one entity document.
pub(crate) fn extract(xml: &CryXml) -> Vec<EnvironmentProbe> {
    let root = xml.root();
    let is_container = |tag: &str| tag == "Entities" || tag == "SCOC_Entities";
    let container = if is_container(xml.node_tag(root)) {
        Some(root)
    } else {
        xml.node_children(root).find(|child| is_container(xml.node_tag(child)))
    };
    let mut probes = Vec::new();
    for entity in container.into_iter().flat_map(|c| xml.node_children(c)) {
        if xml.node_tag(entity) != "Entity" {
            continue;
        }
        let attrs: HashMap<&str, &str> = xml.node_attributes(entity).collect();
        let group = attrs.get("Name").copied().unwrap_or("").to_owned();
        let pos = super::parse_csv_f64(attrs.get("Pos").copied().unwrap_or("0,0,0"));
        let rot = super::parse_csv_f64(attrs.get("Rotate").copied().unwrap_or("1,0,0,0"));
        let scale = super::parse_csv_f64(attrs.get("Scale").copied().unwrap_or("1,1,1"));
        let base_pos = [pos.first(), pos.get(1), pos.get(2)].map(|v| v.copied().unwrap_or(0.0));
        let base_rot = [rot.first().copied().unwrap_or(1.0), rot.get(1).copied().unwrap_or(0.0),
            rot.get(2).copied().unwrap_or(0.0), rot.get(3).copied().unwrap_or(0.0)];
        let base_scale = [scale.first(), scale.get(1), scale.get(2)].map(|v| v.copied().unwrap_or(1.0));

        let groups = xml.node_children(entity)
            .filter(|n| xml.node_tag(n) == "PropertiesDataCore")
            .flat_map(|n| xml.node_children(n))
            .chain(xml.node_children(entity))
            .filter(|n| xml.node_tag(n) == "EntityComponentLightGroup");
        for node in groups
            .flat_map(|g| xml.node_children(g))
            .filter(|n| xml.node_tag(n) == "BakedInLights")
            .flat_map(|b| xml.node_children(b))
            .filter(|n| xml.node_tag(n) == "EnvironmentProbe")
        {
            let Some(component) = xml.node_children(node)
                .find(|c| xml.node_tag(c) == "EntityComponentEnvironmentLight")
            else {
                continue;
            };
            // Same group-to-probe composition as a baked-in lamp.
            let (rel_t, rel_r, rel_s) = super::extract_relative_xform(xml, node);
            let scaled = [0, 1, 2].map(|i| rel_t[i] * base_scale[i] * rel_s[i]);
            let world = super::quat_rotate_vec(&base_rot, &scaled);
            let position = [0, 1, 2].map(|i| base_pos[i] + world[i]);
            let rotation = super::quat_mul(&base_rot, &rel_r);
            let node_attrs: HashMap<&str, &str> = xml.node_attributes(node).collect();
            probes.push(parse_component(
                xml,
                component,
                node_attrs.get("Name").copied().unwrap_or("").to_owned(),
                node_attrs.get("EntityCryGUID").map(|s| s.to_string()),
                group.clone(),
                position,
                rotation,
            ));
        }
    }
    probes
}

fn parse_component(
    xml: &CryXml,
    component: &CryXmlNode,
    name: String,
    entity_id: Option<String>,
    group: String,
    position: [f64; 3],
    rotation: [f64; 4],
) -> EnvironmentProbe {
    let attrs = |node: &CryXmlNode| -> HashMap<String, String> {
        xml.node_attributes(node).map(|(k, v)| (k.to_owned(), v.to_owned())).collect()
    };
    let child = |tag: &str| xml.node_children(component).find(|c| xml.node_tag(c) == tag).map(attrs);
    let own = attrs(component);
    let runtime = child("runtimeParams");
    let size = child("sizeParams");
    let projection = child("projectionParams");
    let misc = child("miscParams");
    let flag = |map: Option<&HashMap<String, String>>, key: &str| map.and_then(|m| m.get(key)).and_then(|v| parse_bool(v));
    let float = |map: Option<&HashMap<String, String>>, key: &str| map.and_then(|m| m.get(key)).and_then(|v| v.trim().parse::<f32>().ok());
    let vec3 = |map: Option<&HashMap<String, String>>, keys: [&str; 3]| -> Option<[f32; 3]> {
        Some([float(map, keys[0])?, float(map, keys[1])?, float(map, keys[2])?])
    };

    let mut states = BTreeMap::new();
    for state in STATES {
        let Some(node) = xml.node_children(component).find(|c| xml.node_tag(c) == state) else {
            continue;
        };
        let state_attrs = attrs(node);
        let color = xml.node_children(node).find(|c| xml.node_tag(c) == "color").map(attrs);
        states.insert(state.to_owned(), EnvironmentProbeState {
            intensity: float(Some(&state_attrs), "intensity"),
            color: vec3(color.as_ref(), ["r", "g", "b"]),
            cubemap_override: non_empty(state_attrs.get("cubemapTextureOverride")),
        });
    }
    let active_state = if states.contains_key("defaultState") { "defaultState" } else { "" };
    let active = states.get(active_state);

    EnvironmentProbe {
        name,
        entity_id,
        group,
        position,
        rotation,
        transform_basis: "cryengine_z_up".to_owned(),
        active: flag(Some(&own), "active"),
        runtime: flag(runtime.as_ref(), "enable"),
        affects_this_area_only: flag(Some(&own), "affectsThisAreaOnly"),
        sort_priority: own.get("sortPriority").and_then(|v| v.trim().parse().ok()),
        box_size_m: vec3(size.as_ref(), ["sizeX", "sizeY", "sizeZ"]),
        global: flag(size.as_ref(), "global"),
        attenuation_falloff_max: float(misc.as_ref(), "attenuationFalloffMax"),
        specular_multiplier: float(misc.as_ref(), "specularMultiplier"),
        box_projection: flag(projection.as_ref(), "boxProject"),
        box_projection_size_m: vec3(projection.as_ref(), ["boxSizeX", "boxSizeY", "boxSizeZ"]),
        active_state: active_state.to_owned(),
        intensity: active.and_then(|s| s.intensity),
        color: active.and_then(|s| s.color),
        states,
        cubemap_source: non_empty(misc.as_ref().and_then(|m| m.get("cubemapTexture"))),
        specular_cube_dds: None,
        diffuse_cube_dds: None,
    }
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.trim() {
        "1" | "true" | "True" => Some(true),
        "0" | "false" | "False" => Some(false),
        _ => None,
    }
}

fn non_empty(value: Option<&String>) -> Option<String> {
    value.map(|v| v.trim()).filter(|v| !v.is_empty()).map(str::to_owned)
}

/// The diffuse irradiance cube baked beside a specular cube: `<x>_cm.dds` ->
/// `<x>_cm_diff.dds` (the engine bakes both from one probe capture).
pub(crate) fn diffuse_sibling(specular: &str) -> Option<String> {
    let lower = specular.to_ascii_lowercase();
    let stem_len = lower.strip_suffix(".dds")?.len();
    Some(format!("{}_diff{}", &specular[..stem_len], &specular[stem_len..]))
}

/// The entry inside `socpak_p4k_path` that serves `path`, when the socpak's
/// mount directory (`<dir>/<name>.socpak` mounts at `<dir>/<name>/`) holds it.
pub(crate) fn socpak_entry_for(socpak_p4k_path: &str, path: &str) -> Option<String> {
    let socpak = super::normalize_socpak_path(socpak_p4k_path);
    let mount = &socpak[..socpak.to_ascii_lowercase().strip_suffix(".socpak")?.len()];
    let name = mount.rsplit('\\').next()?;
    let path = super::normalize_socpak_path(path);
    let prefix = format!("{}\\", mount.to_ascii_lowercase());
    path.to_ascii_lowercase()
        .starts_with(&prefix)
        .then(|| format!("{name}\\{}", &path[prefix.len()..]))
}

/// Read each probe's specular and diffuse cube from the socpak that mounts them.
/// A cube the socpak does not hold stays unread; the export then tries the P4k.
pub(crate) fn attach_cubes(probes: &mut [EnvironmentProbe], inner: &P4kArchive, socpak_p4k_path: &str) {
    let read = |path: &str| -> Option<Arc<[u8]>> {
        let want = socpak_entry_for(socpak_p4k_path, path)?.to_ascii_lowercase();
        let entry = inner.entries().iter()
            .find(|e| e.name.replace('/', "\\").to_ascii_lowercase() == want)?;
        match inner.read(entry) {
            Ok(bytes) => Some(Arc::from(bytes)),
            Err(e) => {
                log::warn!("failed to read probe cube {}: {e}", entry.name);
                None
            }
        }
    };
    for probe in probes {
        let Some(source) = probe.cubemap_source.clone() else { continue };
        probe.specular_cube_dds = read(&source);
        probe.diffuse_cube_dds = diffuse_sibling(&source).and_then(|path| read(&path));
    }
}

impl EnvironmentProbe {
    /// Apply a container delta to the probe frame (as for lights).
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

#[cfg(test)]
#[path = "environment_probe_tests.rs"]
mod tests;
