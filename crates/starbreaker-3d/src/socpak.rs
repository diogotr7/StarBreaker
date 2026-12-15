//! Socpak reader: extracts geometry, lights and authored projector records from P4k.
//!
//! Flow: P4k → socpak (ZIP) → main .soc (CrCh) → IncludedObjects + CryXMLB → InteriorPayload
//!
//! Also resolves CryEngine pak-mounted geometry (`read_geometry_file` /
//! `read_socpak_internal_geometry`): designer "brush" meshes baked inside a
//! `.socpak` are absent from the main P4k tree and must be read from the archive.
//! Brushes and baked lights get matching `GeomLink` keys (`socpak/geom_link.rs`).
//! Baked environment probes and their cube files: `socpak/environment_probe.rs`.
//! Authored fog volumes (`FogVolumeComponentParams`): `socpak/fog_volume.rs`.

use std::collections::{HashMap, HashSet};

use crate::included_objects::IncludedObjects;
use quick_xml::{Reader, XmlVersion};
use quick_xml::events::Event;
use starbreaker_chunks::ChunkFile;
use starbreaker_chunks::known_types::crch;
use starbreaker_cryxml::CryXml;
use starbreaker_datacore::database::Database;
use starbreaker_datacore::query::value::Value;
use starbreaker_p4k::{MappedP4k, P4kArchive};

use crate::error::Error;
use crate::types::{InteriorMesh, InteriorPayload, LightInfo, LightStateInfo};

#[cfg(test)]
#[path = "socpak_light_tests.rs"]
mod light_field_tests;

pub(crate) mod light_component;
mod light_clip_box;
pub(crate) mod light_anchor;
pub(crate) mod entity_links;
#[cfg(test)]
#[path = "socpak_entity_tests.rs"]
mod entity_tests;
#[cfg(test)]
#[path = "socpak_geom_link_tests.rs"]
mod geom_link_tests;
mod geom_link;
mod room_containment;
pub(crate) mod room_volume;
pub(crate) mod environment_probe;
pub(crate) mod fog_volume;
#[path = "socpak_light_fields.rs"]
pub(crate) mod light_fields;

// TODO(WOR-1049, Radagast): prove these proxy factors from source units or
// retire them after physical calibration. They are not engine defaults.
// Tracked by docs/retirement/retained-input-provenance.json and its scoped guard.
const LIGHT_AUTHORED_INTENSITY_SCALE: f32 = 1500.0;
const AMBIENT_PROXY_DIRECT_FACTOR: f32 = 0.25;

// ── DataCore query ──────────────────────────────────────────────────────────

/// Container reference from DataCore VehicleComponentParams.objectContainers[].
#[derive(Debug, Clone)]
pub struct ObjectContainerRef {
    pub bone_name: Option<String>,
    pub file_name: String,
    pub offset_position: [f32; 3],
    pub offset_rotation: [f32; 3], // Ang3 (degrees)
}

/// Query VehicleComponentParams.objectContainers from a ship entity record.
pub fn query_object_containers(
    db: &Database,
    record: &starbreaker_datacore::types::Record,
) -> Vec<ObjectContainerRef> {
    let vehicle_containers = db
        .compile_path::<Value>(
        record.struct_id(),
        "Components[VehicleComponentParams].objectContainers",
    )
        .ok()
        .and_then(|path| db.query::<Value>(&path, record).ok())
        .unwrap_or_default();
    let direct_object_container = db
        .compile_path::<String>(
            record.struct_id(),
            "Components[SObjectContainerComponentParams].objectContainer",
        )
        .ok()
        .and_then(|path| db.query_single::<String>(&path, record).ok().flatten());

    collect_object_container_refs(&vehicle_containers, direct_object_container.as_deref())
}

fn parse_container_ref(val: &Value) -> Option<ObjectContainerRef> {
    let Value::Object { fields, .. } = val else {
        return None;
    };
    // Dump all fields for debugging
    for (k, v) in fields.iter() {
        log::debug!("  container field: {k} = {v:?}");
    }

    let fields: HashMap<&str, &Value> = fields.iter().map(|(k, v)| (*k, v)).collect();

    let file_name = match fields.get("fileName") {
        Some(Value::String(s)) if !s.is_empty() => (*s).to_owned(),
        _ => return None,
    };
    let bone_name = match fields.get("boneName") {
        Some(Value::String(s)) if !s.is_empty() => Some((*s).to_owned()),
        _ => None,
    };
    let (offset_position, offset_rotation) = extract_offset(fields.get("Offset"));

    Some(ObjectContainerRef {
        bone_name,
        file_name,
        offset_position,
        offset_rotation,
    })
}

fn collect_object_container_refs(
    vehicle_containers: &[Value<'_>],
    direct_object_container: Option<&str>,
) -> Vec<ObjectContainerRef> {
    let mut containers = vehicle_containers
        .iter()
        .filter_map(parse_container_ref)
        .collect::<Vec<_>>();
    if let Some(file_name) = direct_object_container.filter(|file_name| !file_name.is_empty()) {
        containers.push(ObjectContainerRef {
            bone_name: None,
            file_name: file_name.to_owned(),
            offset_position: [0.0, 0.0, 0.0],
            offset_rotation: [0.0, 0.0, 0.0],
        });
    }
    containers
}

fn authored_light_intensity_to_candela(intensity_raw: f32) -> f32 {
    intensity_raw * LIGHT_AUTHORED_INTENSITY_SCALE
}

fn authored_light_intensity_to_candela_semantic(
    intensity_raw: f32,
    semantic_light_kind: &str,
    glow_multiplier: f32,
) -> f32 {
    let base = authored_light_intensity_to_candela(intensity_raw);
    if semantic_light_kind.eq_ignore_ascii_case("ambient_proxy") {
        return base * glow_multiplier.max(0.0) * AMBIENT_PROXY_DIRECT_FACTOR;
    }
    base
}

fn extract_offset(offset_val: Option<&&Value>) -> ([f32; 3], [f32; 3]) {
    let mut pos = [0.0f32; 3];
    let mut rot = [0.0f32; 3];

    if let Some(Value::Object { fields, .. }) = offset_val {
        let fields: HashMap<&str, &Value> = fields.iter().map(|(k, v)| (*k, v)).collect();

        if let Some(Value::Object { fields: pf, .. }) = fields.get("Position") {
            let pf: HashMap<&str, &Value> = pf.iter().map(|(k, v)| (*k, v)).collect();
            if let Some(Value::Float(x)) = pf.get("x") {
                pos[0] = *x;
            }
            if let Some(Value::Float(y)) = pf.get("y") {
                pos[1] = *y;
            }
            if let Some(Value::Float(z)) = pf.get("z") {
                pos[2] = *z;
            }
        }
        if let Some(Value::Object { fields: rf, .. }) = fields.get("Rotation") {
            let rf: HashMap<&str, &Value> = rf.iter().map(|(k, v)| (*k, v)).collect();
            if let Some(Value::Float(x)) = rf.get("x") {
                rot[0] = *x;
            }
            if let Some(Value::Float(y)) = rf.get("y") {
                rot[1] = *y;
            }
            if let Some(Value::Float(z)) = rf.get("z") {
                rot[2] = *z;
            }
        }
    }
    (pos, rot)
}

// ── Socpak loading ──────────────────────────────────────────────────────────

/// Load a single socpak and extract its interior geometry + lights.
pub fn load_interior_from_socpak(
    p4k: &MappedP4k,
    socpak_path: &str,
    container_transform: [[f32; 4]; 4],
    non_item_port_transform_delta: [[f32; 4]; 4],
    root_item_port_reference_candidates: &[[[f32; 4]; 4]],
) -> Result<InteriorPayload, Error> {
    let p4k_path = normalize_socpak_path(socpak_path);

    let entry = p4k
        .entry_case_insensitive(&p4k_path)
        .ok_or_else(|| Error::MissingSocpak(p4k_path.clone()))?;

    let socpak_data = p4k
        .read(entry)
        .map_err(|e| Error::P4kRead(format!("{p4k_path}: {e}")))?;

    let inner = P4kArchive::from_bytes(&socpak_data)
        .map_err(|e| Error::P4kRead(format!("ZIP parse {p4k_path}: {e}")))?;

    let name = socpak_path
        .rsplit(&['/', '\\'])
        .next()
        .unwrap_or(socpak_path)
        .strip_suffix(".socpak")
        .unwrap_or(socpak_path)
        .to_string();

    // Parse ALL .soc files in the socpak (main + children).
    // The main .soc has IncludedObjects geometry; child .socs have lights and VFX entities.
    let soc_entries: Vec<_> = inner
        .entries()
        .iter()
        .filter(|e| e.name.to_lowercase().ends_with(".soc"))
        .collect();

    if soc_entries.is_empty() {
        return Err(Error::MissingSocpak(format!("No .soc in {p4k_path}")));
    }

    // Transit destinations authored in the socpak's metadata sidecar
    // (`<name>/metadata/sctransitdestination.xml`): floor positions + loc
    // keys, socpak-pivot-relative — the SAME raw space as the `.soc` entity
    // transforms, so the spatial association below runs before any container
    // or item-port delta transform is applied.
    let mut transit_destinations = Vec::new();
    for entry in inner.entries() {
        let lowered = entry.name.to_ascii_lowercase().replace('\\', "/");
        if !lowered.ends_with("metadata/sctransitdestination.xml") {
            continue;
        }
        match inner.read(entry) {
            Ok(data) => transit_destinations.extend(parse_transit_destinations(&data)),
            Err(e) => log::warn!("failed to read {}: {e}", entry.name),
        }
    }

    // Room registry sidecar (`<name>/metadata/entitycomponentroom.xml`): the
    // CryGUIDs of the container's rooms. Area shapes in the `.soc` that link
    // one of them describe that room's extent (see `room_volume`).
    let mut room_guids = HashSet::new();
    for entry in inner.entries() {
        let lowered = entry.name.to_ascii_lowercase().replace('\\', "/");
        if !lowered.ends_with("metadata/entitycomponentroom.xml") {
            continue;
        }
        match inner.read(entry) {
            Ok(data) => room_guids.extend(room_volume::parse_room_registry(&data)),
            Err(e) => log::warn!("failed to read {}: {e}", entry.name),
        }
    }

    let mut meshes = Vec::new();
    let mut lights = Vec::new();
    let mut environment_probes = Vec::new();
    let mut fog_volumes = Vec::new();
    let mut room_volumes = Vec::new();
    let mut projectors = Vec::new();
    let mut projector_refusals = Vec::new();
    let mut tint_palette_names = Vec::new();

    for soc_entry in &soc_entries {
        let soc_data = match inner.read(soc_entry) {
            Ok(d) => d,
            Err(e) => {
                log::warn!("failed to read {}: {e}", soc_entry.name);
                continue;
            }
        };

        match parse_soc(&soc_data, &soc_entry.name, container_transform, &room_guids) {
            Ok((mut payload, palette_names)) => {
                associate_transit_locations(&mut payload.meshes, &transit_destinations);
                log::debug!(
                    "  .soc '{}' → {} meshes, {} lights",
                    soc_entry.name,
                    payload.meshes.len(),
                    payload.lights.len()
                );
                meshes.extend(
                    payload
                        .meshes
                        .into_iter()
                        .map(|mesh| transform_non_item_port_mesh(mesh, non_item_port_transform_delta)),
                );
                lights.extend(
                    payload
                        .lights
                        .into_iter()
                        .map(|light| transform_non_item_port_light(light, non_item_port_transform_delta)),
                );
                environment_probes.extend(
                    payload
                        .environment_probes
                        .into_iter()
                        .map(|probe| probe.transformed(non_item_port_transform_delta)),
                );
                fog_volumes.extend(
                    payload
                        .fog_volumes
                        .into_iter()
                        .map(|volume| volume.transformed(non_item_port_transform_delta)),
                );
                projector_refusals.extend(payload.projector_refusals);
                projectors.extend(payload.projectors.into_iter().map(|mut projector| {
                    projector.source_to_container_transform = non_item_port_transform_delta;
                    projector
                }));
                room_volumes.extend(
                    payload
                        .room_volumes
                        .into_iter()
                        .map(|volume| volume.transformed(non_item_port_transform_delta)),
                );
                if tint_palette_names.is_empty() {
                    tint_palette_names = palette_names;
                }
            }
            Err(e) => {
                log::warn!("failed to parse {}: {e}", soc_entry.name);
            }
        }
    }

    meshes.extend(extract_root_item_port_meshes(
        &inner,
        &name,
        container_transform,
        root_item_port_reference_candidates,
    ));
    if let Some((_, descriptor)) = read_root_container_xml(&inner, &name) {
        light_anchor::assign_item_port_positions(
            &mut lights,
            &light_anchor::parse_item_port_positions(&descriptor),
        );
    }

    environment_probe::attach_cubes(&mut environment_probes, &inner, &p4k_path);

    Ok(InteriorPayload {
        name,
        parent_entity_name: None,
        parent_node_name: None,
        meshes,
        lights,
        environment_probes,
        fog_volumes,
        room_volumes,
        projectors,
        projector_refusals,
        container_transform,
        tint_palette_names,
    })
}

/// Load a socpak plus every manifest-declared child socpak instance.
///
/// Child manifests carry local quaternion transforms. Those transforms are
/// composed into world/container space here so downstream interior export can
/// flatten the recursive tree without losing repeated instances.
pub(crate) fn load_interior_tree_from_socpak_filtered_with_progress<F>(
    p4k: &MappedP4k,
    socpak_path: &str,
    container_transform: [[f32; 4]; 4],
    non_item_port_transform_delta: [[f32; 4]; 4],
    root_item_port_reference_candidates: &[[[f32; 4]; 4]],
    path_filter: Option<&HashSet<String>>,
    progress: &mut F,
) -> Result<Vec<InteriorPayload>, Error>
where
    F: FnMut(SocpakTreeProgress),
{
    let mut payloads = Vec::new();
    let mut ancestors = HashSet::new();
    let mut containers_loaded = 0usize;
    collect_interior_tree_from_socpak(
        p4k,
        socpak_path,
        container_transform,
        non_item_port_transform_delta,
        root_item_port_reference_candidates,
        0,
        &mut ancestors,
        &mut payloads,
        &mut containers_loaded,
        path_filter,
        progress,
    )?;
    Ok(payloads)
}

#[derive(Debug, Clone)]
pub struct SocpakHierarchyNode {
    pub path: String,
    pub name: String,
    pub entity_name: Option<String>,
    pub class_name: Option<String>,
    pub depth: usize,
    pub mesh_count: usize,
    pub light_count: usize,
    pub children: Vec<SocpakHierarchyNode>,
}

pub(crate) fn inspect_interior_tree_from_socpak(
    p4k: &MappedP4k,
    socpak_path: &str,
) -> Result<SocpakHierarchyNode, Error> {
    let mut ancestors = HashSet::new();
    inspect_interior_tree_from_socpak_inner(p4k, socpak_path, None, None, 0, &mut ancestors)
}

fn inspect_interior_tree_from_socpak_inner(
    p4k: &MappedP4k,
    socpak_path: &str,
    entity_name: Option<String>,
    class_name: Option<String>,
    depth: usize,
    ancestors: &mut HashSet<String>,
) -> Result<SocpakHierarchyNode, Error> {
    let normalized_path = normalize_socpak_filter_key(socpak_path);
    if !ancestors.insert(normalized_path) {
        log::warn!("skipping cyclic socpak child reference: {socpak_path}");
        return Ok(SocpakHierarchyNode {
            path: normalize_socpak_path(socpak_path),
            name: socpak_display_name(socpak_path),
            entity_name,
            class_name,
            depth,
            mesh_count: 0,
            light_count: 0,
            children: Vec::new(),
        });
    }

    let identity = glam::Mat4::IDENTITY.to_cols_array_2d();
    let payload = load_interior_from_socpak(
        p4k,
        socpak_path,
        identity,
        identity,
        std::slice::from_ref(&identity),
    )?;
    let child_refs = read_child_socpak_refs(p4k, socpak_path)?;
    let mut children = Vec::with_capacity(child_refs.len());
    for child in child_refs {
        children.push(inspect_interior_tree_from_socpak_inner(
            p4k,
            &child.socpak_path,
            Some(child.entity_name),
            Some(child.class_name),
            depth + 1,
            ancestors,
        )?);
    }
    ancestors.remove(&normalize_socpak_filter_key(socpak_path));

    Ok(SocpakHierarchyNode {
        path: normalize_socpak_path(socpak_path),
        name: socpak_display_name(socpak_path),
        entity_name,
        class_name,
        depth,
        mesh_count: payload.meshes.len(),
        light_count: payload.lights.len(),
        children,
    })
}

fn socpak_display_name(path: &str) -> String {
    path.rsplit(&['/', '\\'])
        .next()
        .unwrap_or(path)
        .strip_suffix(".socpak")
        .unwrap_or(path)
        .to_string()
}

fn collect_interior_tree_from_socpak<F>(
    p4k: &MappedP4k,
    socpak_path: &str,
    container_transform: [[f32; 4]; 4],
    non_item_port_transform_delta: [[f32; 4]; 4],
    root_item_port_reference_candidates: &[[[f32; 4]; 4]],
    depth: usize,
    ancestors: &mut HashSet<String>,
    payloads: &mut Vec<InteriorPayload>,
    containers_loaded: &mut usize,
    path_filter: Option<&HashSet<String>>,
    progress: &mut F,
) -> Result<(), Error>
where
    F: FnMut(SocpakTreeProgress),
{
    let normalized_path = normalize_socpak_path(socpak_path).to_ascii_lowercase();
    if !ancestors.insert(normalized_path.clone()) {
        log::warn!("skipping cyclic socpak child reference: {socpak_path}");
        return Ok(());
    }

    progress(SocpakTreeProgress {
        socpak_path: socpak_path.to_string(),
        depth,
        containers_loaded: *containers_loaded,
        child_count: 0,
        mesh_count: 0,
        light_count: 0,
        stage: "Opening socpak archive".to_string(),
    });

    let payload = load_interior_from_socpak(
        p4k,
        socpak_path,
        container_transform,
        non_item_port_transform_delta,
        root_item_port_reference_candidates,
    )?;
    *containers_loaded += 1;
    let mesh_count = payload.meshes.len();
    let light_count = payload.lights.len();
    payloads.push(payload);

    let child_refs = read_child_socpak_refs(p4k, socpak_path)?;
    progress(SocpakTreeProgress {
        socpak_path: socpak_path.to_string(),
        depth,
        containers_loaded: *containers_loaded,
        child_count: child_refs.len(),
        mesh_count,
        light_count,
        stage: if child_refs.is_empty() {
            "Loaded container payload".to_string()
        } else {
            format!("Discovered {} child container(s)", child_refs.len())
        },
    });

    for child in child_refs {
        if path_filter
            .is_some_and(|filter| !filter.contains(&normalize_socpak_filter_key(&child.socpak_path)))
        {
            continue;
        }
        log::debug!(
            "descending socpak child '{}' ({}) -> {}",
            child.entity_name,
            child.class_name,
            child.socpak_path
        );
        let parent = glam::Mat4::from_cols_array_2d(&container_transform);
        let local = glam::Mat4::from_cols_array_2d(&child.local_transform);
        let child_transform = (parent * local).to_cols_array_2d();
        collect_interior_tree_from_socpak(
            p4k,
            &child.socpak_path,
            child_transform,
            non_item_port_transform_delta,
            std::slice::from_ref(&child_transform),
            depth + 1,
            ancestors,
            payloads,
            containers_loaded,
            path_filter,
            progress,
        )?;
    }

    ancestors.remove(&normalized_path);
    Ok(())
}

pub(crate) fn normalize_socpak_path(path: &str) -> String {
    let normalized = path.replace('/', "\\");
    if normalized.to_lowercase().starts_with("data\\") {
        normalized
    } else {
        format!("Data\\{normalized}")
    }
}

pub(crate) fn normalize_socpak_filter_key(path: &str) -> String {
    normalize_socpak_path(path).to_ascii_lowercase()
}

/// Split a CryEngine pak-mounted geometry path into its owning `.socpak` and the
/// entry inside that archive.
///
/// CIG authors pak-internal geometry with a doubled path separator at the mount
/// point, e.g. `…\hangar_xltop_001\\Brush\designer_40.cgf`: the part before the
/// `\\` is the container (a `.socpak` mounted at its own directory) and the part
/// after is the file inside it, stored under the socpak's `<name>\` root. Returns
/// `None` when the path carries no pak-mount marker.
fn split_socpak_internal_path(p4k_path: &str) -> Option<(String, String)> {
    let idx = p4k_path.find("\\\\")?;
    let container = &p4k_path[..idx];
    let inner_rel = &p4k_path[idx + 2..];
    let socpak_name = container.rsplit('\\').next().unwrap_or(container);
    Some((
        format!("{container}.socpak"),
        format!("{socpak_name}\\{inner_rel}"),
    ))
}

/// Read a geometry file that lives inside a `.socpak` archive (CryEngine
/// pak-mounted geometry — e.g. designer "brush" meshes baked into a container).
/// These entries are absent from the main P4k tree, so they are read from the
/// owning archive identified by [`split_socpak_internal_path`].
/// A transit destination (elevator floor) authored in the socpak's
/// `metadata/sctransitdestination.xml` sidecar.
#[derive(Debug, Clone, PartialEq)]
pub struct TransitDestination {
    /// Floor-name localization key (`nameIdentifier`, e.g.
    /// `@ui_interactor_carrack_garage` → "Sub Deck").
    pub name_identifier: String,
    /// Socpak-pivot-relative position (`PivotRelativePos`).
    pub position: [f32; 3],
    /// Association radius (`Radius`): a transit peripheral within this
    /// distance is served by the destination.
    pub radius: f32,
}

/// Parse `metadata/sctransitdestination.xml` (binary CryXMLB or plain text)
/// into the authored transit destinations.
pub(crate) fn parse_transit_destinations(data: &[u8]) -> Vec<TransitDestination> {
    if let Ok(xml) = starbreaker_cryxml::from_bytes(data) {
        let mut destinations = Vec::new();
        fn walk(
            xml: &CryXml,
            node: &starbreaker_cryxml::CryXmlNode,
            destinations: &mut Vec<TransitDestination>,
        ) {
            if xml.node_tag(node) == "Entity" {
                let attrs: HashMap<&str, &str> = xml.node_attributes(node).collect();
                push_transit_destination(&attrs, destinations);
            }
            for child in xml.node_children(node) {
                walk(xml, child, destinations);
            }
        }
        walk(&xml, xml.root(), &mut destinations);
        return destinations;
    }

    let Ok(text) = std::str::from_utf8(data) else {
        return Vec::new();
    };
    let mut reader = Reader::from_str(text);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut destinations = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) if e.name().as_ref() == "Entity" => {
                let mut attrs: HashMap<String, String> = HashMap::new();
                for attr in e.attributes().flatten() {
                    let key = attr.key.as_ref().to_owned();
                    if let Ok(value) = attr.normalized_value(XmlVersion::Implicit1_0) {
                        attrs.insert(key, value.into_owned());
                    }
                }
                let borrowed: HashMap<&str, &str> = attrs
                    .iter()
                    .map(|(key, value)| (key.as_str(), value.as_str()))
                    .collect();
                push_transit_destination(&borrowed, &mut destinations);
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(e) => {
                log::warn!("failed to parse transit destination xml: {e}");
                break;
            }
        }
        buf.clear();
    }
    destinations
}

