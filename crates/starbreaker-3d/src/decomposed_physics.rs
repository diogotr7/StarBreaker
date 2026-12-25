//! Decomposed mesh GLBs with the source's CryPhysics collision geometry (`ExportOptions::include_physics`).
//! [`attach_source_physics`] reads the `.cga` / `.cgf`'s `StatObjPhysics` chunk ([`crate::ivo::physics`]) and
//! [`attach_physics`] adds it to a written GLB. Physics keys index the source's full NMC; the GLB holds the
//! filtered NMC (helper nodes dropped by `filter_nmc_hierarchy`), so source nodes are aligned to glTF nodes by
//! order and name, and a dropped node that carries colliders (e.g. `$proxy_*`) is recreated as a transform-only
//! node, with any dropped ancestors, under its kept parent. Each node's records sit in its own frame (the frame of
//! its render vertices) as `extras.sc_physics`; a trimesh becomes an unreferenced glTF mesh named by index;
//! whole-object physics (`0xFFFF`) belongs to the object's single geometry node when it has exactly one (NMC
//! geometry type 0: 96 of 111 sampled `.cga` with whole-object physics, none also with per-node physics), so it
//! moves with that node (an animated door leaf); otherwise it sits on a `$physics_object` child of the first content
//! root whose matrix undoes that root's, so its frame is the object's. A record whose node name gives a collision
//! class ([`crate::physics_class`]) carries it as `class`. A CryXmlB character definition (`.cdf`) has no chunks:
//! [`attach_character_physics`] adds its attachments' physics in the same CDF placement frame as the
//! render part, with each record carrying its part file as `source`; its own `.cga` / `.cgf` model's nodes are the
//! GLB's kept nodes, so that model's colliders align to them as above. Contract: docs/decomposed-export-contract.md.
use crate::error::Error;
use crate::ivo::physics::{PhysicsEntry, PhysicsGeometry, read_physics};
use crate::nmc::{NmcNode, NodeMeshCombo};
use crate::pipeline::{bone_placement::BonePlacement, bone_world_transform, nmc_parents};
use crate::skeleton::Bone;
use serde_json::{Value, json};
use starbreaker_p4k::MappedP4k;

/// The GLB with the physics of `geometry_path` attached; unchanged when the source carries none.
pub(crate) fn attach_source_physics(
    p4k: &MappedP4k,
    geometry_path: &str,
    nmc: Option<&NodeMeshCombo>,
    bones: &[Bone],
    glb: Vec<u8>,
) -> Result<Vec<u8>, Error> {
    let mut read = |path: &str| -> Result<Option<Vec<u8>>, Error> {
        let Some(entry) = p4k.entry_case_insensitive(&crate::pipeline::datacore_path_to_p4k(path)) else { return Ok(None) };
        p4k.read(entry).map(Some).map_err(|e| Error::Other(format!("{path}: {e}")))
    };
    attach_physics_from(&mut read, geometry_path, nmc, bones, glb)
}

/// [`attach_source_physics`] over `read` (a DataCore-style path to the file's bytes, `None` when absent).
pub(crate) fn attach_physics_from(
    read: &mut dyn FnMut(&str) -> Result<Option<Vec<u8>>, Error>,
    geometry_path: &str,
    nmc: Option<&NodeMeshCombo>,
    bones: &[Bone],
    glb: Vec<u8>,
) -> Result<Vec<u8>, Error> {
    let Some(bytes) = read(geometry_path)? else { return Ok(glb) };
    if starbreaker_cryxml::is_cryxmlb(&bytes) {
        return attach_character_physics_from(read, geometry_path, &bytes, nmc, bones, glb);
    }
    match read_physics(&bytes).map_err(|e| Error::Other(format!("{geometry_path}: {e}")))? {
        Some(entries) if !entries.is_empty() => {
            let source = crate::nmc::parse_nmc_full(&bytes).map(|(nodes, _)| nodes);
            attach_physics(glb, &entries, source.as_deref(), nmc).map_err(|e| Error::Other(format!("{geometry_path}: {e}")))
        }
        _ => Ok(glb),
    }
}