fn push_transit_destination(attrs: &HashMap<&str, &str>, destinations: &mut Vec<TransitDestination>) {
    let Some(name_identifier) = attrs.get("nameIdentifier").filter(|s| !s.trim().is_empty()) else {
        return;
    };
    if attrs.get("enabled").copied() == Some("false") {
        return;
    }
    let Some(position) = attrs.get("PivotRelativePos").and_then(|s| parse_vec3_csv(s)) else {
        return;
    };
    let radius = attrs
        .get("Radius")
        .and_then(|s| s.trim().parse::<f32>().ok())
        .unwrap_or(0.0);
    destinations.push(TransitDestination {
        name_identifier: name_identifier.trim().to_string(),
        position,
        radius,
    });
}

/// Associate each canvas-bearing transit screen with the NEAREST authored
/// `TransitDestination` within that destination's radius. The console entity
/// carries no destination reference — the engine's transit system associates
/// peripherals spatially, so the exporter mirrors that: both positions are
/// socpak-pivot-relative (destination `PivotRelativePos` vs the entity's raw
/// `.soc` transform), and real data separates cleanly (Carrack: every
/// lift-call screen is ≤2.2 m from exactly one destination; radii are 16–20 m
/// with floors many metres apart).
fn associate_transit_locations(meshes: &mut [InteriorMesh], destinations: &[TransitDestination]) {
    if destinations.is_empty() {
        return;
    }
    for mesh in meshes.iter_mut() {
        if mesh.ui_canvas_guid.is_none() {
            continue;
        }
        let pos = [mesh.transform[3][0], mesh.transform[3][1], mesh.transform[3][2]];
        let mut best: Option<(&TransitDestination, f32)> = None;
        for destination in destinations {
            let d = [
                destination.position[0] - pos[0],
                destination.position[1] - pos[1],
                destination.position[2] - pos[2],
            ];
            let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            if dist <= destination.radius
                && best.is_none_or(|(_, best_dist)| dist < best_dist)
            {
                best = Some((destination, dist));
            }
        }
        if let Some((destination, _)) = best {
            mesh.ui_location_loc_key = Some(destination.name_identifier.clone());
        }
    }
}

pub(crate) fn read_socpak_internal_geometry(p4k: &MappedP4k, p4k_path: &str) -> Option<Vec<u8>> {
    let (socpak_path, inner_entry) = split_socpak_internal_path(p4k_path)?;
    let entry = p4k.entry_case_insensitive(&socpak_path)?;
    let socpak_data = p4k.read(entry).ok()?;
    let inner = P4kArchive::from_bytes(&socpak_data).ok()?;
    let want = inner_entry.replace('/', "\\").to_ascii_lowercase();
    let inner_ref = inner
        .entries()
        .iter()
        .find(|e| e.name.replace('/', "\\").to_ascii_lowercase() == want)?;
    inner.read(inner_ref).ok()
}

/// Read a geometry file by P4k path, falling back to the owning `.socpak` archive
/// when the path points at pak-mounted geometry that is absent from the main P4k.
pub(crate) fn read_geometry_file(p4k: &MappedP4k, p4k_path: &str) -> Option<Vec<u8>> {
    if let Some(entry) = p4k.entry_case_insensitive(p4k_path) {
        if let Ok(bytes) = p4k.read(entry) {
            return Some(bytes);
        }
    }
    read_socpak_internal_geometry(p4k, p4k_path)
}

/// Scene projectors of one IncludedObjects chunk, each with its box proof.
/// The proof fits the chunk's authoring frame, so it takes the whole chunk.
pub(crate) fn scene_projectors(
    soc_name: &str,
    chunk_id: i32,
    projectors: Vec<crate::IncludedProjector>,
) -> Vec<crate::SceneProjector> {
    let boxes = crate::prove_boxes(&projectors);
    projectors
        .into_iter()
        .zip(boxes)
        .map(|(authored, projection_box)| {
            crate::SceneProjector::new(soc_name.to_string(), chunk_id, authored, projection_box)
        })
        .collect()
}