/// A CryXmlB character definition (`.cdf`) holds no geometry of its own: its physics is that of its `.cga`/`.cgf` model
/// (when the model is one, not a `.chr`) and of the files its
/// attachments bind (`CA_BONE` `.cgf` / `.cga` parts carry `StatObjPhysics`). A part file the archive lacks adds
/// none, as its mesh adds no render geometry (`load_geometry_parts`). `kept` is the primary model's filtered NMC
/// the GLB was written with, so the model's colliders land on its render nodes.
fn attach_character_physics_from(
    read: &mut dyn FnMut(&str) -> Result<Option<Vec<u8>>, Error>,
    geometry_path: &str,
    bytes: &[u8],
    kept: Option<&NodeMeshCombo>,
    bones: &[Bone],
    glb: Vec<u8>,
) -> Result<Vec<u8>, Error> {
    let character = crate::pipeline::parse_character_definition(geometry_path, bytes)?;
    let mut parts = Vec::new();
    for (index, part) in character.parts.into_iter().enumerate() {
        let Some(part_bytes) = read(&part.path)? else { continue };
        let entries = read_physics(&part_bytes).map_err(|e| Error::Other(format!("{geometry_path}: {}: {e}", part.path)))?;
        if let Some(entries) = entries.filter(|e| !e.is_empty()) {
            let source = crate::nmc::parse_nmc_full(&part_bytes).map(|(nodes, _)| nodes);
            // The primary mesh is loaded directly. Only the merged parts are placed on bones.
            parts.push(AttachmentPhysics {
                path: part.path,
                bone: part.bone_name.filter(|_| index != 0),
                primary: index == 0,
                placement: part.placement,
                entries,
                source,
            });
        }
    }
    if parts.is_empty() {
        return Ok(glb);
    }
    attach_character_physics(glb, &parts, kept, bones).map_err(|e| Error::Other(format!("{geometry_path}: {e}")))
}

/// The physics of one character attachment's file.
struct AttachmentPhysics {
    /// The attachment's `Binding`; records carry it as `source`.
    path: String,
    /// The `BoneName` a `CA_BONE` attachment is rigidly bound to.
    bone: Option<String>,
    /// The CDF's own model, whose kept NMC nodes are the GLB's render nodes.
    primary: bool,
    placement: BonePlacement,
    entries: Vec<PhysicsEntry>,
    /// The part file's NMC (physics keys index it); only the primary model's kept nodes are in the GLB.
    source: Option<Vec<NmcNode>>,
}

/// Where a source's dropped NMC roots and its `$physics_object` hang.
#[derive(Clone, Copy)]
enum Anchor {
    /// The first content root, its matrix undone: the object's frame.
    Object,
    /// A glTF node whose frame is the source's (the attachment frame under the bone).
    Node(usize),
}

/// Add each attachment's records to a character's mesh-asset GLB. A bone-bound
/// part uses its CDF placement under the bone. An unbound part uses the object's frame.
fn attach_character_physics(
    glb: Vec<u8>,
    parts: &[AttachmentPhysics],
    kept: Option<&NodeMeshCombo>,
    bones: &[Bone],
) -> Result<Vec<u8>, Error> {
    let (mut root, mut bin) = split_glb(&glb)?;
    let kept: &[NmcNode] = kept.map_or(&[], |n| &n.nodes);
    let render_nodes = root["nodes"].as_array().map_or(0, Vec::len);
    for part in parts {
        let bone = part.bone.as_deref().and_then(|name| {
            bones.iter().find(|bone| bone.name.eq_ignore_ascii_case(name))
        });
        let anchor = bone.and_then(|bone| {
            let node = root["nodes"].as_array()?.iter().take(render_nodes).position(|node| {
                node["name"].as_str().is_some_and(|name| name.eq_ignore_ascii_case(&bone.name))
            })?;
            if part.placement == BonePlacement::default() {
                return Some(Anchor::Node(node));
            }
            // The mesh merge bakes this same model-space placement into the
            // vertices. Convert it to a local matrix for the physics children.
            let bone_world = bone_world_transform(bone);
            let offset = bone_world.inverse() * part.placement.world(bone_world);
            let child = json!({"name": "$physics_attachment", "matrix": offset.to_cols_array()});
            Some(Anchor::Node(push_child_node(&mut root, node, child)))
        }).unwrap_or(Anchor::Object);
        let (source, mut aligned) = if part.primary {
            let source = part.source.as_deref().unwrap_or(kept);
            // The GLB follows the model's NMC, or (when strict alignment fails) a bone-derived hierarchy.
            let aligned = align_nodes(&root, source, kept).or_else(|_| align_through_bones(&root, source, kept, bones));
            (source, aligned.map_err(|e| Error::Other(format!("{}: {e}", part.path)))?)
        } else {
            let source = part.source.as_deref().unwrap_or(&[]);
            (source, vec![None; source.len()])
        };
        add_records(&mut root, &mut bin, &part.entries, source, &mut aligned, anchor, Some(&part.path))
            .map_err(|e| Error::Other(format!("{}: {e}", part.path)))?;
    }
    finish_glb(root, bin)
}

/// Add `entries` to a GLB written by `crate::gltf::write_glb` for one mesh asset. `source` is the file's full
/// NMC (physics keys index it), `kept` the filtered NMC the GLB was written with (glTF node `i` = kept node `i`).
pub(crate) fn attach_physics(glb: Vec<u8>, entries: &[PhysicsEntry], source: Option<&[NmcNode]>, kept: Option<&NodeMeshCombo>) -> Result<Vec<u8>, Error> {
    let (mut root, mut bin) = split_glb(&glb)?;
    let kept: &[NmcNode] = kept.map_or(&[], |n| &n.nodes);
    let source: &[NmcNode] = source.unwrap_or(kept);
    let mut aligned = align_nodes(&root, source, kept)?;
    add_records(&mut root, &mut bin, entries, source, &mut aligned, Anchor::Object, None)?;
    finish_glb(root, bin)
}

/// Each `source` node's glTF node: `kept` (glTF node `i` = kept node `i`) follows `source` in order with whole
/// nodes dropped, so source nodes align to kept ones by order and name; a dropped node maps to `None`.
fn align_nodes(root: &Value, source: &[NmcNode], kept: &[NmcNode]) -> Result<Vec<Option<usize>>, Error> {
    check_kept_nodes(root, kept)?;
    let mut aligned: Vec<Option<usize>> = Vec::with_capacity(source.len());
    let mut next = 0;
    for node in source {
        let hit = (next < kept.len() && kept[next].name == node.name).then_some(next);
        aligned.push(hit);
        if let Some(i) = hit {
            next = i + 1;
        }
    }
    if next != kept.len() {
        return Err(Error::Other(format!("physics: GLB nodes do not follow the source NMC ({next} of {} aligned)", kept.len())));
    }
    Ok(aligned)
}

/// [`align_nodes`] for a CDF whose attachments' submeshes the primary model's NMC does not cover: it renders a
/// bone-derived hierarchy (`load_geometry_parts`), `kept` = its bones in bone-table order plus bones the NMC lacks.
/// A kept node is the source node its bone's `object_node_index` names (same name); a source node no bone names
/// maps to `None`.
fn align_through_bones(root: &Value, source: &[NmcNode], kept: &[NmcNode], bones: &[Bone]) -> Result<Vec<Option<usize>>, Error> {
    check_kept_nodes(root, kept)?;
    let mut aligned = vec![None; source.len()];
    for (i, node) in kept.iter().enumerate() {
        let index = bones.iter().find(|bone| bone.name == node.name).and_then(|bone| bone.object_node_index);
        if let Some(s) = index.map(usize::from).filter(|&s| s < source.len() && source[s].name == node.name) {
            aligned[s] = Some(i);
        }
    }
    Ok(aligned)
}

/// glTF node `i` must be kept node `i`.
fn check_kept_nodes(root: &Value, kept: &[NmcNode]) -> Result<(), Error> {
    let nodes_len = root["nodes"].as_array().map_or(0, Vec::len);
    for (i, node) in kept.iter().enumerate() {
        if i >= nodes_len || root["nodes"][i]["name"].as_str() != Some(node.name.as_str()) {
            return Err(Error::Other(format!("physics: glTF node {i} is not NMC node {}", node.name)));
        }
    }
    Ok(())
}