/// Parse a .soc file's CrCh chunks. Returns meshes/lights + tint palette names.
fn parse_soc(
    data: &[u8],
    name: &str,
    container_transform: [[f32; 4]; 4],
    room_guids: &HashSet<String>,
) -> Result<(InteriorPayload, Vec<String>), Error> {
    let cf =
        ChunkFile::from_bytes(data).map_err(|e| Error::ChunkParse(format!("{name}.soc: {e}")))?;

    let ChunkFile::CrCh(crch_file) = &cf else {
        return Err(Error::ChunkParse(format!(
            "{name}.soc: expected CrCh, got IVO"
        )));
    };

    let mut meshes = Vec::new();
    let mut lights = Vec::new();
    let mut environment_probes = Vec::new();
    let mut fog_volumes = Vec::new();
    let mut room_volumes = Vec::new();
    let mut projectors = Vec::new();
    let mut projector_refusals = Vec::new();
    let mut palette_names = Vec::new();
    let mut included_chunks = 0usize;

    for chunk in crch_file.chunks() {
        let chunk_data = crch_file.chunk_data(chunk);

        match chunk.chunk_type {
            crch::INCLUDED_OBJECTS if chunk.version != 1 || chunk.big_endian => {
                let reason = format!("projector_chunk_layout_unsupported: version {} / big_endian {}", chunk.version, chunk.big_endian);
                log::warn!("{name}: chunk {}: {reason}", chunk.id);
                projector_refusals.push(crate::SceneProjectorRefusal {
                    source_soc: name.to_string(), source_chunk_id: chunk.id,
                    refusal: crate::ProjectorRefusal { record_offset: None, reason },
                });
            }
            crch::INCLUDED_OBJECTS => match IncludedObjects::from_bytes(chunk_data) {
                Ok(io) => {
                    // A GeomLink BrushID indexes the .soc's object list. With a
                    // second list in one .soc the id would be ambiguous: no keys.
                    let keyed = included_chunks == 0;
                    if !keyed {
                        log::warn!("{name}: chunk {}: second IncludedObjects list, its brushes get no GeomLink key", chunk.id);
                    }
                    included_chunks += 1;
                    meshes.extend(included_objects_to_meshes(&io, keyed.then_some(name)));
                    projector_refusals.extend(io.projector_refusals.into_iter().map(|refusal| {
                        log::warn!("{name}: chunk {}: {}", chunk.id, refusal.reason);
                        crate::SceneProjectorRefusal { source_soc: name.to_string(), source_chunk_id: chunk.id, refusal }
                    }));
                    projectors.extend(scene_projectors(name, chunk.id, io.projectors));
                    if palette_names.is_empty() {
                        palette_names = io.tint_palette_paths.clone();
                    }
                }
                Err(e) => log::warn!("failed to parse IncludedObjects in {name}: {e}"),
            },
            crch::CRYXMLB => match starbreaker_cryxml::from_bytes(chunk_data) {
                Ok(xml) => {
                    let (entity_meshes, entity_lights) = extract_cryxml_entities(&xml);
                    meshes.extend(entity_meshes);
                    lights.extend(entity_lights);
                    environment_probes.extend(environment_probe::extract(&xml));
                    fog_volumes.extend(fog_volume::extract(&xml));
                    room_volumes.extend(room_volume::extract_room_volumes(&xml, room_guids));
                }
                Err(e) => log::warn!("failed to parse CryXMLB in {name}: {e}"),
            },
            _ => {}
        }
    }
    geom_link::resolve(name, &meshes, &mut lights);

    Ok((InteriorPayload {
        name: name.to_string(),
        parent_entity_name: None,
        parent_node_name: None,
        meshes,
        lights,
        environment_probes,
        fog_volumes,
        room_volumes,
        projectors,
        projector_refusals,
        container_transform,
        tint_palette_names: Vec::new(), // Set by caller from palette_names
    }, palette_names))
}

fn transform_non_item_port_mesh(
    mut mesh: InteriorMesh,
    non_item_port_transform_delta: [[f32; 4]; 4],
) -> InteriorMesh {
    let delta = glam::Mat4::from_cols_array_2d(&non_item_port_transform_delta);
    mesh.transform = (delta * glam::Mat4::from_cols_array_2d(&mesh.transform)).to_cols_array_2d();
    mesh
}

pub(crate) fn transform_non_item_port_light(
    mut light: LightInfo,
    non_item_port_transform_delta: [[f32; 4]; 4],
) -> LightInfo {
    let delta = glam::Mat4::from_cols_array_2d(&non_item_port_transform_delta);
    let (_, delta_rotation, _) = delta.to_scale_rotation_translation();
    let transformed_position = delta.transform_point3(glam::Vec3::new(
        light.position[0] as f32,
        light.position[1] as f32,
        light.position[2] as f32,
    ));
    light.position = [
        transformed_position.x as f64,
        transformed_position.y as f64,
        transformed_position.z as f64,
    ];
    // The group origin lives in the light's frame and moves with it.
    if let Some(group) = light.attachment.as_mut().and_then(|a| a.group_position.as_mut()) {
        *group = delta
            .transform_point3(glam::Vec3::from_array(group.map(|v| v as f32)))
            .to_array()
            .map(f64::from);
    }
    let local_rotation = glam::Quat::from_xyzw(
        light.rotation[1] as f32,
        light.rotation[2] as f32,
        light.rotation[3] as f32,
        light.rotation[0] as f32,
    );
    let transformed_rotation = (delta_rotation * local_rotation).normalize();
    light.rotation = [
        transformed_rotation.w as f64,
        transformed_rotation.x as f64,
        transformed_rotation.y as f64,
        transformed_rotation.z as f64,
    ];
    let transformed_direction = (delta_rotation
        * glam::Vec3::new(
            light.direction_sc[0] as f32,
            light.direction_sc[1] as f32,
            light.direction_sc[2] as f32,
        ))
    .normalize_or_zero();
    light.direction_sc = [
        transformed_direction.x as f64,
        transformed_direction.y as f64,
        transformed_direction.z as f64,
    ];
    light
}

/// The container descriptor (`<name>.xml` at the socpak root): entry name and bytes.
fn read_root_container_xml(inner: &P4kArchive, root_name: &str) -> Option<(String, Vec<u8>)> {
    let root_xml_name = format!("{}.xml", root_name.to_ascii_lowercase());
    let entry = inner.entries().iter().find(|entry| {
        entry.name.replace('/', "\\").to_ascii_lowercase() == root_xml_name
    })?;
    match inner.read(entry) {
        Ok(data) => Some((entry.name.clone(), data)),
        Err(e) => {
            log::warn!("failed to read {}: {e}", entry.name);
            None
        }
    }
}

fn extract_root_item_port_meshes(
    inner: &P4kArchive,
    root_name: &str,
    container_transform: [[f32; 4]; 4],
    root_item_port_reference_candidates: &[[[f32; 4]; 4]],
) -> Vec<InteriorMesh> {
    let Some((entry_name, data)) = read_root_container_xml(inner, root_name) else {
        return Vec::new();
    };

    let root_bounds = parse_editor_bounds(&data).or_else(|| read_root_editor_bounds(inner, root_name));
    let root_item_port_reference_transform = infer_root_item_port_reference_transform(
        inner,
        root_name,
        &data,
        root_item_port_reference_candidates,
    );
    let meshes = extract_item_port_meshes_from_container_xml(
        &data,
        container_transform,
        root_item_port_reference_transform,
    );
    let kept = filter_item_port_meshes_to_editor_bounds(meshes, root_bounds);
    if !kept.is_empty() {
        log::debug!(
            "  root container xml '{}' → {} item-port entities",
            entry_name,
            kept.len()
        );
    }
    kept
}

fn extract_item_port_meshes_from_container_xml(
    data: &[u8],
    container_transform: [[f32; 4]; 4],
    root_item_port_reference_transform: Option<[[f32; 4]; 4]>,
) -> Vec<InteriorMesh> {
    if let Ok(xml) = starbreaker_cryxml::from_bytes(data) {
        return extract_item_port_meshes_from_cryxml(
            &xml,
            container_transform,
            root_item_port_reference_transform,
        );
    }

    let Ok(text) = std::str::from_utf8(data) else {
        return Vec::new();
    };
    extract_item_port_meshes_from_text_xml(
        text,
        container_transform,
        root_item_port_reference_transform,
    )
}

fn extract_item_port_meshes_from_cryxml(
    xml: &CryXml,
    container_transform: [[f32; 4]; 4],
    root_item_port_reference_transform: Option<[[f32; 4]; 4]>,
) -> Vec<InteriorMesh> {
    fn walk(
        xml: &CryXml,
        node: &starbreaker_cryxml::CryXmlNode,
        container_transform: [[f32; 4]; 4],
        root_item_port_reference_transform: Option<[[f32; 4]; 4]>,
        meshes: &mut Vec<InteriorMesh>,
    ) {
        if xml.node_tag(node) == "ItemPort" {
            let attrs: HashMap<&str, &str> = xml.node_attributes(node).collect();
            push_item_port_mesh(
                &attrs,
                container_transform,
                root_item_port_reference_transform,
                meshes,
            );
        }
        for child in xml.node_children(node) {
            walk(
                xml,
                child,
                container_transform,
                root_item_port_reference_transform,
                meshes,
            );
        }
    }

    let mut meshes = Vec::new();
    walk(
        xml,
        xml.root(),
        container_transform,
        root_item_port_reference_transform,
        &mut meshes,
    );
    inherit_colocated_item_port_rotations(&mut meshes);
    meshes
}

fn extract_item_port_meshes_from_text_xml(
    text: &str,
    container_transform: [[f32; 4]; 4],
    root_item_port_reference_transform: Option<[[f32; 4]; 4]>,
) -> Vec<InteriorMesh> {
    let mut reader = Reader::from_str(text);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut meshes = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) if e.name().as_ref() == "ItemPort" => {
                let mut attrs: HashMap<String, String> = HashMap::new();
                for attr in e.attributes().flatten() {
                    let key = attr.key.as_ref().to_owned();
                    if let Ok(value) = attr.normalized_value(XmlVersion::Implicit1_0) {
                        attrs.insert(key, value.into_owned());
                    }
                }
                let borrowed: HashMap<&str, &str> = attrs
                    .iter()
                    .map(|(key, value)| (key.as_str(), value.as_str()))
                    .collect();
                push_item_port_mesh(
                    &borrowed,
                    container_transform,
                    root_item_port_reference_transform,
                    &mut meshes,
                );
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(e) => {
                log::warn!("failed to parse container item-port xml: {e}");
                break;
            }
        }
        buf.clear();
    }

    inherit_colocated_item_port_rotations(&mut meshes);
    meshes
}

fn inherit_colocated_item_port_rotations(meshes: &mut [InteriorMesh]) {
    for i in 0..meshes.len() {
        if !is_identity_basis(meshes[i].transform) {
            continue;
        }

        let position = item_port_translation(meshes[i].transform);
        let mut candidate_rotation: Option<[[f32; 4]; 4]> = None;
        let mut ambiguous = false;

        for (j, candidate) in meshes.iter().enumerate() {
            if i == j {
                continue;
            }
            if !same_position(position, item_port_translation(candidate.transform))
                || is_identity_basis(candidate.transform)
            {
                continue;
            }

            if let Some(existing) = candidate_rotation {
                if !same_rotation(existing, candidate.transform) {
                    ambiguous = true;
                    break;
                }
            } else {
                candidate_rotation = Some(candidate.transform);
            }
        }

        if ambiguous {
            continue;
        }
        if let Some(candidate) = candidate_rotation {
            meshes[i].transform[0][0] = candidate[0][0];
            meshes[i].transform[0][1] = candidate[0][1];
            meshes[i].transform[0][2] = candidate[0][2];
            meshes[i].transform[1][0] = candidate[1][0];
            meshes[i].transform[1][1] = candidate[1][1];
            meshes[i].transform[1][2] = candidate[1][2];
            meshes[i].transform[2][0] = candidate[2][0];
            meshes[i].transform[2][1] = candidate[2][1];
            meshes[i].transform[2][2] = candidate[2][2];
        }
    }
}

fn item_port_translation(transform: [[f32; 4]; 4]) -> [f32; 3] {
    [transform[3][0], transform[3][1], transform[3][2]]
}

fn is_identity_basis(transform: [[f32; 4]; 4]) -> bool {
    same_rotation(
        transform,
        [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ],
    )
}

fn same_position(a: [f32; 3], b: [f32; 3]) -> bool {
    (a[0] - b[0]).abs() <= 1e-3 && (a[1] - b[1]).abs() <= 1e-3 && (a[2] - b[2]).abs() <= 1e-3
}

fn same_rotation(a: [[f32; 4]; 4], b: [[f32; 4]; 4]) -> bool {
    (a[0][0] - b[0][0]).abs() <= 1e-4
        && (a[0][1] - b[0][1]).abs() <= 1e-4
        && (a[0][2] - b[0][2]).abs() <= 1e-4
        && (a[1][0] - b[1][0]).abs() <= 1e-4
        && (a[1][1] - b[1][1]).abs() <= 1e-4
        && (a[1][2] - b[1][2]).abs() <= 1e-4
        && (a[2][0] - b[2][0]).abs() <= 1e-4
        && (a[2][1] - b[2][1]).abs() <= 1e-4
        && (a[2][2] - b[2][2]).abs() <= 1e-4
}

fn push_item_port_mesh(
    attrs: &HashMap<&str, &str>,
    container_transform: [[f32; 4]; 4],
    root_item_port_reference_transform: Option<[[f32; 4]; 4]>,
    meshes: &mut Vec<InteriorMesh>,
) {
    let Some(entity_class_name) = attrs
        .get("name")
        .and_then(|value| normalize_item_port_entity_name(value))
    else {
        return;
    };

    let pos = parse_csv_f64(
        attrs
            .get("interactionOffset")
            .copied()
            .unwrap_or("0,0,0"),
    );
    let rot = parse_csv_f64(attrs.get("rotation").copied().unwrap_or("1,0,0,0"));
    let scale = [1.0, 1.0, 1.0];
    let world_transform = glam::Mat4::from_cols_array_2d(&pos_rot_scale_to_4x4(&pos, &rot, &scale));
    let reference_transform = if attrs.get("resourceLinkToParent").copied() == Some("1") {
        root_item_port_reference_transform.unwrap_or(container_transform)
    } else {
        container_transform
    };
    let reference_transform = glam::Mat4::from_cols_array_2d(&reference_transform);
    let transform = (reference_transform.inverse() * world_transform).to_cols_array_2d();
    meshes.push(InteriorMesh {
        cgf_path: String::new(),
        material_path: None,
        transform,
        entity_class_guid: None,
        entity_class_name: Some(entity_class_name),
        tint_palette_name: None,
        ui_canvas_guid: None,
        ui_location_loc_key: None,
        entity: Default::default(),
        brush_key: None,
    });
}

fn normalize_item_port_entity_name(port_name: &str) -> Option<String> {
    let candidate = if let Some(rest) = port_name.strip_prefix("Port") {
        let digit_count = rest.chars().take_while(|ch| ch.is_ascii_digit()).count();
        if digit_count > 0 && rest.get(digit_count..digit_count + 1) == Some("_") {
            &rest[digit_count + 1..]
        } else {
            port_name
        }
    } else {
        port_name
    };

    let candidate = candidate.split('[').next()?.trim();
    if candidate.is_empty() {
        return None;
    }

    let candidate = if let Some((base, suffix)) = candidate.rsplit_once('-') {
        if !base.is_empty() && !suffix.is_empty() && suffix.chars().all(|ch| ch.is_ascii_digit()) {
            base
        } else {
            candidate
        }
    } else {
        candidate
    };

    Some(candidate.to_string())
}

fn infer_root_item_port_reference_transform(
    inner: &P4kArchive,
    root_name: &str,
    root_xml_data: &[u8],
    root_item_port_reference_candidates: &[[[f32; 4]; 4]],
) -> Option<[[f32; 4]; 4]> {
    if root_item_port_reference_candidates.is_empty() {
        return None;
    }
    if root_item_port_reference_candidates.len() == 1 {
        return root_item_port_reference_candidates.first().copied();
    }
    let bounds = parse_editor_bounds(root_xml_data).or_else(|| read_root_editor_bounds(inner, root_name))?;
    let item_ports = extract_item_port_meshes_from_container_xml(
        root_xml_data,
        glam::Mat4::IDENTITY.to_cols_array_2d(),
        None,
    );
    if item_ports.is_empty() {
        return root_item_port_reference_candidates.first().copied();
    }
    root_item_port_reference_candidates
        .iter()
        .copied()
        .max_by(|left, right| {
            let left_score = score_reference_transform_bounds(*left, &item_ports, bounds);
            let right_score = score_reference_transform_bounds(*right, &item_ports, bounds);
            left_score
                .0
                .cmp(&right_score.0)
                .then_with(|| right_score.1.total_cmp(&left_score.1))
        })
}

fn read_root_editor_bounds(
    inner: &P4kArchive,
    root_name: &str,
) -> Option<([f32; 3], [f32; 3])> {
    let editor_xml_name = format!("{}_editor.xml", root_name.to_ascii_lowercase());
    let entry = inner.entries().iter().find(|entry| {
        entry.name.replace('/', "\\").to_ascii_lowercase() == editor_xml_name
    })?;
    let data = inner.read(entry).ok()?;
    parse_editor_bounds(&data)
}

fn parse_editor_bounds(data: &[u8]) -> Option<([f32; 3], [f32; 3])> {
    if let Ok(xml) = starbreaker_cryxml::from_bytes(data) {
        let attrs: HashMap<&str, &str> = xml.node_attributes(xml.root()).collect();
        return Some((
            parse_vec3_csv(attrs.get("minBounds").copied()?)?,
            parse_vec3_csv(attrs.get("maxBounds").copied()?)?,
        ));
    }
    let text = std::str::from_utf8(data).ok()?;
    let mut reader = Reader::from_str(text);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) if e.name().as_ref() == "ObjectContainer" => {
                let mut min_bounds = None;
                let mut max_bounds = None;
                for attr in e.attributes().flatten() {
                    let key = attr.key.as_ref();
                    let Ok(value) = attr.normalized_value(XmlVersion::Implicit1_0) else {
                        continue;
                    };
                    if key == "minBounds" {
                        min_bounds = Some(parse_vec3_csv(value.as_ref()));
                    } else if key == "maxBounds" {
                        max_bounds = Some(parse_vec3_csv(value.as_ref()));
                    }
                }
                return Some((min_bounds.flatten()?, max_bounds.flatten()?));
            }
            Ok(Event::Eof) => return None,
            Ok(_) => {}
            Err(_) => return None,
        }
        buf.clear();
    }
}

fn parse_vec3_csv(text: &str) -> Option<[f32; 3]> {
    let values = parse_csv_f64(text);
    Some([
        *values.first()? as f32,
        *values.get(1)? as f32,
        *values.get(2)? as f32,
    ])
}

fn filter_item_port_meshes_to_editor_bounds(
    meshes: Vec<InteriorMesh>,
    bounds: Option<([f32; 3], [f32; 3])>,
) -> Vec<InteriorMesh> {
    let Some((min_bounds, max_bounds)) = bounds else {
        return meshes;
    };
    meshes
        .into_iter()
        .filter(|mesh| {
            let translation =
                glam::Mat4::from_cols_array_2d(&mesh.transform).transform_point3(glam::Vec3::ZERO);
            let coords = [translation.x, translation.y, translation.z];
            (0..3).all(|axis| coords[axis] >= min_bounds[axis] && coords[axis] <= max_bounds[axis])
        })
        .collect()
}

fn score_reference_transform_bounds(
    reference_transform: [[f32; 4]; 4],
    item_ports: &[InteriorMesh],
    bounds: ([f32; 3], [f32; 3]),
) -> (usize, f32) {
    let reference_transform = glam::Mat4::from_cols_array_2d(&reference_transform);
    let (min_bounds, max_bounds) = bounds;
    let mut inside = 0usize;
    let mut overflow = 0.0f32;
    for port in item_ports {
        let world = glam::Mat4::from_cols_array_2d(&port.transform);
        let local = reference_transform.inverse() * world;
        let translation = local.transform_point3(glam::Vec3::ZERO);
        let coords = [translation.x, translation.y, translation.z];
        let mut within_bounds = true;
        for axis in 0..3 {
            if coords[axis] < min_bounds[axis] {
                within_bounds = false;
                overflow += min_bounds[axis] - coords[axis];
            } else if coords[axis] > max_bounds[axis] {
                within_bounds = false;
                overflow += coords[axis] - max_bounds[axis];
            }
        }
        if within_bounds {
            inside += 1;
        }
    }
    (inside, overflow)
}

// ── IncludedObjects → InteriorMesh ──────────────────────────────────────────

/// `brush_key_prefix` is the `.soc` name when this chunk's object indices are
/// the ids a `GeomLink` names, `None` when they are not.
fn included_objects_to_meshes(io: &IncludedObjects, brush_key_prefix: Option<&str>) -> Vec<InteriorMesh> {
    log::debug!(
        "  IncludedObjects: {} CGFs, {} objects, {} materials, {} palettes",
        io.cgf_paths.len(),
        io.objects.len(),
        io.material_paths.len(),
        io.tint_palette_paths.len()
    );
    for (i, path) in io.cgf_paths.iter().enumerate() {
        log::debug!("    CGF[{i}]: {path}");
    }
    for (i, path) in io.tint_palette_paths.iter().enumerate() {
        log::debug!("    Palette[{i}]: {path}");
    }
    for obj in &io.objects {
        let path = io
            .cgf_paths
            .get(obj.cgf_index as usize)
            .map(|s| s.as_str())
            .unwrap_or("??");
        let filename = path.rsplit('/').next().unwrap_or(path);
        log::debug!(
            "    obj: cgf_index={}, unknown2={:#x}, v1=[{:.1},{:.1},{:.1}], v2=[{:.1},{:.1},{:.1}] → {}",
            obj.cgf_index,
            obj.unknown2,
            obj.vector1[0],
            obj.vector1[1],
            obj.vector1[2],
            obj.vector2[0],
            obj.vector2[1],
            obj.vector2[2],
            filename
        );
    }

    io.objects
        .iter()
        .enumerate()
        .filter_map(|(index, obj)| {
            let cgf_path = io.cgf_paths.get(obj.cgf_index as usize)?.clone();
            let transform = f64_3x4_to_f32_4x4(&obj.transform);
            Some(InteriorMesh {
                cgf_path,
                material_path: None,
                transform,
                entity_class_guid: None,
                entity_class_name: None,
                tint_palette_name: obj
                    .tint_palette_index
                    .and_then(|i| io.tint_palette_paths.get(i as usize).cloned()),
                ui_canvas_guid: None,
                ui_location_loc_key: None,
                entity: Default::default(),
                brush_key: brush_key_prefix.map(|soc| geom_link::brush_key(soc, index)),
            })
        })
        .collect()
}

fn f64_3x4_to_f32_4x4(m: &[[f64; 3]; 4]) -> [[f32; 4]; 4] {
    [
        [m[0][0] as f32, m[0][1] as f32, m[0][2] as f32, 0.0],
        [m[1][0] as f32, m[1][1] as f32, m[1][2] as f32, 0.0],
        [m[2][0] as f32, m[2][1] as f32, m[2][2] as f32, 0.0],
        [m[3][0] as f32, m[3][1] as f32, m[3][2] as f32, 1.0],
    ]
}

// ── CryXMLB entity extraction ───────────────────────────────────────────────

/// Entity classes to skip (non-visual game logic).
const SKIP_ENTITY_CLASSES: &[&str] = &[
    "ActionArea",
    "AudioAreaAmbience",
    "AudioEnvironmentFeedbackPoint",
    "AudioTriggerSpot",
    "AreaShape",
    "CameraSource",
    "ColorGradient",
    "CommentEntity",
    "EditorCamera",
    "EnvironmentLight",
    "FlographEntity",
    "FogVolume",
    "GravityArea",
    "GravityBox",
    "GreenZone",
    "Hazard",
    "Hint",
    // NOTE: do NOT skip "Ladder" — in CryEngine the `Ladder` entity is an
    // interactive ladder with real visible geometry, not a non-visual area
    // trigger. Skipping it dropped `drak_clipper_lift_access_ladder_01.cgf`,
    // `drak_clipper_lift_access_ladder_hatch_01.cga`, and
    // `drak_clipper_cargo_hold_ladder_01.cgf` from the Clipper interior export.
    "LandingArea",
    "LedgeObject",
    "LocationManager",
    "MusicArea",
    "NavigationArea",
    "ParticleEffect",
    "ParticleField",
    "PlanetAreaEntity",
    "ProceduralPointOfInterestProxy",
    "Room",
    "RoomConnector",
    "SafeTeleportPoint",
    "SCShop",
    "SequenceObjectItem",
    "ShadowRegionEntity",
    "SurfaceRaindropsTarget",
    "TagPoint",
    "TransitDestination",
    "TransitGateway",
    "TransitManager",
    "TransitNavSpline",
    "VibrationAudioPoint",
    "VehicleAudioPoint",
];

/// Lights of a synthetic `.soc` entity document, for tests outside this module.
#[cfg(test)]
pub(crate) fn lights_from_soc_xml(xml: &str) -> Vec<LightInfo> {
    let bytes = crate::test_xml::encode(xml);
    extract_cryxml_entities(&starbreaker_cryxml::from_bytes(&bytes).unwrap()).1
}

fn extract_cryxml_entities(xml: &CryXml) -> (Vec<InteriorMesh>, Vec<LightInfo>) {
    let mut meshes = Vec::new();
    let mut lights = Vec::new();

    let root = xml.root();
    let root_tag = xml.node_tag(root);

    // Find <Entities> or <SCOC_Entities> container
    let entities_node = xml.node_children(root).find(|child| {
        let tag = xml.node_tag(child);
        tag == "Entities" || tag == "SCOC_Entities"
    });

    if let Some(container) = entities_node {
        process_entity_children(xml, container, &mut meshes, &mut lights);
    } else if root_tag == "Entities" || root_tag == "SCOC_Entities" {
        process_entity_children(xml, root, &mut meshes, &mut lights);
    }

    (meshes, lights)
}

fn process_entity_children(
    xml: &CryXml,
    parent: &starbreaker_cryxml::CryXmlNode,
    meshes: &mut Vec<InteriorMesh>,
    lights: &mut Vec<LightInfo>,
) {
    for entity in xml.node_children(parent) {
        if xml.node_tag(entity) != "Entity" {
            continue;
        }

        let attrs: HashMap<&str, &str> = xml.node_attributes(entity).collect();
        let entity_class = attrs.get("EntityClass").copied().unwrap_or("");

        // Skip non-visual entities. Proximity sensors (door triggers) are kept:
        // their class resolves no geometry and the pipeline reads their trigger
        // volume from DataCore.
        if SKIP_ENTITY_CLASSES.contains(&entity_class)
            || entity_class.starts_with("ChipSet_Light")
        {
            continue;
        }

        // Log all attributes for debugging
        let entity_name = attrs.get("Name").copied().unwrap_or("?");
        log::trace!(
            "  CryXML entity: class={entity_class} name={entity_name} attrs={:?}",
            attrs.keys().collect::<Vec<_>>()
        );

        let pos = parse_csv_f64(attrs.get("Pos").copied().unwrap_or("0,0,0"));
        let rot = parse_csv_f64(attrs.get("Rotate").copied().unwrap_or("1,0,0,0"));
        let scale = parse_csv_f64(attrs.get("Scale").copied().unwrap_or("1,1,1"));

        if entity_class == "Light"
            || entity_class == "LightBox"
            || entity_class == "LightGroup"
            || entity_class == "LightGroupPoweredItem"
            || has_light_group_component(xml, entity)
            || find_entity_component_light(xml, entity).is_some()
        {
            let parsed_lights =
                parse_light_entities(xml, entity, &attrs, &pos, &rot, &scale, entity_class);
            lights.extend(parsed_lights);
            // Light components and geometry may coexist on the same entity.
        }

        // Try to extract geometry path from inline PropertiesDataCore
        let transform = pos_rot_scale_to_4x4(&pos, &rot, &scale);
        let material_path = attrs.get("Material").map(|s| s.to_string());

        // A transit-peripheral / interactive-screen entity authors its display
        // canvas inline on its `EntityComponentUIBuildingBlocks` component, which
        // OVERRIDES the entity class default (e.g. an elevator call console picks
        // `OLD_TransitUIPanelExterior_ANVL` over the generic class canvas). Capture
        // it here so the UI binding renders the correct per-instance canvas.
        let ui_canvas_guid = extract_entity_ui_canvas(xml, entity);
        // The entity is spawned from its class: inline geometry overrides only
        // the class geometry, so the class (animation controller, loadout, UI)
        // is kept either way.
        let entity_class_guid = attrs
            .get("EntityClassGUID")
            .filter(|guid| is_nonzero_guid(guid))
            .map(|guid| guid.to_string());
        // The instance's tint palette override is authored on the entity's
        // `<RenderProxy Palette="...">`, the same record-path form as a brush's
        // `tint_palette_paths` entry, so it resolves through the same path.
        let tint_palette_name = extract_entity_render_proxy_palette(xml, entity);
        if let Some(geom_path) = extract_entity_geometry(xml, entity) {
            meshes.push(InteriorMesh {
                cgf_path: geom_path,
                material_path,
                transform,
                entity_class_guid,
                entity_class_name: None,
                tint_palette_name,
                ui_canvas_guid,
                ui_location_loc_key: None,
                entity: entity_links::entity_ref(xml, entity),
                brush_key: None,
            });
        } else if entity_class_guid.is_some() {
            // No inline geometry — resolve via DataCore using EntityClassGUID
            meshes.push(InteriorMesh {
                cgf_path: String::new(),
                material_path,
                transform,
                entity_class_guid,
                entity_class_name: None,
                tint_palette_name,
                ui_canvas_guid,
                ui_location_loc_key: None,
                entity: entity_links::entity_ref(xml, entity),
                brush_key: None,
            });
        }
    }
}

/// The per-instance tint palette record path on an entity's direct
/// `<RenderProxy Palette="...">` child. An empty value is no override.
fn extract_entity_render_proxy_palette(
    xml: &CryXml,
    entity: &starbreaker_cryxml::CryXmlNode,
) -> Option<String> {
    xml.node_children(entity)
        .filter(|node| xml.node_tag(node) == "RenderProxy")
        .flat_map(|node| xml.node_attributes(node))
        .find(|(key, value)| *key == "Palette" && !value.is_empty())
        .map(|(_, value)| value.to_owned())
}