/// Place `entries` (keys index `source`; `aligned[i]` is source node `i`'s glTF node, if written) in the GLB.
/// `origin`, when given, is recorded as each record's `source`.
fn add_records(
    root: &mut Value,
    bin: &mut Vec<u8>,
    entries: &[PhysicsEntry],
    source: &[NmcNode],
    aligned: &mut [Option<usize>],
    anchor: Anchor,
    origin: Option<&str>,
) -> Result<(), Error> {
    let geometry_nodes: Vec<usize> = (0..source.len()).filter(|&i| source[i].geometry_type == 0).collect();
    let object_node = (geometry_nodes.len() == 1).then(|| geometry_nodes[0]);
    let parents = nmc_parents(source);
    let mut records: Vec<(Option<usize>, Value)> = Vec::new();
    for e in entries {
        let source_node = e.node.map(usize::from).or(object_node);
        let target = match source_node {
            Some(n) if n < source.len() => Some(gltf_node(root, source, &parents, aligned, n, anchor)?),
            Some(n) => return Err(Error::Other(format!("physics: node {n} outside the NMC ({} nodes)", source.len()))),
            None => None,
        };
        let mut r = match &e.geometry {
            PhysicsGeometry::Box { axes, center, half_size } => json!({"kind": "box", "center": center, "half_size": half_size, "axes": axes}),
            PhysicsGeometry::Sphere { center, radius } => json!({"kind": "sphere", "center": center, "radius": radius}),
            PhysicsGeometry::Cylinder { center, axis, radius, half_height } =>
                json!({"kind": "cylinder", "center": center, "axis": axis, "radius": radius, "half_height": half_height}),
            PhysicsGeometry::Capsule { center, axis, radius, half_height } =>
                json!({"kind": "capsule", "center": center, "axis": axis, "radius": radius, "half_height": half_height}),
            PhysicsGeometry::Trimesh { vertices, triangles, .. } => {
                let mesh = push_trimesh(root, bin, vertices, triangles, e)?;
                json!({"kind": "trimesh", "mesh": mesh, "vertices": vertices.len(), "triangles": triangles.len()})
            }
            PhysicsGeometry::DamageMesh { bytes } => json!({"kind": "damage_mesh", "bytes": bytes}),
            PhysicsGeometry::Sdf { bytes } => json!({"kind": "sdf", "bytes": bytes}),
        };
        r["part"] = json!(e.part);
        if let Some(class) = source_node.and_then(|n| crate::physics_class::collision_class(&source[n].name)) {
            r["class"] = json!(class);
        }
        if let Some(origin) = origin {
            r["source"] = json!(origin);
        }
        records.push((target, r));
    }
    let object: Vec<Value> = records.iter().filter(|(t, _)| t.is_none()).map(|(_, r)| r.clone()).collect();
    for (target, r) in records.into_iter().filter(|(t, _)| t.is_some()) {
        push_record(&mut root["nodes"][target.unwrap()], r);
    }
    if !object.is_empty() {
        add_object_node(root, object, anchor)?;
    }
    Ok(())
}

fn finish_glb(mut root: Value, mut bin: Vec<u8>) -> Result<Vec<u8>, Error> {
    while bin.len() % 4 != 0 { bin.push(0); }
    root["buffers"][0]["byteLength"] = json!(bin.len());
    join_glb(&root, &bin)
}

/// The glTF node of source NMC node `i`, recreating a dropped node (and dropped ancestors) as transform-only.
/// `parents` is [`nmc_parents`] of `source`.
fn gltf_node(root: &mut Value, source: &[NmcNode], parents: &[Option<usize>], aligned: &mut [Option<usize>], i: usize, anchor: Anchor) -> Result<usize, Error> {
    let mut dropped = Vec::new();
    let mut next = Some(i);
    while let Some(n) = next.filter(|&n| aligned[n].is_none()) {
        dropped.push(n);
        next = parents[n];
    }
    let mut kept = next.and_then(|n| aligned[n]);
    for n in dropped.into_iter().rev() {
        let index = push_transform_node(root, &source[n], kept, anchor)?;
        aligned[n] = Some(index);
        kept = Some(index);
    }
    kept.ok_or_else(|| Error::Other(format!("physics: no glTF node for NMC node {i}")))
}

/// Add `node` as a transform-only child of the glTF node `parent`, or of the anchor when it is an NMC root.
fn push_transform_node(root: &mut Value, node: &NmcNode, parent: Option<usize>, anchor: Anchor) -> Result<usize, Error> {
    let local: Option<Vec<f64>> = (!crate::gltf::is_identity_or_zero(&node.bone_to_world))
        .then(|| crate::gltf::mat3x4_to_gltf(&node.bone_to_world).iter().map(|&v| f64::from(v)).collect());
    let (parent, matrix) = match (parent, anchor) {
        (Some(p), _) => (p, local),
        (None, Anchor::Node(p)) => (p, local),
        // A dropped NMC root: under the first content root, with that root's matrix undone (as `$physics_object`).
        (None, Anchor::Object) => {
            let content = content_root(root)?;
            let undo = root["nodes"][content]["matrix"].as_array()
                .map(|m| invert_affine(&m.iter().map(|v| v.as_f64().unwrap_or(f64::NAN)).collect::<Vec<_>>()))
                .map(|m| m.ok_or_else(|| Error::Other("physics: singular content root matrix".into())))
                .transpose()?;
            let matrix = match (undo, local) {
                (Some(u), Some(l)) => Some(multiply(&u, &l)),
                (u, l) => u.or(l),
            };
            (content, matrix)
        }
    };
    let mut json_node = json!({"name": node.name});
    if let Some(m) = matrix { json_node["matrix"] = json!(m); }
    Ok(push_child_node(root, parent, json_node))
}

fn content_root(root: &Value) -> Result<usize, Error> {
    let scene = root["scene"].as_u64().unwrap_or(0) as usize;
    let wrapper = root["scenes"][scene]["nodes"][0].as_u64().ok_or_else(|| Error::Other("physics: GLB without a scene root".into()))? as usize;
    Ok(root["nodes"][wrapper]["children"][0].as_u64().map(|c| c as usize).unwrap_or(wrapper))
}

/// Column-major 4x4 product `a · b`.
fn multiply(a: &[f64], b: &[f64]) -> Vec<f64> {
    (0..16).map(|i| { let (c, r) = (i / 4, i % 4); (0..4).map(|k| a[k * 4 + r] * b[c * 4 + k]).sum() }).collect()
}

fn push_record(node: &mut Value, record: Value) {
    if !node["extras"].is_object() { node["extras"] = json!({}); }
    if !node["extras"]["sc_physics"].is_array() { node["extras"]["sc_physics"] = json!([]); }
    node["extras"]["sc_physics"].as_array_mut().unwrap().push(record);
}

/// Whole-object physics: a child of the first content root (under the coordinate wrapper) with that root's
/// matrix inverted, so the records sit in the object's frame without changing the wrapper's children; or, for
/// [`Anchor::Node`], a plain child of that node.
fn add_object_node(root: &mut Value, records: Vec<Value>, anchor: Anchor) -> Result<(), Error> {
    let mut node = json!({"name": "$physics_object", "extras": {"sc_physics": records}});
    let content = match anchor {
        Anchor::Node(p) => p,
        Anchor::Object => content_root(root)?,
    };
    if let (Anchor::Object, Some(m)) = (anchor, root["nodes"][content]["matrix"].as_array()) {
        let m: Vec<f64> = m.iter().map(|v| v.as_f64().unwrap_or(f64::NAN)).collect();
        node["matrix"] = json!(invert_affine(&m).ok_or_else(|| Error::Other("physics: singular content root matrix".into()))?);
    }
    push_child_node(root, content, node);
    Ok(())
}

fn push_child_node(root: &mut Value, parent: usize, node: Value) -> usize {
    let nodes = root["nodes"].as_array_mut().unwrap();
    let index = nodes.len();
    nodes.push(node);
    let parent = &mut root["nodes"][parent];
    if !parent["children"].is_array() { parent["children"] = json!([]); }
    parent["children"].as_array_mut().unwrap().push(json!(index));
    index
}

/// Column-major glTF affine matrix inverse.
fn invert_affine(m: &[f64]) -> Option<Vec<f64>> {
    if m.len() != 16 || m.iter().any(|v| !v.is_finite()) { return None; }
    let a = |r: usize, c: usize| m[c * 4 + r];
    let det = a(0, 0) * (a(1, 1) * a(2, 2) - a(1, 2) * a(2, 1)) - a(0, 1) * (a(1, 0) * a(2, 2) - a(1, 2) * a(2, 0))
        + a(0, 2) * (a(1, 0) * a(2, 1) - a(1, 1) * a(2, 0));
    if det.abs() < 1e-12 { return None; }
    let mut inv = [[0.0; 3]; 3];
    for r in 0..3 {
        for c in 0..3 {
            let (r1, r2, c1, c2) = ((c + 1) % 3, (c + 2) % 3, (r + 1) % 3, (r + 2) % 3);
            inv[r][c] = (a(r1, c1) * a(r2, c2) - a(r1, c2) * a(r2, c1)) / det;
        }
    }
    let t = [a(0, 3), a(1, 3), a(2, 3)];
    let mut out = vec![0.0; 16];
    for c in 0..3 { for r in 0..3 { out[c * 4 + r] = inv[r][c]; } }
    for r in 0..3 { out[12 + r] = -(inv[r][0] * t[0] + inv[r][1] * t[1] + inv[r][2] * t[2]); }
    out[15] = 1.0;
    Some(out)
}