fn extract_entity_geometry(
    xml: &CryXml,
    entity: &starbreaker_cryxml::CryXmlNode,
) -> Option<String> {
    // PropertiesDataCore → EntityGeometryResource → Geometry → Geometry → Geometry → @path
    for child in xml.node_children(entity) {
        if xml.node_tag(child) != "PropertiesDataCore" {
            continue;
        }
        for prop in xml.node_children(child) {
            if xml.node_tag(prop) != "EntityGeometryResource" {
                continue;
            }
            for g1 in xml.node_children(prop) {
                if xml.node_tag(g1) != "Geometry" {
                    continue;
                }
                for g2 in xml.node_children(g1) {
                    if xml.node_tag(g2) != "Geometry" {
                        continue;
                    }
                    for g3 in xml.node_children(g2) {
                        if xml.node_tag(g3) != "Geometry" {
                            continue;
                        }
                        let inner_attrs: HashMap<&str, &str> = xml.node_attributes(g3).collect();
                        if let Some(path) = inner_attrs.get("path")
                            && !path.is_empty()
                        {
                            return Some(path.to_string());
                        }
                    }
                }
            }
        }
    }
    None
}

/// Extract the per-instance UI canvas GUID authored inline on an entity's
/// `EntityComponentUIBuildingBlocks` component, if any.
///
/// Structure (from the `.soc` CryXMLB, sibling of `EntityGeometryResource`):
/// `PropertiesDataCore → EntityComponentUIBuildingBlocks →
///  layers → BuildingBlocksLayer → views → BuildingBlocksView →
///  component[@canvas]`. The `canvas` attribute carries the GUID and OVERRIDES
/// the entity class record's default canvas. The same component subtree also
/// appears (without a real canvas) under `specialWeakPointers` as a
/// `weakPointer`, so we search the subtree for the first node whose `canvas`
/// attribute is a non-zero GUID rather than assuming a fixed depth.
fn extract_entity_ui_canvas(xml: &CryXml, entity: &starbreaker_cryxml::CryXmlNode) -> Option<String> {
    for child in xml.node_children(entity) {
        if xml.node_tag(child) != "PropertiesDataCore" {
            continue;
        }
        for prop in xml.node_children(child) {
            if xml.node_tag(prop) != "EntityComponentUIBuildingBlocks" {
                continue;
            }
            if let Some(canvas) = find_canvas_attribute(xml, prop) {
                return Some(canvas);
            }
        }
    }
    None
}

/// Recursively search `node`'s subtree for a `canvas` attribute holding a
/// non-zero GUID. Returns the first such value found (depth-first).
fn find_canvas_attribute(xml: &CryXml, node: &starbreaker_cryxml::CryXmlNode) -> Option<String> {
    let attrs: HashMap<&str, &str> = xml.node_attributes(node).collect();
    if let Some(canvas) = attrs.get("canvas")
        && is_nonzero_guid(canvas)
    {
        return Some(canvas.to_string());
    }
    for child in xml.node_children(node) {
        if let Some(canvas) = find_canvas_attribute(xml, child) {
            return Some(canvas);
        }
    }
    None
}

/// `true` when `value` looks like a non-empty, non-null, non-zero GUID.
fn is_nonzero_guid(value: &str) -> bool {
    !value.is_empty()
        && !value.eq_ignore_ascii_case("null")
        && value != "00000000-0000-0000-0000-000000000000"
}

/// Parse light properties from CryXML entity.
///
/// Handles both `Light` (single light in PropertiesDataCore/EntityComponentLight)
/// and `LightGroup` (multiple baked-in lights in EntityComponentLightGroup).
fn parse_light_entities(
    xml: &CryXml,
    entity: &starbreaker_cryxml::CryXmlNode,
    attrs: &HashMap<&str, &str>,
    pos: &[f64],
    rot: &[f64],
    scale: &[f64],
    entity_class: &str,
) -> Vec<LightInfo> {
    let base_name = attrs.get("Name").unwrap_or(&"Light").to_string();
    let base_pos = [
        pos.first().copied().unwrap_or(0.0),
        pos.get(1).copied().unwrap_or(0.0),
        pos.get(2).copied().unwrap_or(0.0),
    ];
    let base_rot = [
        rot.first().copied().unwrap_or(1.0),
        rot.get(1).copied().unwrap_or(0.0),
        rot.get(2).copied().unwrap_or(0.0),
        rot.get(3).copied().unwrap_or(0.0),
    ];
    let base_scale = [
        scale.first().copied().unwrap_or(1.0),
        scale.get(1).copied().unwrap_or(1.0),
        scale.get(2).copied().unwrap_or(1.0),
    ];

    if entity_class == "LightGroup" || has_light_group_component(xml, entity) {
        // LightGroup: EntityComponentLightGroup > BakedInLights > Light[]
        // Each Light child has its own EntityComponentLight
        return parse_light_group(xml, entity, &base_name, &base_pos, &base_rot, &base_scale);
    }

    // Single Light: PropertiesDataCore > EntityComponentLight
    if let Some(lc) = find_entity_component_light(xml, entity) {
        if let Some(mut light) =
            build_light_info_from_component(xml, &lc, &base_name, &base_pos, &base_rot)
        {
            if let Some(source) = &mut light.source_component {
                source.class = Some(entity_class.to_owned());
            }
            return vec![light];
        }
    }

    // No light component/group payload means this entity is not an authored
    // runtime light source for export.
    Vec::new()
}

fn has_light_group_component(xml: &CryXml, entity: &starbreaker_cryxml::CryXmlNode) -> bool {
    for child in xml.node_children(entity) {
        if xml.node_tag(child) == "EntityComponentLightGroup" {
            return true;
        }
        if xml.node_tag(child) == "PropertiesDataCore"
            && xml
                .node_children(child)
                .any(|component| xml.node_tag(component) == "EntityComponentLightGroup")
        {
            return true;
        }
    }
    false
}

/// Find PropertiesDataCore > EntityComponentLight in a CryXML entity.
fn find_entity_component_light<'a>(
    xml: &'a CryXml,
    entity: &'a starbreaker_cryxml::CryXmlNode,
) -> Option<&'a starbreaker_cryxml::CryXmlNode> {
    for child in xml.node_children(entity) {
        if xml.node_tag(child) != "PropertiesDataCore" {
            continue;
        }
        for prop in xml.node_children(child) {
            if xml.node_tag(prop) == "EntityComponentLight" {
                return Some(prop);
            }
        }
    }
    None
}

/// Parse a LightGroup entity with baked-in lights.
fn parse_light_group(
    xml: &CryXml,
    entity: &starbreaker_cryxml::CryXmlNode,
    base_name: &str,
    base_pos: &[f64; 3],
    base_rot: &[f64; 4],
    base_scale: &[f64; 3],
) -> Vec<LightInfo> {
    let mut lights = Vec::new();

    // EntityComponentLightGroup > BakedInLights > Light[]
    // Also check direct children (PropertiesDataCore > EntityComponentLightGroup)
    for child in xml.node_children(entity) {
        let tag = xml.node_tag(child);
        let lg_node = if tag == "EntityComponentLightGroup" {
            child
        } else if tag == "PropertiesDataCore" {
            // Sometimes nested under PropertiesDataCore
            match xml
                .node_children(child)
                .find(|c| xml.node_tag(c) == "EntityComponentLightGroup")
            {
                Some(n) => n,
                None => continue,
            }
        } else {
            continue;
        };

        for baked in xml.node_children(lg_node) {
            if xml.node_tag(baked) != "BakedInLights" {
                continue;
            }
            let mut idx = 0;
            for light_node in xml.node_children(baked) {
                if xml.node_tag(light_node) != "Light" {
                    continue;
                }
                let light_name = format!("{base_name}-{idx:03}");

                // Each baked-in Light node has a RelativeXForm child with
                // per-light translation/rotation offsets relative to the group.
                let (rel_translation, rel_rotation, rel_scale) =
                    extract_relative_xform(xml, light_node);
                let rel_translation_scaled = [
                    rel_translation[0] * base_scale[0] * rel_scale[0],
                    rel_translation[1] * base_scale[1] * rel_scale[1],
                    rel_translation[2] * base_scale[2] * rel_scale[2],
                ];
                let rel_translation_world =
                    quat_rotate_vec(base_rot, &rel_translation_scaled);

                // Combine group position with per-light offset
                let light_pos = [
                    base_pos[0] + rel_translation_world[0],
                    base_pos[1] + rel_translation_world[1],
                    base_pos[2] + rel_translation_world[2],
                ];
                let light_rot = quat_mul(base_rot, &rel_rotation);

                // Each Light node has its own EntityComponentLight child
                for lc_child in xml.node_children(light_node) {
                    if xml.node_tag(lc_child) == "EntityComponentLight" {
                        if let Some(mut light) = build_light_info_from_component(
                            xml,
                            lc_child,
                            &light_name,
                            &light_pos,
                            &light_rot,
                        ) {
                            light.geom_link_brush_id = geom_link::brush_id(xml, light_node);
                            // Kept unless the instance switches the box off; the
                            // resolver decides on the class-merged flag.
                            let group = light_clip_box::GroupFrame {
                                position: base_pos,
                                rotation: base_rot,
                                scale: base_scale,
                            };
                            light.clip_box = light_clip_box::parse(xml, light_node, &group, &light_pos, &light_rot)
                                .filter(|_| {
                                    light.source_component.as_ref().and_then(light_clip_box::use_clip_box) != Some(false)
                                });
                            lights.push(light);
                        }
                        break;
                    }
                }
                idx += 1;
            }
        }
    }

    let helper = xml.node_children(entity)
        .filter(|node| xml.node_tag(node) == "PropertiesDataCore")
        .chain(std::iter::once(entity))
        .flat_map(|node| xml.node_children(node))
        .filter(|node| xml.node_tag(node) == "EntityComponentLightGroup")
        .flat_map(|node| xml.node_attributes(node))
        .find(|(key, value)| *key == "helper" && !value.is_empty())
        .map(|(_, value)| value.to_owned());
    let item_port = xml.node_children(entity)
        .find(|node| xml.node_tag(node) == "TileAttachmentParams")
        .and_then(|node| xml.node_attributes(node).find(|(key, _)| *key == "ItemPortName"))
        .map(|(_, value)| value.to_owned());
    let attachment_point = item_port
        .as_deref()
        .and_then(|value| value.rsplit_once('['))
        .and_then(|(_, value)| value.strip_suffix(']'))
        .map(str::to_owned);
    for light in &mut lights {
        light.attachment = Some(crate::types::LightAttachment {
            group: base_name.to_owned(), helper: helper.clone(),
            attachment_point: attachment_point.clone(),
            item_port: item_port.clone(),
            group_position: Some(*base_pos),
            port_position: None,
        });
    }
    lights
}