fn push_trimesh(root: &mut Value, bin: &mut Vec<u8>, vertices: &[[f32; 3]], triangles: &[[u16; 3]], e: &PhysicsEntry) -> Result<usize, Error> {
    if vertices.is_empty() || triangles.is_empty() { return Err(Error::Other("physics: empty trimesh".into())); }
    let view = |root: &mut Value, bin: &mut Vec<u8>, data: &[u8], target: u32| {
        while bin.len() % 4 != 0 { bin.push(0); }
        let offset = bin.len();
        bin.extend_from_slice(data);
        let views = root["bufferViews"].as_array_mut().unwrap();
        views.push(json!({"buffer": 0, "byteOffset": offset, "byteLength": data.len(), "target": target}));
        views.len() - 1
    };
    if !root["bufferViews"].is_array() { root["bufferViews"] = json!([]); }
    if !root["accessors"].is_array() { root["accessors"] = json!([]); }
    if !root["meshes"].is_array() { root["meshes"] = json!([]); }
    let positions: Vec<u8> = vertices.iter().flatten().flat_map(|v| v.to_le_bytes()).collect();
    let indices: Vec<u8> = triangles.iter().flatten().flat_map(|i| i.to_le_bytes()).collect();
    let (mut min, mut max) = ([f32::MAX; 3], [f32::MIN; 3]);
    for v in vertices { for k in 0..3 { min[k] = min[k].min(v[k]); max[k] = max[k].max(v[k]); } }
    let pv = view(root, bin, &positions, 34962);
    let iv = view(root, bin, &indices, 34963);
    let accessors = root["accessors"].as_array_mut().unwrap();
    accessors.push(json!({"bufferView": pv, "componentType": 5126, "count": vertices.len(), "type": "VEC3", "min": min, "max": max}));
    accessors.push(json!({"bufferView": iv, "componentType": 5123, "count": triangles.len() * 3, "type": "SCALAR"}));
    let (pa, ia) = (accessors.len() - 2, accessors.len() - 1);
    let meshes = root["meshes"].as_array_mut().unwrap();
    let name = format!("physics_{}_part{}", e.node.map_or("object".to_string(), |n| n.to_string()), e.part);
    meshes.push(json!({"name": name, "primitives": [{"attributes": {"POSITION": pa}, "indices": ia, "mode": 4}]}));
    Ok(meshes.len() - 1)
}

fn split_glb(glb: &[u8]) -> Result<(Value, Vec<u8>), Error> {
    let u32_at = |at: usize| glb.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
    let bad = || Error::Other("physics: not a GLB".into());
    if glb.get(..4) != Some(b"glTF") { return Err(bad()); }
    let json_len = u32_at(12).ok_or_else(bad)?;
    let json_bytes = glb.get(20..20 + json_len).ok_or_else(bad)?;
    let root: Value = serde_json::from_slice(json_bytes).map_err(|e| Error::Other(format!("physics: GLB JSON: {e}")))?;
    let bin_at = 20 + json_len;
    let bin = match u32_at(bin_at) {
        Some(len) => glb.get(bin_at + 8..bin_at + 8 + len).ok_or_else(bad)?.to_vec(),
        None => Vec::new(),
    };
    Ok((root, bin))
}

fn join_glb(root: &Value, bin: &[u8]) -> Result<Vec<u8>, Error> {
    let mut json = serde_json::to_vec(root).map_err(|e| Error::Other(format!("physics: GLB JSON: {e}")))?;
    while json.len() % 4 != 0 { json.push(b' '); }
    let mut bin = bin.to_vec();
    while bin.len() % 4 != 0 { bin.push(0); }
    let total = 12 + 8 + json.len() + if bin.is_empty() { 0 } else { 8 + bin.len() };
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json);
    if !bin.is_empty() {
        out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        out.extend_from_slice(b"BIN\0");
        out.extend_from_slice(&bin);
    }
    Ok(out)
}

#[cfg(test)]
#[path = "decomposed_physics_tests.rs"]
pub(crate) mod tests;