#[cfg(test)]
mod light_regressions {
    #[test]
    fn entity_with_light_and_geometry_preserves_both() {
        let bytes = crate::test_xml::encode(r#"<Entities><Entity EntityClass="SyntheticProp" Name="mixed"><PropertiesDataCore><EntityGeometryResource><Geometry><Geometry><Geometry path="objects/synthetic.cgf"/></Geometry></Geometry></EntityGeometryResource><EntityComponentLight lightType="Omni"><defaultState intensity="0.25"/><sizeParams lightRadius="3"/></EntityComponentLight></PropertiesDataCore></Entity></Entities>"#);
        let xml = starbreaker_cryxml::from_bytes(&bytes).unwrap();
        let (meshes, lights) = super::extract_cryxml_entities(&xml);
        assert_eq!(lights.len(), 1);
        assert_eq!(meshes.len(), 1);
        assert_eq!(meshes[0].cgf_path, "objects/synthetic.cgf");
    }

    #[test]
    fn empty_light_group_does_not_invent_energy() {
        let bytes = crate::test_xml::encode(r#"<Entities><Entity EntityClass="LightGroup" Name="synthetic"><EntityComponentLightGroup><BakedInLights/></EntityComponentLightGroup></Entity></Entities>"#);
        let xml = starbreaker_cryxml::from_bytes(&bytes).unwrap();
        assert!(super::extract_cryxml_entities(&xml).1.is_empty());
    }

    #[test]
    fn component_driven_light_group_item_is_not_dropped() {
        let bytes = crate::test_xml::encode(r#"<Entities><Entity EntityClass="LightGroupItem" Name="synthetic"><EntityComponentLightGroup><BakedInLights><Light><EntityComponentLight lightType="Omni" useTemperature="0"><defaultState intensity="0.125" temperature="5000" lightStyle="3"><color r="0.5" g="0.25" b="0.75"/></defaultState><sizeParams lightRadius="7"/></EntityComponentLight></Light></BakedInLights></EntityComponentLightGroup></Entity></Entities>"#);
        let xml = starbreaker_cryxml::from_bytes(&bytes).unwrap();
        let lights = super::extract_cryxml_entities(&xml).1;
        assert_eq!(lights.len(), 1);
        assert_eq!(lights[0].color, Some([0.5, 0.25, 0.75]));
        assert_eq!(lights[0].radius_m, Some(7.0));
        assert_eq!(lights[0].states["defaultState"].light_style, Some(3));
    }

    /// Baked lights with a clip box: on, switched off, and not authored (left to
    /// the class-merged flag in the resolver). Synthetic values.
    #[test]
    fn baked_light_keeps_its_clip_box_unless_the_instance_switches_it_off() {
        let light = |flag: &str| {
            format!(
                r#"<Light><EntityComponentLight lightType="SoftOmni"><defaultState intensity="0.2"/><sizeParams lightRadius="9" bulbRadius="1"/>{flag}</EntityComponentLight><RelativeXForm translation="1,2,3"/><RelativeClipBounds col0="5,0,0" col1="0,6,0" col2="0,0,7" col3="-1,-1,-1"/><ClipFadeAABB min="0.1,0.1,0.2" max="0.9,0.9,0.5"/></Light>"#
            )
        };
        let bytes = crate::test_xml::encode(&format!(
            r#"<Entities><Entity EntityClass="LightGroup" Name="g" Pos="10,0,0"><EntityComponentLightGroup><BakedInLights>{}{}{}</BakedInLights></EntityComponentLightGroup></Entity></Entities>"#,
            light(r#"<clipBoxParams useClipBox="1" autoDetectClipBox="0"/>"#),
            light(r#"<clipBoxParams useClipBox="0" autoDetectClipBox="0"/>"#),
            light(""),
        ));
        let xml = starbreaker_cryxml::from_bytes(&bytes).unwrap();
        let lights = super::extract_cryxml_entities(&xml).1;
        assert_eq!(lights.len(), 3);
        let on = lights[0].clip_box.expect("useClipBox = 1 keeps the box");
        // Corner (-1, -1, -1) in the group frame, light at (1, 2, 3) in it.
        assert_eq!(on.origin, [-2.0, -3.0, -4.0]);
        assert_eq!(on.fade_max, [0.9, 0.9, 0.5]);
        assert_eq!(lights[1].clip_box, None, "useClipBox = 0");
        assert!(lights[2].clip_box.is_some(), "not authored: the resolver decides");
    }
}

#[cfg(test)]
mod entity_palette_regressions {
    /// A `.soc` CryXML entity sets its tint palette on `<RenderProxy Palette=..>`
    /// (e.g. a hangar ship-elevator `LoadingPlatform`). It must reach the mesh
    /// like a brush's per-object palette does (WOR-1359).
    #[test]
    fn entity_render_proxy_palette_is_the_mesh_tint_palette() {
        let bytes = crate::test_xml::encode(r#"<Entities><Entity EntityClass="SyntheticPlatform" Name="pad"><PropertiesDataCore><EntityGeometryResource><Geometry><Geometry><Geometry path="objects/synthetic_pad.cga"/></Geometry></Geometry></EntityGeometryResource></PropertiesDataCore><RenderProxy AllowBakedRendering="1" Palette="Libs/Foundry/Records/TintPalettes/Synthetic/synthetic_palette"/></Entity><Entity EntityClass="SyntheticProp" Name="plain"><PropertiesDataCore><EntityGeometryResource><Geometry><Geometry><Geometry path="objects/synthetic_prop.cgf"/></Geometry></Geometry></EntityGeometryResource></PropertiesDataCore><RenderProxy AllowBakedRendering="1" Palette=""/></Entity></Entities>"#);
        let xml = starbreaker_cryxml::from_bytes(&bytes).unwrap();
        let (meshes, _) = super::extract_cryxml_entities(&xml);
        assert_eq!(meshes.len(), 2);
        assert_eq!(
            meshes[0].tint_palette_name.as_deref(),
            Some("Libs/Foundry/Records/TintPalettes/Synthetic/synthetic_palette")
        );
        assert_eq!(meshes[1].tint_palette_name, None, "an empty Palette is no override");
    }
}

/// Build a LightInfo from an EntityComponentLight CryXML node.
///
/// Expected structure:
/// ```xml
/// <EntityComponentLight lightType="..." useTemperature="..." affectGI="...">
///   <sizeParams lightRadius="..." bulbRadius="..." planeWidth="..." planeHeight="..."/>
///   <defaultState intensity="..." temperature="..."><color r="..." g="..." b="..."/></defaultState>
///   <shadowParams shadowCasting="..." maxShadowCastDist="..."/>
///   <fadeParams minDistance="..." minFade="..." maxDistance="..." maxFade="..."/>
///   <miscParams glowMultiplier="..." attenuationTweak="..." planeSoftness="..." specularMultiplier="..."/>
/// </EntityComponentLight>
/// ```
fn build_light_info_from_component(
    xml: &CryXml,
    component: &starbreaker_cryxml::CryXmlNode,
    name: &str,
    pos: &[f64; 3],
    rot: &[f64; 4],
) -> Option<LightInfo> {
    let source = light_component::LightComponent::from_xml(xml, component);
    Some(build_light_info_from_fields(&source, name, pos, rot))
}

fn build_light_info_from_fields(
    source: &light_component::LightComponent,
    name: &str,
    pos: &[f64; 3],
    rot: &[f64; 4],
) -> LightInfo {
    let use_temperature = source.boolean("useTemperature");
    let light_type = source.attr("lightType").map(str::to_owned);
    let semantic_light_kind =
        semantic_light_kind_for_light(light_type.as_deref().unwrap_or(""), None, None);
    let glow_multiplier = source.float("miscParams.glowMultiplier");
    // Non-ambient lights do not use the glow multiplier in the compatibility proxy.
    let proxy = |raw: Option<f32>| {
        raw.and_then(|raw| {
            if semantic_light_kind.eq_ignore_ascii_case("ambient_proxy") {
                glow_multiplier.map(|glow| {
                    authored_light_intensity_to_candela_semantic(raw, semantic_light_kind, glow)
                })
            } else {
                Some(authored_light_intensity_to_candela(raw))
            }
        })
    };
    let mut states = std::collections::BTreeMap::new();
    for tag in [
        "offState",
        "defaultState",
        "auxiliaryState",
        "emergencyState",
        "cinematicState",
    ] {
        if !source.nodes.contains(&format!("{tag}.")) {
            continue;
        }
        let intensity_raw = source.float(&format!("{tag}.intensity"));
        let temperature = source.float(&format!("{tag}.temperature"));
        let color =
            match ["r", "g", "b"].map(|channel| source.float(&format!("{tag}.color.{channel}"))) {
                [Some(r), Some(g), Some(b)] => Some([r, g, b]),
                _ => None,
            };
        states.insert(
            tag.to_owned(),
            LightStateInfo {
                intensity_candela_proxy_model: crate::types::light_proxy_model(),
                intensity_raw,
                intensity_unit: "cryengine_authored_intensity".to_owned(),
                intensity_cd: proxy(intensity_raw),
                intensity_candela_proxy: proxy(intensity_raw),
                temperature,
                use_temperature,
                color,
                light_style: source
                    .attr(&format!("{tag}.lightStyle"))
                    .and_then(|v| v.parse().ok()),
                preset_tag: source.attr(&format!("{tag}.presetTag")).map(str::to_owned),
            },
        );
    }
    // Class states participate after merging. Explicit zero always wins.
    let active_state_name = if states.contains_key("defaultState") {
        "defaultState"
    } else {
        ["auxiliaryState", "emergencyState", "cinematicState"]
            .into_iter()
            .find(|tag| {
                states
                    .get(*tag)
                    .is_some_and(|s| s.intensity_raw.is_some_and(|v| v > 0.0))
            })
            .unwrap_or("")
    };
    let active = states.get(active_state_name);
    let intensity_raw = active.and_then(|s| s.intensity_raw);
    let temperature = active.and_then(|s| s.temperature);
    let color = match (use_temperature, temperature) {
        (Some(true), Some(temperature)) => Some(temperature_rgb(temperature)),
        _ => active.and_then(|s| s.color),
    };
    let radius = source.float("sizeParams.lightRadius");
    let projector_texture = source
        .attr("projectorParams.texture")
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let (inner_angle, outer_angle) = match source.float("projectorParams.FOV") {
        Some(fov) if light_type.as_deref() == Some("Projector") && fov > 0.0 => {
            (Some(fov * 0.5 * 0.8), Some(fov * 0.5))
        }
        _ => (None, None),
    };
    let candela = proxy(intensity_raw);
    LightInfo {
        source_component: Some(source.clone()),
        bulb_radius_m: source
            .float("sizeParams.bulbRadius")
            .unwrap_or_else(crate::types::default_bulb_radius),
        plane_width_m: source.float("sizeParams.planeWidth"),
        plane_height_m: source.float("sizeParams.planeHeight"),
        shadow_casting: source.boolean("shadowParams.shadowCasting"),
        max_shadow_cast_distance_m: source.float("shadowParams.maxShadowCastDist"),
        affects_this_area_only: source.boolean("affectsThisAreaOnly"),
        affects_objects: source.boolean("affectsObjects"),
        affects_fog: source.boolean("affectsFog"),
        affect_gi:light_fields::affect_gi(
            source.attr("affectGI"),
            source.boolean("affectsObjects"),
        ),
        affect_gi_mode: source.attr("affectGI").map(str::to_owned),
        attenuation_tweak: source
            .float("miscParams.attenuationTweak")
            .unwrap_or_else(crate::types::light_unit_multiplier),
        plane_softness: source.float("miscParams.planeSoftness"),
        fade_min_distance_m: source.float("fadeParams.minDistance"),
        fade_max_distance_m: source.float("fadeParams.maxDistance"),
        fade_min_fade_m: source.float("fadeParams.minFade"),
        fade_max_fade_m: source.float("fadeParams.maxFade"),
        importance: source.attr("importance").and_then(|s| s.parse().ok()),
        importance_name: source
            .attr("importance")
            .filter(|s| s.parse::<i32>().is_err())
            .map(str::to_owned),
        glow_multiplier,
        link_ignores_color: source.boolean("miscParams.linkIgnoresColor"),
        specular_multiplier: source.float("miscParams.specularMultiplier"),
        intensity_candela_proxy_model: crate::types::light_proxy_model(),
        attachment: None,
        light_style: active.and_then(|s| s.light_style),
        name: name.to_owned(),
        position: *pos,
        transform_basis: "cryengine_z_up".to_owned(),
        rotation: *rot,
        direction_sc: quat_rotate_vec(rot, &[1.0, 0.0, 0.0]),
        color,
        semantic_light_kind: semantic_light_kind_for_light(
            light_type.as_deref().unwrap_or(""),
            inner_angle,
            outer_angle,
        )
        .to_owned(),
        light_type,
        intensity_raw,
        intensity_unit: "cryengine_authored_intensity".to_owned(),
        intensity_candela_proxy: candela,
        intensity: candela,
        radius,
        radius_m: radius,
        inner_angle,
        outer_angle,
        projector_texture,
        active_state: active_state_name.to_owned(),
        states,
        geom_link_brush_key: None,
        geom_link_brush_id: None,
        clip_box: None,
    }
}

fn semantic_light_kind_for_light(
    light_type: &str,
    inner_angle: Option<f32>,
    outer_angle: Option<f32>,
) -> &'static str {
    match light_type.to_ascii_lowercase().as_str() {
        "directional" | "sun" => "sun",
        "planar" | "area" => "area",
        "projector" | "spot" => "spot",
        "ambient" => "ambient_proxy",
        "omni" | "softomni" | "point" => "point",
        _ if inner_angle.unwrap_or(0.0) > 0.0 || outer_angle.unwrap_or(0.0) > 0.0 => "spot",
        _ => "point",
    }
}

/// The colour of a light state with `useTemperature`: its temperature in
/// Kelvin, clamped to 1000..40000, as linear RGB ([`kelvin_to_rgb`]).
pub(crate) fn temperature_rgb(kelvin: f32) -> [f32; 3] {
    kelvin_to_rgb(kelvin.clamp(1000.0, 40000.0))
}

/// Convert color temperature in Kelvin to linear sRGB [r, g, b] (0-1).
/// Uses Tanner Helland's algorithm (fast approximation).
fn kelvin_to_rgb(kelvin: f32) -> [f32; 3] {
    let temp = kelvin / 100.0;
    let r = if temp <= 66.0 {
        1.0
    } else {
        let x = temp - 60.0;
        (329.698727446 * x.powf(-0.1332047592) / 255.0).clamp(0.0, 1.0)
    };
    let g = if temp <= 66.0 {
        let x = temp;
        (99.4708025861 * x.ln() - 161.1195681661).clamp(0.0, 255.0) / 255.0
    } else {
        let x = temp - 60.0;
        (288.1221695283 * x.powf(-0.0755148492) / 255.0).clamp(0.0, 1.0)
    };
    let b = if temp >= 66.0 {
        1.0
    } else if temp <= 19.0 {
        0.0
    } else {
        let x = temp - 10.0;
        (138.5177312231 * x.ln() - 305.0447927307).clamp(0.0, 255.0) / 255.0
    };
    [r, g, b]
}

/// Extract translation and rotation from a baked-in Light node's RelativeXForm child.
/// Returns `([tx,ty,tz], [qw,qx,qy,qz], [sx,sy,sz])` — identity if absent.
fn extract_relative_xform(
    xml: &CryXml,
    light_node: &starbreaker_cryxml::CryXmlNode,
) -> ([f64; 3], [f64; 4], [f64; 3]) {
    for child in xml.node_children(light_node) {
        if xml.node_tag(child) != "RelativeXForm" {
            continue;
        }
        let attrs: HashMap<&str, &str> = xml.node_attributes(child).collect();
        let translation = parse_csv_f64(attrs.get("translation").copied().unwrap_or("0,0,0"));
        let rotation = parse_csv_f64(attrs.get("rotation").copied().unwrap_or("1,0,0,0"));
        let scale = parse_csv_f64(attrs.get("scale").copied().unwrap_or("1,1,1"));
        return (
            [
                translation.first().copied().unwrap_or(0.0),
                translation.get(1).copied().unwrap_or(0.0),
                translation.get(2).copied().unwrap_or(0.0),
            ],
            [
                rotation.first().copied().unwrap_or(1.0),
                rotation.get(1).copied().unwrap_or(0.0),
                rotation.get(2).copied().unwrap_or(0.0),
                rotation.get(3).copied().unwrap_or(0.0),
            ],
            [
                scale.first().copied().unwrap_or(1.0),
                scale.get(1).copied().unwrap_or(1.0),
                scale.get(2).copied().unwrap_or(1.0),
            ],
        );
    }
    ([0.0; 3], [1.0, 0.0, 0.0, 0.0], [1.0; 3])
}

// ── Math helpers ────────────────────────────────────────────────────────────

/// Multiply two quaternions [w, x, y, z].
fn quat_mul(a: &[f64; 4], b: &[f64; 4]) -> [f64; 4] {
    let (aw, ax, ay, az) = (a[0], a[1], a[2], a[3]);
    let (bw, bx, by, bz) = (b[0], b[1], b[2], b[3]);
    [
        aw * bw - ax * bx - ay * by - az * bz,
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
    ]
}

fn quat_rotate_vec(rotation: &[f64; 4], vector: &[f64; 3]) -> [f64; 3] {
    let quat = glam::DQuat::from_xyzw(rotation[1], rotation[2], rotation[3], rotation[0]);
    let rotated = quat * glam::DVec3::new(vector[0], vector[1], vector[2]);
    [rotated.x, rotated.y, rotated.z]
}

fn parse_csv_f64(s: &str) -> Vec<f64> {
    s.split(',')
        .filter_map(|v| v.trim().parse::<f64>().ok())
        .collect()
}

/// Build a 4×4 column-major transform from position `[x,y,z]`, quaternion `[w,x,y,z]`, and scale `[x,y,z]`.
fn pos_rot_scale_to_4x4(pos: &[f64], rot: &[f64], scale: &[f64]) -> [[f32; 4]; 4] {
    let w = rot.first().copied().unwrap_or(1.0) as f32;
    let x = rot.get(1).copied().unwrap_or(0.0) as f32;
    let y = rot.get(2).copied().unwrap_or(0.0) as f32;
    let z = rot.get(3).copied().unwrap_or(0.0) as f32;
    let tx = pos.first().copied().unwrap_or(0.0) as f32;
    let ty = pos.get(1).copied().unwrap_or(0.0) as f32;
    let tz = pos.get(2).copied().unwrap_or(0.0) as f32;
    let sx = scale.first().copied().unwrap_or(1.0) as f32;
    let sy = scale.get(1).copied().unwrap_or(1.0) as f32;
    let sz = scale.get(2).copied().unwrap_or(1.0) as f32;

    let m = glam::Mat4::from_scale_rotation_translation(
        glam::Vec3::new(sx, sy, sz),
        glam::Quat::from_xyzw(x, y, z, w),
        glam::Vec3::new(tx, ty, tz),
    );
    m.to_cols_array_2d()
}


/// Build a 4×4 container transform from position offset and Ang3 rotation (degrees).
pub fn build_container_transform(pos: [f32; 3], rot_deg: [f32; 3]) -> [[f32; 4]; 4] {
    let px = rot_deg[0].to_radians();
    let py = rot_deg[1].to_radians();
    let pz = rot_deg[2].to_radians();
    let (sx, cx) = px.sin_cos();
    let (sy, cy) = py.sin_cos();
    let (sz, cz) = pz.sin_cos();

    // CryEngine Euler rotation order: Z * Y * X (yaw * pitch * roll)
    [
        [cy * cz, cy * sz, -sy, 0.0],
        [sx * sy * cz - cx * sz, sx * sy * sz + cx * cz, sx * cy, 0.0],
        [cx * sy * cz + sx * sz, cx * sy * sz - sx * cz, cx * cy, 0.0],
        [pos[0], pos[1], pos[2], 1.0],
    ]
}

#[cfg(test)]
mod tests {
    use crate::included_objects::{IncludedObject, IncludedObjects};
    use crate::types::InteriorMesh;
    use starbreaker_datacore::query::value::Value;

    use super::{
        build_container_transform, collect_object_container_refs,
        extract_item_port_meshes_from_text_xml, filter_item_port_meshes_to_editor_bounds,
        is_nonzero_guid, load_interior_from_socpak, normalize_item_port_entity_name,
        parse_child_socpak_refs_from_text_xml, parse_container_ref, quat_mul, quat_rotate_vec,
        semantic_light_kind_for_light, split_socpak_internal_path,
    };

    #[test]
    fn is_nonzero_guid_rejects_empty_null_and_zero() {
        assert!(is_nonzero_guid("a2c5fae4-f018-4d05-8ab7-e4f17a4d8ae4"));
        assert!(!is_nonzero_guid(""));
        assert!(!is_nonzero_guid("null"));
        assert!(!is_nonzero_guid("NULL"));
        assert!(!is_nonzero_guid("00000000-0000-0000-0000-000000000000"));
    }

    /// Real-P4K regression: the Carrack elevator transit panels author their
    /// display canvas inline on `EntityComponentUIBuildingBlocks`, which
    /// OVERRIDES the entity class default. The in-lift interior screen
    /// (`anvl_crk_lift_screen.cgf`) must capture `OLD_TransitUIPanelInterior_ANVL`
    /// (`4a8bbd52-…`) as its per-instance `ui_canvas_guid`. Skips when
    /// `SC_DATA_P4K` is not available (hosted CI).
    #[test]
    fn transit_panel_entity_captures_inline_ui_canvas_guid() {
        let Ok(p4k_path) = std::env::var("SC_DATA_P4K") else {
            eprintln!("SC_DATA_P4K not set; skipping transit-panel canvas test");
            return;
        };
        let Ok(p4k) = starbreaker_p4k::MappedP4k::open(std::path::Path::new(&p4k_path)) else {
            eprintln!("SC_DATA_P4K set but Data.p4k could not be opened; skipping");
            return;
        };
        let identity = glam::Mat4::IDENTITY.to_cols_array_2d();
        let payload = load_interior_from_socpak(
            &p4k,
            "Data\\ObjectContainers\\Ships\\ANVL\\Carrack\\elevators.socpak",
            identity,
            identity,
            &[],
        )
        .expect("elevators.socpak should load");
        let screen = payload
            .meshes
            .iter()
            .find(|m| m.cgf_path.to_lowercase().contains("anvl_crk_lift_screen"))
            .expect("lift screen entity mesh should be present in elevators.socpak");
        assert_eq!(
            screen.ui_canvas_guid.as_deref(),
            Some("4a8bbd52-234f-4888-87fe-e157ec147ee5"),
            "lift screen should capture the inline OLD_TransitUIPanelInterior_ANVL canvas override"
        );
    }

    #[test]
    fn parse_transit_destinations_reads_text_xml_entities() {
        // Synthetic fixture mirroring the metadata sidecar shape (values arbitrary).
        let xml = r#"
            <SCTransitDestination>
              <Entity nameIdentifier="@ui_interactor_test_floor_a" enabled="true"
                      PivotRelativePos="1.5,-2.25,3.0" Radius="16" CryGUID="0">
                <Tags />
              </Entity>
              <Entity nameIdentifier="@ui_interactor_test_floor_b" enabled="true"
                      PivotRelativePos="-4.0,5.5,-6.75" Radius="20" CryGUID="1" />
              <Entity nameIdentifier="@ui_interactor_test_disabled" enabled="false"
                      PivotRelativePos="0,0,0" Radius="16" CryGUID="2" />
            </SCTransitDestination>
        "#;
        let destinations = super::parse_transit_destinations(xml.as_bytes());
        assert_eq!(destinations.len(), 2, "disabled destination must be skipped");
        assert_eq!(destinations[0].name_identifier, "@ui_interactor_test_floor_a");
        assert_eq!(destinations[0].position, [1.5, -2.25, 3.0]);
        assert_eq!(destinations[0].radius, 16.0);
        assert_eq!(destinations[1].name_identifier, "@ui_interactor_test_floor_b");
        assert_eq!(destinations[1].radius, 20.0);
    }

    #[test]
    fn associate_transit_locations_picks_nearest_destination_within_radius() {
        let mesh = |canvas: Option<&str>, x: f32, y: f32, z: f32| InteriorMesh {
            cgf_path: "test.cgf".into(),
            material_path: None,
            transform: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [x, y, z, 1.0],
            ],
            entity_class_guid: None,
            entity_class_name: None,
            tint_palette_name: None,
            ui_canvas_guid: canvas.map(str::to_string),
            ui_location_loc_key: None,
            entity: Default::default(),
            brush_key: None,
        };
        let destinations = vec![
            super::TransitDestination {
                name_identifier: "@floor_a".into(),
                position: [0.0, 0.0, 0.0],
                radius: 10.0,
            },
            super::TransitDestination {
                name_identifier: "@floor_b".into(),
                position: [0.0, 8.0, 0.0],
                radius: 10.0,
            },
        ];
        let mut meshes = vec![
            mesh(Some("canvas-a"), 0.0, 1.0, 0.0),  // nearest floor_a
            mesh(Some("canvas-b"), 0.0, 7.0, 0.0),  // nearest floor_b
            mesh(Some("canvas-c"), 0.0, 50.0, 0.0), // outside every radius
            mesh(None, 0.0, 1.0, 0.0),              // no canvas → never associated
        ];
        super::associate_transit_locations(&mut meshes, &destinations);
        assert_eq!(meshes[0].ui_location_loc_key.as_deref(), Some("@floor_a"));
        assert_eq!(meshes[1].ui_location_loc_key.as_deref(), Some("@floor_b"));
        assert_eq!(meshes[2].ui_location_loc_key, None, "beyond radius stays unassociated");
        assert_eq!(meshes[3].ui_location_loc_key, None, "non-canvas mesh stays unassociated");
    }

    /// Real-P4K regression: the Carrack middle section authors its floors in
    /// `middle/metadata/sctransitdestination.xml`; every canvas-bearing
    /// lift-call screen must resolve its floor loc key spatially — including
    /// one on the sub deck (`@ui_interactor_carrack_garage`, the localized
    /// "Sub Deck" heading the in-game console shows). Skips without SC_DATA_P4K.
    #[test]
    fn carrack_middle_lift_screens_resolve_transit_floor_loc_keys() {
        let Ok(p4k_path) = std::env::var("SC_DATA_P4K") else {
            eprintln!("SC_DATA_P4K not set; skipping transit-floor association test");
            return;
        };
        let Ok(p4k) = starbreaker_p4k::MappedP4k::open(std::path::Path::new(&p4k_path)) else {
            eprintln!("SC_DATA_P4K set but Data.p4k could not be opened; skipping");
            return;
        };
        let identity = glam::Mat4::IDENTITY.to_cols_array_2d();
        let payload = load_interior_from_socpak(
            &p4k,
            "Data\\ObjectContainers\\Ships\\ANVL\\Carrack\\middle.socpak",
            identity,
            identity,
            &[],
        )
        .expect("middle.socpak should load");
        let keys: std::collections::BTreeSet<String> = payload
            .meshes
            .iter()
            .filter(|m| m.cgf_path.to_lowercase().contains("screen_liftcall"))
            .filter_map(|m| m.ui_location_loc_key.clone())
            .collect();
        assert!(
            keys.contains("@ui_interactor_carrack_garage"),
            "a middle-section lift screen serves the sub deck (garage); got {keys:?}"
        );
        assert!(
            keys.contains("@ui_interactor_carrack_crew_deck")
                && keys.contains("@ui_interactor_carrack_technical"),
            "middle-section lift screens cover crew deck + technical; got {keys:?}"
        );
    }

    #[test]
    fn split_socpak_internal_path_isolates_archive_and_inner_entry() {
        // CIG authors pak-internal brush geometry with a doubled separator at the
        // `.socpak` mount point.
        let p4k_path = crate::pipeline::datacore_path_to_p4k(
            "ObjectContainers/PU/loc/mod/common/hangar/hightech_a/hangar_xltop_001//Brush/designer_40.cgfm",
        );
        let (socpak, inner) = split_socpak_internal_path(&p4k_path).expect("should detect pak mount");
        assert_eq!(
            socpak,
            "Data\\ObjectContainers\\PU\\loc\\mod\\common\\hangar\\hightech_a\\hangar_xltop_001.socpak"
        );
        assert_eq!(inner, "hangar_xltop_001\\Brush\\designer_40.cgfm");

        // A normal (non-pak-mounted) path has no doubled separator.
        assert!(split_socpak_internal_path("Data\\objects\\buildingsets\\foo.cgf").is_none());
    }

    fn approx_eq3(left: [f64; 3], right: [f64; 3]) {
        for index in 0..3 {
            assert!(
                (left[index] - right[index]).abs() < 1e-9,
                "component {} mismatch: left={} right={}",
                index,
                left[index],
                right[index]
            );
        }
    }

    #[test]
    fn light_group_relative_translation_respects_group_rotation() {
        let half_turn = std::f64::consts::FRAC_1_SQRT_2;
        let base_rotation = [half_turn, 0.0, 0.0, half_turn];
        let rel_translation = [5.0, 0.0, 0.0];
        let rotated = quat_rotate_vec(&base_rotation, &rel_translation);

        approx_eq3(rotated, [0.0, 5.0, 0.0]);
    }

    #[test]
    fn light_group_relative_rotation_still_composes_after_translation_fix() {
        let half_turn = std::f64::consts::FRAC_1_SQRT_2;
        let base_rotation = [half_turn, 0.0, 0.0, half_turn];
        let rel_rotation = [half_turn, half_turn, 0.0, 0.0];

        let combined = quat_mul(&base_rotation, &rel_rotation);

        approx_eq3([combined[1], combined[2], combined[3]], [0.5, 0.5, 0.5]);
        assert!((combined[0] - 0.5).abs() < 1e-9);
    }

    #[test]
    fn semantic_light_kind_maps_planar_to_area() {
        assert_eq!(semantic_light_kind_for_light("Planar", None, None), "area");
    }

    #[test]
    fn semantic_light_kind_maps_unknown_angled_light_to_spot() {
        assert_eq!(semantic_light_kind_for_light("Unknown", Some(1.0), Some(2.0)), "spot");
    }

    #[test]
    fn authored_light_intensity_matches_max_script_scale() {
        assert_eq!(super::authored_light_intensity_to_candela(1.0), 1500.0);
        assert_eq!(super::authored_light_intensity_to_candela(2.5), 3750.0);
    }

    #[test]
    fn parse_container_ref_skips_blank_file_name() {
        let value = Value::Object {
            type_name: "SVehicleObjectContainerParams",
            fields: vec![("fileName", Value::String(""))],
            record_id: None,
        };
        assert!(parse_container_ref(&value).is_none());
    }

    #[test]
    fn collect_object_container_refs_includes_direct_object_container_component() {
        let vehicle_container = Value::Object {
            type_name: "SVehicleObjectContainerParams",
            fields: vec![
                ("fileName", Value::String("objectcontainers\\ships\\misc\\hull_c\\base_int_front_main.socpak")),
                ("boneName", Value::String("animated_front")),
            ],
            record_id: None,
        };

        let containers = collect_object_container_refs(
            &[vehicle_container],
            Some("ObjectContainers/Ships/MISC/Hull_C/base_int_back_main.socpak"),
        );

        assert_eq!(containers.len(), 2);
        assert_eq!(
            containers[0].file_name,
            "objectcontainers\\ships\\misc\\hull_c\\base_int_front_main.socpak"
        );
        assert_eq!(
            containers[1].file_name,
            "ObjectContainers/Ships/MISC/Hull_C/base_int_back_main.socpak"
        );
        assert_eq!(containers[1].bone_name, None);
        assert_eq!(containers[1].offset_position, [0.0, 0.0, 0.0]);
        assert_eq!(containers[1].offset_rotation, [0.0, 0.0, 0.0]);
    }

    #[test]
    fn included_objects_use_geometry_authored_materials() {
        let io = IncludedObjects {
            cgf_paths: vec!["objects/props/toolbox.cgf".to_string()],
            material_paths: vec!["materials/container_default".to_string()],
            tint_palette_paths: Vec::new(),
            projectors: Vec::new(),
            projector_refusals: Vec::new(),
            objects: vec![IncludedObject {
                cgf_index: 0,
                unknown2: 0,
                transform: [[0.0; 3]; 4],
                vector1: [0.0; 3],
                vector2: [0.0; 3],
                tint_palette_index: None,
            }],
        };

        let meshes = super::included_objects_to_meshes(&io, None);

        assert_eq!(meshes.len(), 1);
        assert_eq!(meshes[0].cgf_path, "objects/props/toolbox.cgf");
        assert_eq!(meshes[0].material_path, None);
    }

    #[test]
    fn ambient_proxy_intensity_applies_glow_and_proxy_factor() {
        let candela =
            super::authored_light_intensity_to_candela_semantic(10.0, "ambient_proxy", 0.2);
        assert_eq!(candela, 750.0);
    }

    #[test]
    fn normalize_item_port_entity_name_strips_port_prefix_and_instance_suffix() {
        assert_eq!(
            normalize_item_port_entity_name(
                "Port3_Door_RN_RoomConnector_Breachable_OpenReverse_Crew_Quarters[int_crew_quarter_a_SETUP]"
            ),
            Some("Door_RN_RoomConnector_Breachable_OpenReverse_Crew_Quarters".to_string())
        );
        assert_eq!(
            normalize_item_port_entity_name(
                "Port1_ControlPanel_Screen_DoorControl_Physical_Cutter_OpenNoneNone-005[int_crew_quarter_a_SETUP]"
            ),
            Some("ControlPanel_Screen_DoorControl_Physical_Cutter_OpenNoneNone".to_string())
        );
    }

    #[test]
    fn extract_item_port_meshes_from_text_xml_emits_named_entity_meshes() {
        let xml = r#"
            <ObjectContainer>
              <TileXmlEntry>
                <TileItemPortEntries>
                  <ItemPort
                    name="Port4_ControlPanel_Screen_DoorControl_Physical_Cutter_OpenLockLight-001[int_crew_quarter_a_SETUP]"
                    interactionOffset="6.5421228,-25.057394,3.61601"
                    rotation="1,0,0,0" />
                </TileItemPortEntries>
              </TileXmlEntry>
            </ObjectContainer>
        "#;

        let meshes = extract_item_port_meshes_from_text_xml(
            xml,
            glam::Mat4::IDENTITY.to_cols_array_2d(),
            None,
        );
        assert_eq!(meshes.len(), 1);
        assert_eq!(
            meshes[0].entity_class_name.as_deref(),
            Some("ControlPanel_Screen_DoorControl_Physical_Cutter_OpenLockLight")
        );
        assert_eq!(meshes[0].entity_class_guid, None);
        assert_eq!(meshes[0].cgf_path, "");
        assert!((meshes[0].transform[3][0] - 6.5421228).abs() < 1e-6);
        assert!((meshes[0].transform[3][1] + 25.057394).abs() < 1e-6);
        assert!((meshes[0].transform[3][2] - 3.61601).abs() < 1e-6);
    }

    #[test]
    fn extract_item_port_meshes_from_text_xml_localizes_against_current_container_transform() {
        let xml = r#"
            <ObjectContainer>
              <TileXmlEntry>
                <TileItemPortEntries>
                  <ItemPort
                    name="Port4_ControlPanel_Screen_DoorControl_Physical_Cutter_OpenLockLight-001[int_crew_quarter_a_SETUP]"
                    interactionOffset="6.5421228,-25.057394,3.61601"
                    rotation="1,0,0,0" />
                </TileItemPortEntries>
              </TileXmlEntry>
            </ObjectContainer>
        "#;

        let meshes = extract_item_port_meshes_from_text_xml(
            xml,
            build_container_transform([-3.875, -26.562, 3.625], [0.0, 0.0, 0.0]),
            None,
        );
        assert_eq!(meshes.len(), 1);
        assert!((meshes[0].transform[3][0] - 10.417123).abs() < 1e-6);
        assert!((meshes[0].transform[3][1] - 1.504606).abs() < 1e-6);
        assert!((meshes[0].transform[3][2] + 0.00899).abs() < 1e-6);
    }

    #[test]
    fn extract_item_port_meshes_from_text_xml_uses_reference_transform_for_linked_ports() {
        let xml = r#"
            <ObjectContainer>
              <TileXmlEntry>
                <TileItemPortEntries>
                  <ItemPort
                    name="Port0_ChipSet_LightControl_Crew_A[int_crew_quarter_a_SETUP]"
                    interactionOffset="7.625,-25.656252,3.6906581"
                    rotation="1,0,0,0"
                    resourceLinkToParent="1" />
                </TileItemPortEntries>
              </TileXmlEntry>
            </ObjectContainer>
        "#;

        let meshes = extract_item_port_meshes_from_text_xml(
            xml,
            build_container_transform([-3.875, -26.562, 3.625], [0.0, 0.0, 0.0]),
            Some(glam::Mat4::IDENTITY.to_cols_array_2d()),
        );
        assert_eq!(meshes.len(), 1);
        assert!((meshes[0].transform[3][0] - 7.625).abs() < 1e-6);
        assert!((meshes[0].transform[3][1] + 25.656252).abs() < 1e-6);
        assert!((meshes[0].transform[3][2] - 3.6906581).abs() < 1e-6);
    }

    #[test]
    fn extract_item_port_meshes_inherits_colocated_non_identity_rotation() {
        let xml = r#"
            <ObjectContainer>
              <TileXmlEntry>
                <TileItemPortEntries>
                  <ItemPort
                    name="Port1_ControlPanel_Screen_DoorControl_Physical_Clipper_OpenNoneLight[int_setup]"
                    interactionOffset="1.0,2.0,3.0"
                    rotation="0.9238795,0,0,0.3826834" />
                  <ItemPort
                    name="Port2_ControlPanel_Screen_DoorControl_9x16_Small-001[int_setup]"
                    interactionOffset="1.0,2.0,3.0"
                    rotation="1,0,0,0" />
                </TileItemPortEntries>
              </TileXmlEntry>
            </ObjectContainer>
        "#;

        let meshes = extract_item_port_meshes_from_text_xml(
            xml,
            glam::Mat4::IDENTITY.to_cols_array_2d(),
            None,
        );
        assert_eq!(meshes.len(), 2);

        let physical = meshes
            .iter()
            .find(|m| {
                m.entity_class_name
                    .as_deref()
                    .is_some_and(|name| name.contains("Physical"))
            })
            .expect("physical control panel mesh");
        let screen = meshes
            .iter()
            .find(|m| {
                m.entity_class_name
                    .as_deref()
                    .is_some_and(|name| name.contains("9x16_Small"))
            })
            .expect("screen mesh");

        assert!(super::same_rotation(physical.transform, screen.transform));
        assert!(super::same_position(
            super::item_port_translation(physical.transform),
            super::item_port_translation(screen.transform),
        ));
    }

    #[test]
    fn filter_item_port_meshes_to_editor_bounds_drops_out_of_bounds_ports() {
        let inside = InteriorMesh {
            cgf_path: String::new(),
            material_path: None,
            transform: glam::Mat4::from_translation(glam::Vec3::new(1.0, 2.0, 3.0))
                .to_cols_array_2d(),
            entity_class_guid: None,
            entity_class_name: Some("InsideControl".to_string()),
            tint_palette_name: None,
            ui_canvas_guid: None,
            ui_location_loc_key: None,
            entity: Default::default(),
            brush_key: None,
        };
        let outside = InteriorMesh {
            cgf_path: String::new(),
            material_path: None,
            transform: glam::Mat4::from_translation(glam::Vec3::new(1.0, 53.0, 3.0))
                .to_cols_array_2d(),
            entity_class_guid: None,
            entity_class_name: Some("OutsideControl".to_string()),
            tint_palette_name: None,
            ui_canvas_guid: None,
            ui_location_loc_key: None,
            entity: Default::default(),
            brush_key: None,
        };

        let filtered = filter_item_port_meshes_to_editor_bounds(
            vec![inside, outside],
            Some(([-5.0, -3.0, -5.0], [5.0, 6.0, 5.0])),
        );

        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].entity_class_name.as_deref(), Some("InsideControl"));
    }

    #[test]
    fn parse_child_socpak_refs_from_text_xml_reads_manifest_refs_and_quaternion_transforms() {
        let xml = r#"
            <ObjectContainer>
              <ChildObjectContainers>
                <Child
                  external="1"
                  name="Data/objectcontainers/pu/loc/mod/common/hangar/hightech_a/hangar_component_module_cargo_elevator_xl.socpak"
                  entityName="ObjectContainer_FreightElevator_XLTop-000"
                  class="ObjectContainer"
                  pos="-120,152,-112"
                  rot="-0.70710678,0,0,0.70710678" />
              </ChildObjectContainers>
            </ObjectContainer>
        "#;

        let refs = parse_child_socpak_refs_from_text_xml(xml);

        assert_eq!(refs.len(), 1);
        assert_eq!(
            refs[0].socpak_path,
            "Data/objectcontainers/pu/loc/mod/common/hangar/hightech_a/hangar_component_module_cargo_elevator_xl.socpak"
        );
        assert_eq!(refs[0].entity_name, "ObjectContainer_FreightElevator_XLTop-000");
        assert_eq!(refs[0].class_name, "ObjectContainer");
        assert_eq!(refs[0].local_transform[3], [-120.0, 152.0, -112.0, 1.0]);
        assert!((refs[0].local_transform[0][0]).abs() < 1e-5);
        assert!((refs[0].local_transform[1][1]).abs() < 1e-5);
        assert!((refs[0].local_transform[0][1] + 1.0).abs() < 1e-5);
        assert!((refs[0].local_transform[1][0] - 1.0).abs() < 1e-5);
    }

    #[test]
    fn manifest_children_keep_siblings_after_nested_child_lists() {
        let xml = r#"
            <ObjectContainer>
              <ChildObjectContainers>
                <Child external="1" name="first.socpak">
                  <ChildObjectContainers>
                    <Child external="1" name="nested.socpak" />
                  </ChildObjectContainers>
                </Child>
                <Child external="1" name="second.socpak" rot="0.70710678,0,0,0.70710678" />
              </ChildObjectContainers>
            </ObjectContainer>
        "#;
        let refs = parse_child_socpak_refs_from_text_xml(xml);
        let paths: Vec<_> = refs.iter().map(|child| child.socpak_path.as_str()).collect();
        assert_eq!(paths, ["first.socpak", "second.socpak"]);
        assert!((refs[1].local_transform[0][1] - 1.0).abs() < 1e-6);
    }
}

pub(crate) fn read_child_socpak_refs(
    p4k: &MappedP4k,
    socpak_path: &str,
) -> Result<Vec<ChildSocpakRef>, Error> {
    let p4k_path = normalize_socpak_path(socpak_path);
    let entry = p4k
        .entry_case_insensitive(&p4k_path)
        .ok_or_else(|| Error::MissingSocpak(p4k_path.clone()))?;
    let socpak_data = p4k
        .read(entry)
        .map_err(|e| Error::P4kRead(format!("{p4k_path}: {e}")))?;
    let inner = P4kArchive::from_bytes(&socpak_data)
        .map_err(|e| Error::P4kRead(format!("ZIP parse {p4k_path}: {e}")))?;

    let root_name = socpak_path
        .rsplit(&['/', '\\'])
        .next()
        .unwrap_or(socpak_path)
        .strip_suffix(".socpak")
        .unwrap_or(socpak_path)
        .to_ascii_lowercase();
    let root_xml_name = format!("{root_name}.xml");
    let Some(entry) = inner.entries().iter().find(|entry| {
        entry.name.replace('/', "\\").to_ascii_lowercase() == root_xml_name
    }) else {
        return Ok(Vec::new());
    };

    let data = inner
        .read(entry)
        .map_err(|e| Error::P4kRead(format!("{}: {e}", entry.name)))?;
    let Ok(text) = std::str::from_utf8(&data) else {
        return Ok(Vec::new());
    };
    Ok(parse_child_socpak_refs_from_text_xml(text))
}

fn parse_child_socpak_refs_from_text_xml(text: &str) -> Vec<ChildSocpakRef> {
    let mut reader = Reader::from_str(text);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut refs = Vec::new();
    let mut inside_children = false;
    let mut depth = 0;

    loop {
        let event = reader.read_event_into(&mut buf);
        let parent_depth = depth;
        if matches!(&event, Ok(Event::Start(_))) {
            depth += 1;
        }
        match event {
            Ok(Event::Start(e)) if parent_depth == 1 && e.name().as_ref() == "ChildObjectContainers" => {
                inside_children = true;
            }
            Ok(Event::End(e)) => {
                depth -= 1;
                if depth == 1 && e.name().as_ref() == "ChildObjectContainers" {
                    inside_children = false;
                }
            }
            Ok(Event::Start(e)) | Ok(Event::Empty(e))
                if inside_children && parent_depth == 2 && e.name().as_ref() == "Child" =>
            {
                let mut attrs = HashMap::new();
                for attr in e.attributes().flatten() {
                    let key = attr.key.as_ref().to_owned();
                    if let Ok(value) = attr.normalized_value(XmlVersion::Implicit1_0) {
                        attrs.insert(key, value.into_owned());
                    }
                }
                if attrs.get("external").map(String::as_str) != Some("1") {
                    buf.clear();
                    continue;
                }
                let Some(socpak_path) = attrs.get("name").cloned() else {
                    buf.clear();
                    continue;
                };
                let entity_name = attrs.get("entityName").cloned().unwrap_or_default();
                let class_name = attrs.get("class").cloned().unwrap_or_default();
                let pos = parse_csv_f64(attrs.get("pos").map(String::as_str).unwrap_or("0,0,0"));
                let rot = parse_csv_f64(attrs.get("rot").map(String::as_str).unwrap_or("1,0,0,0"));
                refs.push(ChildSocpakRef {
                    socpak_path,
                    entity_name,
                    class_name,
                    local_transform: pos_rot_scale_to_4x4(&pos, &rot, &[1.0, 1.0, 1.0]),
                });
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(e) => {
                log::warn!("failed to parse socpak child manifest XML: {e}");
                break;
            }
        }
        buf.clear();
    }

    refs
}

#[derive(Debug, Clone)]
pub(crate) struct ChildSocpakRef {
    pub socpak_path: String,
    pub entity_name: String,
    pub class_name: String,
    pub local_transform: [[f32; 4]; 4],
}

#[derive(Debug, Clone)]
pub(crate) struct SocpakTreeProgress {
    pub socpak_path: String,
    pub depth: usize,
    pub containers_loaded: usize,
    pub child_count: usize,
    pub mesh_count: usize,
    pub light_count: usize,
    pub stage: String,
}
