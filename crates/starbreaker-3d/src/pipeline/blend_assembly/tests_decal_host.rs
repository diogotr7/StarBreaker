//! Tests of the decal host split (`decal_host`): the slot roles, the split of
//! a POM decal face onto the host under it (slots, host-slots property, host
//! corner values), the colour maths, and the layers in a written `.blend`.

use super::decal_host::{
    interpolate_color, needed_attributes, plan_node_split, plan_split, submaterial_role, SlotRole,
    DECAL_TANGENT_LAYER, HOST_COLOR_LAYER, HOST_CUT_PROPERTY, HOST_SLOTS_PROPERTY, HOST_UV2_LAYER, HOST_UV_LAYER,
};
use super::decal_host_split::CutPart;
use super::mesh_steps::has_attributes;
use super::*;
use crate::types::{Mesh, SubMesh};

pub(super) const POM: &str = "%PARALLAX_OCCLUSION_MAPPING";

pub(super) fn mtl(subs: &[(&str, &str)]) -> Option<MtlFile> {
    let subs = subs
        .iter()
        .enumerate()
        .map(|(i, (shader, flags))| format!(r#"<Material Name="m{i}" Shader="{shader}" Opacity="1" StringGenMask="{flags}"/>"#))
        .collect::<String>();
    let xml = format!("<Material><SubMaterials>{subs}</SubMaterials></Material>");
    Some(crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).unwrap())
}

fn submesh(material_id: u32, first_face: u32, faces: u32) -> SubMesh {
    SubMesh {
        zone: None,
        material_name: None,
        material_id,
        source_material_id: None,
        first_index: first_face * 3,
        num_indices: faces * 3,
        first_vertex: 0,
        num_vertices: 0,
        node_parent_index: 0,
    }
}

const HOST_COLOR: [u8; 4] = [200, 100, 50, 128];

/// A 2 x 2 host quad at z = 0 (UV = position / 2, one colour), a POM decal
/// triangle just above it, and a glass triangle between them (a forward
/// surface: never a host).
pub(super) fn scene() -> Mesh {
    let mut positions = vec![[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [2.0, 2.0, 0.0], [0.0, 2.0, 0.0]];
    let decal = [[0.2, 1.0], [0.6, 1.0], [0.2, 1.4]];
    positions.extend(decal.iter().map(|p| [p[0], p[1], 0.01]));
    positions.extend(decal.iter().map(|p| [p[0], p[1], 0.005]));
    let mut uvs = positions[..4].iter().map(|p| [p[0] / 2.0, p[1] / 2.0]).collect::<Vec<_>>();
    uvs.extend([[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]);
    uvs.extend([[0.5, 0.5]; 3]);
    let mut colors = vec![HOST_COLOR; 4];
    colors.extend([[1, 2, 3, 4]; 6]);
    Mesh {
        positions,
        indices: vec![0, 1, 2, 0, 2, 3, 4, 5, 6, 7, 8, 9],
        secondary_uvs: Some(uvs.iter().map(|uv| [uv[1], uv[0]]).collect()),
        uvs: Some(uvs),
        normals: None,
        tangents: None,
        colors: Some(colors),
        submeshes: vec![submesh(0, 0, 2), submesh(1, 2, 1), submesh(2, 3, 1)],
        model_min: [0.0; 3],
        model_max: [2.0, 2.0, 0.01],
        scaling_min: [0.0; 3],
        scaling_max: [2.0, 2.0, 0.01],
        skin: None,
        morph_targets: Vec::new(),
    }
}

fn scene_mtl() -> Option<MtlFile> {
    mtl(&[("HardSurface", ""), ("MeshDecal", POM), ("GlassPBR", "")])
}

#[test]
fn roles_follow_the_family_and_flags() {
    let materials = mtl(&[
        ("HardSurface", ""),
        ("MeshDecal", POM),
        ("MeshDecal", ""),
        ("Illum", "%DECAL%PARALLAX_OCCLUSION_MAPPING"),
        ("Illum", POM),
        ("GlassPBR", ""),
        ("UIMesh", ""),
        ("NoDraw", ""),
        ("SomethingNew", ""),
        ("Illum", ""),
        ("Illum", "%DECAL"),
        ("Illum", ""),
        ("Illum", ""),
    ]);
    let mut materials = materials.unwrap();
    // An Illum that blends (opacity below 1, or additive) writes no G-buffer.
    materials.materials[11].opacity = 0.5;
    materials.materials[12].authored_attributes.push(crate::mtl::AuthoredAttribute { name: "MtlFlags".into(), value: "4".into() });
    let roles = materials.materials.iter().map(submaterial_role).collect::<Vec<_>>();
    use SlotRole::*;
    // NoDraw is never drawn, so nothing can shade as it (WOR-3239).
    assert_eq!(roles, vec![Host, PomDecal, Other, PomDecal, Host, Other, Other, Other, Host, Host, Other, Other, Other]);
}

#[test]
fn a_pom_decal_face_moves_to_a_split_slot_with_the_host_values_under_it() {
    let mesh = scene();
    let plan = plan_split(&mesh, &scene_mtl(), &[0, 0, 1, 2], 3, None).unwrap();
    assert_eq!(plan.material_indices, vec![0, 0, 3, 2]);
    assert_eq!(plan.split_slots, vec![(1, 0)]);
    assert_eq!(plan.host_slots, vec![-1, -1, -1, 0]);

    let host_uv = plan.host_uv.unwrap();
    let host_uv2 = plan.host_uv2.unwrap();
    let host_color = plan.host_color.unwrap();
    for corner in 0..12 {
        let vertex = mesh.indices[corner] as usize;
        let p = mesh.positions[vertex];
        // Decal corners take the host's UV at their position; others keep their own.
        let (uv, uv2, color) = if (6..9).contains(&corner) {
            ([p[0] / 2.0, p[1] / 2.0], [p[1] / 2.0, p[0] / 2.0], HOST_COLOR)
        } else {
            (mesh.uvs.as_ref().unwrap()[vertex], mesh.secondary_uvs.as_ref().unwrap()[vertex], mesh.colors.as_ref().unwrap()[vertex])
        };
        let close = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6;
        assert!(close(host_uv[corner], [uv[0], 1.0 - uv[1]]), "uv of corner {corner}: {:?}", host_uv[corner]);
        assert!(close(host_uv2[corner], [uv2[0], 1.0 - uv2[1]]), "uv2 of corner {corner}: {:?}", host_uv2[corner]);
        assert_eq!(host_color[corner], color, "colour of corner {corner}");
    }
}

#[test]
fn without_a_host_the_decal_keeps_its_slot() {
    let mut mesh = scene();
    mesh.submeshes = vec![submesh(1, 2, 1), submesh(2, 3, 1)];
    let plan = plan_split(&mesh, &scene_mtl(), &[0, 0, 0, 1], 2, None).unwrap();
    assert_eq!(plan.material_indices, vec![0, 0, 0, 1]);
    assert!(plan.split_slots.is_empty());
    assert_eq!(plan.host_slots, vec![-1, -1]);
    assert!(plan.host_uv.is_none() && plan.host_color.is_none());
}

/// WOR-3172: the decal lies over an opaque Illum surface (slot 3), with a
/// HardSurface plate of another part beside it: it binds the Illum surface.
#[test]
fn a_decal_over_an_illum_surface_binds_that_surface() {
    let mut mesh = scene();
    // The plate: the host quad moved aside, off the ray but nearest of the HardSurface.
    mesh.positions.extend([[0.0, 2.1, 0.0], [2.0, 2.1, 0.0], [2.0, 3.0, 0.0]]);
    mesh.indices.extend([10, 11, 12]);
    mesh.uvs.as_mut().unwrap().extend([[0.0; 2]; 3]);
    mesh.secondary_uvs.as_mut().unwrap().extend([[0.0; 2]; 3]);
    mesh.colors.as_mut().unwrap().extend([[0; 4]; 3]);
    mesh.submeshes = vec![submesh(3, 0, 2), submesh(1, 2, 1), submesh(2, 3, 1), submesh(0, 4, 1)];
    let materials = mtl(&[("HardSurface", ""), ("MeshDecal", POM), ("GlassPBR", ""), ("Illum", "")]);
    let plan = plan_split(&mesh, &materials, &[3, 3, 1, 2, 0], 4, None).unwrap();
    assert_eq!(plan.split_slots, vec![(1, 3)]);
}

/// WOR-3172: a host that no ray meets and that is farther than the face's own
/// size is another part: the decal binds nothing. A nearer one still binds.
#[test]
fn a_host_farther_than_the_face_size_is_no_host() {
    let shifted = |x: f32| {
        let mut mesh = scene(); // the decal: size 0.4, its centre at x = 1/3
        for p in &mut mesh.positions[..4] {
            p[0] += x;
        }
        plan_split(&mesh, &scene_mtl(), &[0, 0, 1, 2], 3, None).unwrap()
    };
    assert_eq!(shifted(0.6).split_slots, vec![(1, 0)]);
    let far = shifted(1.0);
    assert!(far.split_slots.is_empty(), "{:?}", far.split_slots);
    assert_eq!((far.material_indices, far.host_slots), (vec![0, 0, 1, 2], vec![-1, -1, -1]));
}

#[test]
fn a_mesh_without_a_pom_decal_has_no_split() {
    let mut mesh = scene();
    mesh.submeshes = vec![submesh(0, 0, 2), submesh(2, 3, 1)];
    assert!(plan_split(&mesh, &scene_mtl(), &[0, 0, 0, 1], 2, None).is_none());
    assert!(needed_attributes(&mesh, &scene_mtl()).is_empty());
    assert_eq!(needed_attributes(&scene(), &scene_mtl()), vec![HOST_SLOTS_PROPERTY, HOST_CUT_PROPERTY]);
}

#[test]
fn colour_is_interpolated_in_linear_space() {
    // Linear 0.5 is sRGB 0.7354 (byte 188); alpha is interpolated as stored.
    assert_eq!(interpolate_color([[0, 0, 0, 0], [255, 255, 255, 255], [9, 9, 9, 9]], [0.5, 0.5, 0.0]), [188, 188, 188, 128]);
    // Extrapolation is clamped.
    assert_eq!(interpolate_color([[0; 4], [255; 4], [0; 4]], [-1.0, 2.0, 0.0]), [255; 4]);
    assert_eq!(interpolate_color([[0; 4], [255; 4], [0; 4]], [2.0, -1.0, 0.0]), [0; 4]);
}

pub(super) fn scene_with_authored_slots() -> Mesh {
    let mut mesh = scene();
    for (submesh, source_id) in mesh.submeshes.iter_mut().zip([4, 9, 12]) {
        submesh.source_material_id = Some(source_id);
    }
    mesh
}

/// Read the emitted properties from the native file, including the DATA block
/// immediately after the host material ID array's property block.
fn assert_authored_decal_metadata(bytes: &[u8], expected_hosts: &[i32]) {
    let authored_key = b"starbreaker_source_material_id\0";
    let ids = bytes
        .windows(authored_key.len())
        .enumerate()
        .filter(|&(_, value)| value == authored_key)
        .map(|(offset, _)| {
            // The name starts at byte 20 and the integer value at byte 120.
            let value = offset - 20 + 120;
            i32::from_le_bytes(bytes[value..value + 4].try_into().unwrap())
        })
        .collect::<Vec<_>>();
    assert_eq!(ids, [4, 9, 12]);

    let host_key = b"starbreaker_decal_host_material_ids\0";
    let offset = bytes.windows(host_key.len()).position(|value| value == host_key).unwrap();
    // Property name is at byte 20 of a 144-byte block, followed by a 32-byte header.
    let array = offset - 20 + 144 + 32;
    let expected = ints_data(expected_hosts);
    assert_eq!(&bytes[array..array + expected.len()], expected.as_slice());
}

/// The split slot of `decal` whose host is in the slot `host`.
fn on_host(decal: &BlendMaterialSlot, host: usize) -> BlendMaterialSlot {
    assert_eq!(decal.host_slot, None);
    BlendMaterialSlot { host_slot: Some(host), ..decal.clone() }
}

#[test]
fn the_flat_writer_writes_the_split() {
    let bytes = mesh_to_blend("decal_host", &scene_with_authored_slots(), &scene_mtl(), None, None, &[], &[]).unwrap();
    assert_authored_decal_metadata(&bytes, &[-1, -1, -1, 4]);
    assert!(has_attributes(&bytes, &[HOST_UV_LAYER, HOST_UV2_LAYER, HOST_COLOR_LAYER, HOST_SLOTS_PROPERTY, HOST_CUT_PROPERTY]));
    // The split slot repeats the decal material and names its host: four slots, three materials.
    let refs = mesh_object_refs_from_blend_bytes(&bytes);
    assert_eq!(refs.len(), 1);
    let names = &refs[0].material_slots;
    assert_eq!(names.len(), 4, "{names:?}");
    assert_eq!(names[3], on_host(&names[1], 0));

    let mut plain = scene();
    plain.submeshes = vec![submesh(0, 0, 2), submesh(2, 3, 1)];
    let bytes = mesh_to_blend("plain", &plain, &scene_mtl(), None, None, &[], &[]).unwrap();
    assert!(!has_attributes(&bytes, &[HOST_SLOTS_PROPERTY]));
    assert!(!has_attributes(&bytes, &[HOST_UV_LAYER]));
}

#[test]
fn the_hierarchy_writer_writes_the_split() {
    let node = crate::nmc::NmcNode {
        name: "part".to_string(),
        parent_index: None,
        world_to_bone: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]],
        bone_to_world: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]],
        scale: [1.0; 3],
        geometry_type: 0,
        properties: HashMap::new(),
    };
    let nmc = NodeMeshCombo { nodes: vec![node], material_indices: vec![0] };
    let bytes = mesh_to_blend("decal_host", &scene_with_authored_slots(), &scene_mtl(), Some(&nmc), None, &[], &[]).unwrap();
    assert_authored_decal_metadata(&bytes, &[-1, -1, -1, 4]);
    assert!(has_attributes(&bytes, &[HOST_UV_LAYER, HOST_UV2_LAYER, HOST_COLOR_LAYER, HOST_SLOTS_PROPERTY, HOST_CUT_PROPERTY]));
    let refs = mesh_object_refs_from_blend_bytes(&bytes);
    let part = refs.iter().find(|r| r.object_name == "part").expect("the node mesh");
    assert_eq!(part.material_slots.len(), 4, "{:?}", part.material_slots);
    assert_eq!(part.material_slots[3], on_host(&part.material_slots[1], 0));
}

#[test]
fn two_split_slots_keep_one_decal_id_and_distinct_host_ids() {
    use super::tests_decal_host_split::{first_scene, materials, DECAL};
    let mut mesh = first_scene(false);
    for (submesh, source_id) in mesh.submeshes.iter_mut().zip([4, 9, 12]) {
        submesh.source_material_id = Some(source_id);
    }
    let entry = MeshDataEntry::new(mesh, materials(3, DECAL), None, AssetSpace::Entity);
    let bytes = mesh_parts_to_blend(
        "decal_host", &entry.mesh, &entry.materials, None, None, &[], &[], entry.parts.as_deref(),
    ).unwrap();
    assert_authored_decal_metadata(&bytes, &[-1, -1, -1, 4, 12]);
    let refs = mesh_object_refs_from_blend_bytes(&bytes);
    let names = &refs[0].material_slots;
    assert_eq!(names.len(), 5);
    assert_eq!(names[3], on_host(&names[1], 0));
    assert_eq!(names[4], on_host(&names[1], 2));
}

/// A mesh asset on disk is reused only when its cut marker is the current
/// one; one bound by an older rule (marker 2: an Illum surface was no host,
/// WOR-3172) is written again.
#[test]
fn a_mesh_asset_with_an_older_binding_is_written_again() {
    let stored = mesh_to_blend("decal_host", &scene(), &scene_mtl(), None, None, &[], &[]).unwrap();
    let job = BlendAssetJob {
        blend_path: "Data/decal_host.blend".to_string(),
        mesh_name: "decal_host".to_string(),
        blend_key: "data/decal_host.blend".to_string(),
    };
    let entry = MeshDataEntry { mesh: scene(), materials: scene_mtl(), nmc: None, space: AssetSpace::Entity, parts: None, cut_time: std::time::Duration::ZERO };
    let map = HashMap::from([(job.blend_key.clone(), Arc::new(entry))]);
    let build = |bytes: Vec<u8>| {
        let loader = move |_: &str| Some(bytes.clone());
        build_native_blend_asset(&job, &map, &HashMap::new(), &[], Some(&loader)).unwrap()
    };
    assert!(build(stored.clone()).file.is_none(), "a current asset is reused");

    let needle = format!("{HOST_CUT_PROPERTY}\0");
    let at = stored.windows(needle.len()).position(|w| w == needle.as_bytes()).unwrap();
    let mut old = stored;
    old[at - 20 + 120..at - 20 + 124].copy_from_slice(&2i32.to_le_bytes());
    assert!(build(old).file.is_some(), "an asset with marker 2 is written again");
}

/// A host floor at z = 0 and a host wall at x = 2.05 beside a POM decal part
/// 0.1 above the floor: a large triangle and a small one at the wall side (as
/// the triangulation of a cut part makes, WOR-2531). The part binds as one
/// from its large triangle; the small one alone reaches no host under it and
/// its nearest host, the wall, is farther than its own size (WOR-3172).
fn part_scene() -> (Mesh, Option<MtlFile>, Vec<i32>) {
    let positions = vec![
        [-1.0, -1.0, 0.0], [2.04, -1.0, 0.0], [2.04, 2.0, 0.0], [-1.0, 2.0, 0.0],
        [2.05, -1.0, -1.0], [2.05, 2.0, -1.0], [2.05, 2.0, 1.0], [2.05, -1.0, 1.0],
        [0.0, 0.0, 0.1], [2.0, 0.0, 0.1], [0.0, 1.0, 0.1], [1.99, 0.0, 0.1], [2.0, 0.005, 0.1],
    ];
    let mesh = Mesh {
        uvs: Some(positions.iter().map(|p| [p[0], p[1]]).collect()),
        positions,
        indices: vec![0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7, 8, 9, 10, 11, 9, 12],
        secondary_uvs: None,
        normals: None,
        tangents: None,
        colors: None,
        submeshes: vec![submesh(0, 0, 2), submesh(2, 2, 2), submesh(1, 4, 2)],
        model_min: [-1.0; 3],
        model_max: [2.05, 2.0, 1.0],
        scaling_min: [-1.0; 3],
        scaling_max: [2.05, 2.0, 1.0],
        skin: None,
        morph_targets: Vec::new(),
    };
    let materials = mtl(&[("HardSurface", ""), ("MeshDecal", POM), ("HardSurface", "")]);
    (mesh, materials, vec![0, 0, 2, 2, 1, 1])
}

#[test]
fn a_cut_part_binds_as_one_from_its_largest_triangle() {
    let (mesh, materials, indices) = part_scene();
    let host_of = |plan: &super::decal_host::SplitPlan, face: usize| plan.host_slots[plan.material_indices[face] as usize];
    // Each triangle alone: the small one has no host.
    let plan = plan_split(&mesh, &materials, &indices, 3, None).unwrap();
    assert_eq!((host_of(&plan, 4), host_of(&plan, 5)), (0, -1));
    // One part: both take the floor under the part.
    let parts = [0, 1, 2, 3, 4, 4].map(cut_part);
    let plan = plan_split(&mesh, &materials, &indices, 3, Some(&parts)).unwrap();
    assert_eq!((host_of(&plan, 4), host_of(&plan, 5)), (0, 0));
    assert_eq!(plan.split_slots, vec![(1, 0)]);
}

/// WOR-4195: a part with a host keeps it. Only a part with none tells how far to
/// look in other objects: farther out, a bound part would find what is behind its host.
#[test]
fn only_a_part_with_no_host_has_the_size_of_its_source_face() {
    let (mesh, materials, indices) = part_scene();
    let sizes = |parts: [CutPart; 6]| plan_split(&mesh, &materials, &indices, 3, Some(&parts)).unwrap().source_size;
    let cut = |ids: [u32; 6]| ids.map(|id| CutPart { id, source_size: if id >= 4 { 2.0 } else { 0.0 } });
    let apart = sizes(cut([0, 1, 2, 3, 4, 5])).unwrap();
    assert_eq!((&apart[..15], &apart[15..]), (&[0.0; 15][..], &[2.0; 3][..]), "face 4 has the floor as host, face 5 none");
    assert_eq!(sizes(cut([0, 1, 2, 3, 4, 4])), None, "one part, on the floor");
    assert_eq!(sizes([0, 1, 2, 3, 4, 5].map(cut_part)), None, "not cut");
    let has_layer = |parts: [CutPart; 6]| {
        let bytes = mesh_parts_to_blend("decal", &mesh, &materials, None, None, &[], &[], Some(&parts)).unwrap();
        has_attributes(&bytes, &[starbreaker_blend::relief_hosts::SOURCE_SIZE_LAYER])
    };
    assert!(has_layer(cut([0, 1, 2, 3, 4, 5])) && !has_layer(cut([0, 1, 2, 3, 4, 4])));
}

/// A part of a face that was not cut.
fn cut_part(id: u32) -> CutPart {
    CutPart { id, source_size: 0.0 }
}

/// WOR-2659: a decal face a few µm under its own host binds that host, not the
/// back of another surface the ray down meets first (as the pass over other objects, WOR-2657): a
/// triangle that faces away from the decal is no host.
#[test]
fn a_back_face_under_the_decal_is_no_host() {
    let mut mesh = scene();
    for p in &mut mesh.positions[4..7] {
        p[2] = -3e-5;
    }
    // A host quad 2 mm below, facing down (slot 3).
    mesh.positions.extend([[0.0, 0.0, -0.002], [2.0, 0.0, -0.002], [2.0, 2.0, -0.002], [0.0, 2.0, -0.002]]);
    mesh.indices.extend([10, 12, 11, 10, 13, 12]);
    mesh.uvs.as_mut().unwrap().extend([[0.0; 2]; 4]);
    mesh.secondary_uvs.as_mut().unwrap().extend([[0.0; 2]; 4]);
    mesh.colors.as_mut().unwrap().extend([[0; 4]; 4]);
    mesh.submeshes.push(submesh(3, 4, 2));
    let materials = mtl(&[("HardSurface", ""), ("MeshDecal", POM), ("GlassPBR", ""), ("HardSurface", "")]);
    let plan = plan_split(&mesh, &materials, &[0, 0, 1, 2, 3, 3], 4, None).unwrap();
    assert_eq!(plan.split_slots, vec![(1, 0)]);
}

#[test]
fn a_node_subset_keeps_the_parts_of_its_triangles() {
    let (mesh, _, _) = part_scene();
    let parts = [10, 11, 12, 13, 14, 14].map(cut_part);
    assert_eq!(subset_parts(&mesh, &[2, 0], Some(&parts)), Some([14, 14, 10, 11].map(cut_part).to_vec()));
    assert_eq!(subset_parts(&mesh, &[1], None), None);
}

/// The scene with a game tangent (xyz, bitangent sign) per vertex.
fn tangent_scene() -> Mesh {
    let mut mesh = scene();
    mesh.tangents = Some((0..mesh.positions.len()).map(|v| [v as f32 / 10.0, 1.0, 0.0, if v % 2 == 0 { 1.0 } else { -1.0 }]).collect());
    mesh
}

/// WOR-2618: a mesh with a POM decal face carries the game tangent of each
/// corner in a corner layer (the decal tangent frame, not MikkTSpace on a UV
/// set that can have zero area), on every corner and whether or not a face binds.
#[test]
fn a_pom_decal_mesh_carries_the_game_tangent_per_corner() {
    let mesh = tangent_scene();
    let plan = plan_split(&mesh, &scene_mtl(), &[0, 0, 1, 2], 3, None).unwrap();
    let tangents = mesh.tangents.as_ref().unwrap();
    let want = mesh.indices.iter().map(|&v| tangents[v as usize]).collect::<Vec<_>>();
    assert_eq!(plan.decal_tangent, Some(want.clone()));

    let mut unbound = tangent_scene();
    unbound.submeshes = vec![submesh(1, 2, 1), submesh(2, 3, 1)];
    let plan = plan_split(&unbound, &scene_mtl(), &[0, 0, 0, 1], 2, None).unwrap();
    assert_eq!(plan.decal_tangent, Some(want));

    let plan = plan_split(&scene(), &scene_mtl(), &[0, 0, 1, 2], 3, None).unwrap();
    assert_eq!(plan.decal_tangent, None, "no layer without game tangents");
}

#[test]
fn the_writers_write_the_tangent_layer_and_reuse_needs_it() {
    let bytes = mesh_to_blend("decal_host", &tangent_scene(), &scene_mtl(), None, None, &[], &[]).unwrap();
    assert!(has_attributes(&bytes, &[DECAL_TANGENT_LAYER]));
    assert_eq!(
        needed_attributes(&tangent_scene(), &scene_mtl()),
        vec![HOST_SLOTS_PROPERTY, HOST_CUT_PROPERTY, DECAL_TANGENT_LAYER]
    );
    let mut plain = tangent_scene();
    plain.submeshes = vec![submesh(0, 0, 2), submesh(2, 3, 1)];
    let bytes = mesh_to_blend("plain", &plain, &scene_mtl(), None, None, &[], &[]).unwrap();
    assert!(!has_attributes(&bytes, &[DECAL_TANGENT_LAYER]));
    assert!(needed_attributes(&plain, &scene_mtl()).is_empty());
}

/// A vertex the border cut adds carries the blend of the tangents of the edge
/// it cuts (normalised, the sign of the heaviest end), not an undefined one.
#[test]
fn a_cut_vertex_carries_the_blended_game_tangent() {
    use super::tests_decal_host_split::{faces_of, first_scene, materials, DECAL};
    let mut mesh = first_scene(false);
    // Host vertices: +X. Decal vertices at x = 0.5: +X, at x = 3.5: +Y; all sign -1.
    mesh.tangents = Some(
        (0..12).map(|v| if v == 9 || v == 10 { [0.0, 1.0, 0.0, -1.0] } else { [1.0, 0.0, 0.0, -1.0] }).collect(),
    );
    let mtl = materials(3, DECAL);
    let parts = super::decal_host_split::split_decal_faces_at_host_borders(&mut mesh, &mtl, false);
    assert!(parts.is_some(), "the decal is cut at x = 2");
    let mut indices = vec![0i32; mesh.indices.len() / 3];
    for s in &mesh.submeshes {
        for face in (s.first_index / 3) as usize..((s.first_index + s.num_indices) / 3) as usize {
            indices[face] = s.material_id as i32;
        }
    }
    let layer = plan_split(&mesh, &mtl, &indices, 3, None).unwrap().decal_tangent.expect("the tangent layer");
    let half = std::f32::consts::FRAC_1_SQRT_2;
    let mut cut_corners = 0;
    for face in faces_of(&mesh, DECAL) {
        for k in 0..3 {
            let vertex = mesh.indices[face * 3 + k] as usize;
            if (mesh.positions[vertex][0] - 2.0).abs() > 1e-4 {
                continue;
            }
            cut_corners += 1;
            let t = layer[face * 3 + k];
            assert!((t[0] - half).abs() < 1e-4 && (t[1] - half).abs() < 1e-4 && t[2].abs() < 1e-6, "{t:?}");
            assert_eq!(t[3], -1.0);
        }
    }
    assert!(cut_corners > 0, "no decal corner on the cut");
}

/// The POM decal of [`scene`] (at z = 0.01), a colour decal of the same outline
/// at height `z` in slot 3, and the shaders of the two decals.
fn colour_decal_scene(z: [f32; 3], colour: (&str, &str), pom: (&str, &str)) -> (Mesh, Option<MtlFile>) {
    let mut mesh = scene();
    mesh.positions.extend([[0.2, 1.0, z[0]], [0.6, 1.0, z[1]], [0.2, 1.4, z[2]]]);
    mesh.indices.extend([10, 11, 12]);
    mesh.uvs.as_mut().unwrap().extend([[0.0; 2]; 3]);
    mesh.secondary_uvs.as_mut().unwrap().extend([[0.0; 2]; 3]);
    mesh.colors.as_mut().unwrap().extend([[0; 4]; 3]);
    mesh.submeshes.push(submesh(3, 4, 1));
    (mesh, mtl(&[("HardSurface", ""), pom, ("GlassPBR", ""), colour]))
}

#[test]
fn relief_parts_and_stamps_write_identical_bytes_across_thread_counts() {
    let (mut mesh, mut materials) = colour_decal_scene([0.0095; 3], ("MeshDecal", ""), ("MeshDecal", POM));
    materials.as_mut().unwrap().materials[3].decal_alpha = alpha_map(|_, _| 255);

    // The original relief overlaps paint. Give the same host three more stamps clear of paint.
    for (dx, dy) in [(0.8, 0.0), (0.0, -0.8), (0.8, -0.8)] {
        let first_vertex = mesh.positions.len() as u32;
        let first_face = mesh.indices.len() as u32 / 3;
        mesh.positions.extend_from_within(4..7);
        for p in &mut mesh.positions[first_vertex as usize..] {
            p[0] += dx;
            p[1] += dy;
        }
        mesh.indices.extend(first_vertex..first_vertex + 3);
        mesh.uvs.as_mut().unwrap().extend_from_within(4..7);
        mesh.secondary_uvs.as_mut().unwrap().extend_from_within(4..7);
        mesh.colors.as_mut().unwrap().extend_from_within(4..7);
        mesh.submeshes.push(submesh(1, first_face, 1));
    }

    let write = |threads| {
        rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap().install(|| {
            let plan = plan_split(&mesh, &materials, &[0, 0, 1, 2, 3, 1, 1, 1], 4, None).unwrap();
            assert_eq!(plan.material_indices, [0, 0, 1, 2, 3, 4, 4, 4]);
            mesh_to_blend("relief_parts", &mesh, &materials, None, None, &[], &[]).unwrap()
        })
    };
    let serial = write(1);
    let parallel = write(4);
    assert!(serial == parallel, "relief decal output differs across thread counts");
}

/// An alpha map of 100 x 100 with `alpha` at each pixel.
fn alpha_map(alpha: impl Fn(u32, u32) -> u8) -> Option<std::sync::Arc<super::decal_paint::DecalAlpha>> {
    let pixels = (0..100 * 100).map(|i| alpha(i % 100, i / 100)).collect();
    Some(std::sync::Arc::new(super::decal_paint::DecalAlpha::new(100, 100, pixels)))
}

/// WOR-3323: a relief face over a painted decal binds no host, so it is multiplied over the decal
/// and does not hide it with a copy of the host.
#[test]
fn a_relief_face_over_a_colour_decal_binds_no_host() {
    const PAINT: (&str, &str) = ("Illum", "%DECAL%DECAL_OPACITY_MAP");
    const RELIEF: (&str, &str) = ("MeshDecal", POM);
    let binds = |z: [f32; 3], colour, pom| {
        let (mesh, mut materials) = colour_decal_scene(z, colour, pom);
        materials.as_mut().unwrap().materials[3].decal_alpha = alpha_map(|_, _| 255);
        let plan = plan_split(&mesh, &materials, &[0, 0, 1, 2, 3], 4, None).unwrap();
        assert_eq!(plan.material_indices[4], 3, "the colour decal keeps its slot");
        !plan.split_slots.is_empty()
    };
    assert!(!binds([0.0095; 3], PAINT, RELIEF), "0.5 mm under the relief face");
    assert!(!binds([0.0095; 3], ("MeshDecal", ""), RELIEF), "a plain mesh decal");
    assert!(!binds([0.0108, 0.0108, 0.0092], PAINT, RELIEF), "it crosses the relief face");
    assert!(!binds([-0.0005; 3], PAINT, RELIEF), "the lift draws it over the host");
    assert!(binds([-0.002; 3], PAINT, RELIEF), "the host covers it");
    assert!(binds([0.0105; 3], PAINT, RELIEF), "it lies over the relief face");
    assert!(!binds([0.00998; 3], PAINT, RELIEF), "0.02 mm under the relief face (WOR-3597)");
    assert!(binds([0.01; 3], PAINT, RELIEF), "in the plane of the relief face (WOR-3597)");
    assert!(binds([0.0095; 3], ("Illum", ""), RELIEF), "not a decal");
    assert!(binds([0.0095; 3], PAINT, ("MeshDecal", "%STENCIL_MAP%PARALLAX_OCCLUSION_MAPPING")), "not relief only");
}

/// WOR-3874: the decal offset moves a corner along its vertex normal. A card with
/// corners on bevels rises less than flat relief, so the copy is drawn over a card
/// that lies just above the relief.
#[test]
fn a_relief_face_binds_no_host_under_a_card_that_rises_less() {
    let binds = |z: f32, bevel: bool| {
        let (mut mesh, mut materials) = colour_decal_scene([z; 3], ("Illum", "%DECAL%DECAL_OPACITY_MAP"), ("MeshDecal", POM));
        let mut slots = vec![0, 0, 1, 2, 3];
        if bevel {
            // Three sides that go down from the edges of the card to one point.
            mesh.positions.push([0.33, 1.14, z - 0.05]);
            mesh.indices.extend([11, 10, 13, 12, 11, 13, 10, 12, 13]);
            mesh.uvs.as_mut().unwrap().push([0.0; 2]);
            mesh.secondary_uvs.as_mut().unwrap().push([0.0; 2]);
            mesh.colors.as_mut().unwrap().push([0; 4]);
            mesh.submeshes.last_mut().unwrap().num_indices += 9;
            slots.extend([3; 3]);
        }
        materials.as_mut().unwrap().materials[3].decal_alpha = alpha_map(|_, _| 255);
        !plan_split(&mesh, &materials, &slots, 4, None).unwrap().split_slots.is_empty()
    };
    assert!(binds(0.0101, false), "a flat card 0.1 mm over the relief stays over it");
    assert!(!binds(0.0101, true), "with bevels it is drawn under the relief");
    assert!(binds(0.017, true), "further over the relief than the largest lift");
}

/// WOR-3597: an opaque light in the mesh of the relief is a host. The relief on
/// it takes it, and the copy glows; relief that takes another host hides it.
#[test]
fn a_relief_face_on_a_light_takes_the_light_as_host() {
    let host = |relief: f32, light: f32| {
        let (mut mesh, _) = colour_decal_scene([light; 3], ("Illum", ""), ("MeshDecal", POM));
        mesh.indices[6..9].iter().for_each(|&vertex| mesh.positions[vertex as usize][2] = relief);
        let plan = plan_split(&mesh, &light_mtl(GLOW), &[0, 0, 1, 2, 3], 4, None).unwrap();
        plan.split_slots.first().map(|&(_, host)| host)
    };
    assert_eq!(host(0.01, 0.007), Some(3), "the light under the relief");
    assert_eq!(host(0.01, 0.012), Some(3), "just above it, and nearer than the surface below");
    assert_eq!(host(0.01, -0.0005), Some(0), "0.5 mm under the host, which hides it already");
    assert_eq!(host(0.002, 0.005), Some(3), "above it, and the surface below is nearer: a copy of that one would hide it");
}

/// [`colour_decal_scene`] with a small quad (0.1 x 0.05) in slot 3, inside the
/// relief face and 0.1 mm over it.
fn small_light_scene() -> Mesh {
    let light = [[0.25, 1.05], [0.35, 1.05], [0.35, 1.1], [0.25, 1.1]];
    let (mut mesh, _) = colour_decal_scene([0.0101; 3], ("Illum", ""), ("MeshDecal", POM));
    mesh.positions.truncate(10);
    mesh.positions.extend(light.map(|[x, y]| [x, y, 0.0101]));
    mesh.indices.truncate(12);
    mesh.indices.extend([10, 11, 12, 10, 12, 13]);
    mesh.submeshes.last_mut().unwrap().num_indices = 6;
    for uvs in [&mut mesh.uvs, &mut mesh.secondary_uvs] {
        uvs.as_mut().unwrap().push([0.0; 2]);
    }
    mesh.colors.as_mut().unwrap().push([0; 4]);
    mesh
}

/// WOR-3643: a small light inside a relief face meets no edge of it, so no border
/// run cuts the face. The face is cut through the light, and the light then gets
/// parts of its own, which take it as host; the rest keeps the surface beside it.
#[test]
fn a_small_light_inside_a_relief_face_gets_its_own_parts() {
    let split = |attributes: &str| {
        let mut mesh = small_light_scene();
        let materials = light_mtl(attributes);
        let parts = super::decal_host_split::split_decal_faces_at_host_borders(&mut mesh, &materials, false);
        let again = super::decal_host_split::split_decal_faces_at_host_borders(&mut mesh.clone(), &materials, false);
        assert!(again.is_none(), "a second split cuts nothing");
        let mut slots = vec![0; mesh.indices.len() / 3];
        for submesh in &mesh.submeshes {
            slots[submesh.first_index as usize / 3..][..submesh.num_indices as usize / 3].fill(submesh.material_id as i32);
        }
        let plan = plan_split(&mesh, &materials, &slots, 4, parts.as_deref()).unwrap();
        // The area of the relief on each host, and whether each face on the light lies in it.
        let mut areas = std::collections::BTreeMap::new();
        for face in (0..slots.len()).filter(|&face| slots[face] == 1) {
            let [a, b, c] = [0, 1, 2].map(|k| mesh.positions[mesh.indices[face * 3 + k] as usize]);
            let host = plan.host_slots[plan.material_indices[face] as usize];
            *areas.entry(host).or_insert(0.0) += 0.5 * ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]));
            let on_light = [a, b, c].iter().all(|p| p[0] > 0.2499 && p[0] < 0.3501 && p[1] > 1.0499 && p[1] < 1.1001);
            assert_eq!(on_light && host != 0, host == 3, "face {face}: {a:?} {b:?} {c:?}");
        }
        areas
    };
    let areas = split(GLOW);
    assert!((areas[&3] - 0.005).abs() < 1e-6 && (areas[&0] - 0.075).abs() < 1e-6, "{areas:?}");
    assert_eq!(split(r#"Shader="Illum""#).len(), 1, "a surface that does not glow does not cut the face");
}

/// WOR-3725: a glow card blends (additive, or an opacity below 1), so it is no
/// host. A copy of the surface below hides one that lies under the relief. One
/// over the relief is lifted with it, so the relief keeps its copy.
#[test]
fn a_relief_face_over_a_light_that_blends_binds_no_host() {
    let host = |attributes: &str, opacity: f32, light: f32| {
        let (mesh, _) = colour_decal_scene([light; 3], ("Illum", ""), ("MeshDecal", POM));
        let mut materials = light_mtl(attributes);
        materials.as_mut().unwrap().materials[3].opacity = opacity;
        assert!(materials.as_ref().unwrap().materials[3].draws_blended());
        let plan = plan_split(&mesh, &materials, &[0, 0, 1, 2, 3], 4, None).unwrap();
        plan.split_slots.first().map(|&(_, host)| host)
    };
    const ADDITIVE: &str = r#"Shader="Illum" Glow="0.05" MtlFlags="4""#;
    assert_eq!(host(GLOW, 0.98, 0.0096), None, "0.4 mm under the relief");
    assert_eq!(host(GLOW, 0.19, 0.0103), Some(0), "0.3 mm over it: the lift takes the light along");
    assert_eq!(host(ADDITIVE, 1.0, 0.0115), Some(0), "additive");
    assert_eq!(host(ADDITIVE, 1.0, 0.0096), None, "additive, under the relief");
    assert_eq!(host(GLOW, 0.19, 0.017), Some(0), "above the lifted relief");
    assert_eq!(host(GLOW, 0.19, -0.0005), Some(0), "under the host");
    assert_eq!(host(r#"Shader="Illum""#, 0.19, 0.0103), Some(0), "no glow");
}

/// WOR-3725: the border of a light that blends cuts the relief face, so the part over the light can
/// be clear and the relief beside it stays.
#[test]
fn a_light_that_blends_is_cut_out_of_a_relief_face() {
    let split = |attributes: &str| {
        let mut mesh = small_light_scene();
        let mut materials = light_mtl(attributes);
        materials.as_mut().unwrap().materials[3].opacity = 0.19;
        super::decal_host_split::split_decal_faces_at_host_borders(&mut mesh, &materials, false)?;
        let again = super::decal_host_split::split_decal_faces_at_host_borders(&mut mesh.clone(), &materials, false);
        assert!(again.is_none(), "a second split cuts nothing");
        let relief = &mesh.submeshes[mesh.submeshes.iter().position(|submesh| submesh.material_id == 1).unwrap()];
        let range = relief.first_index as usize..(relief.first_index + relief.num_indices) as usize;
        // The area of the relief on the light and beside it.
        let mut areas = [0.0f32; 2];
        for corners in mesh.indices[range].chunks_exact(3) {
            let [a, b, c] = [0, 1, 2].map(|k| mesh.positions[corners[k] as usize]);
            let on_light = [a, b, c].iter().all(|p| p[0] > 0.2499 && p[0] < 0.3501 && p[1] > 1.0499 && p[1] < 1.1001);
            areas[usize::from(!on_light)] += 0.5 * ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]));
        }
        Some(areas)
    };
    let [on, beside] = split(GLOW).expect("the light cuts the face");
    assert!((on - 0.005).abs() < 1e-6 && (beside - 0.075).abs() < 1e-6, "{on} {beside}");
    assert_eq!(split(r#"Shader="Illum""#), None, "no glow");
}

/// WOR-3643: the UVs and vertex colours of a light can change from triangle to
/// triangle (a ring that glows along its middle). A copy with those of one triangle
/// is then dark or too bright, so a part where most of it is wrong has no host.
#[test]
fn a_relief_face_that_would_not_look_like_the_light_binds_no_host() {
    const DARK: [u8; 4] = [0, 0, 0, 255];
    const BLUE: [u8; 4] = [20, 80, 200, 255];
    // Three triangles of a light about `P`, just above the relief, fill its
    // outline `A B C`; the first is under its centre. (Place, UV, colour.)
    const A: [f32; 2] = [0.2, 1.0];
    const B: [f32; 2] = [0.6, 1.0];
    const C: [f32; 2] = [0.2, 1.4];
    const P: [f32; 2] = [0.33, 1.14];
    let host = |flags: &str, uv: &dyn Fn(usize, [f32; 2]) -> [f32; 2], color: &dyn Fn([f32; 2]) -> [u8; 4]| {
        let (mut mesh, _) = colour_decal_scene([0.0101; 3], ("Illum", ""), ("MeshDecal", POM));
        let light = [A, B, P, B, C, P, C, A, P];
        mesh.positions.truncate(10);
        mesh.positions.extend(light.map(|[x, y]| [x, y, 0.0101]));
        mesh.indices.truncate(12);
        mesh.indices.extend(10..19);
        mesh.submeshes.last_mut().unwrap().num_indices = 9;
        for uvs in [&mut mesh.uvs, &mut mesh.secondary_uvs] {
            uvs.as_mut().unwrap().truncate(10);
            uvs.as_mut().unwrap().extend(light.iter().enumerate().map(|(corner, &place)| uv(corner / 3, place)));
        }
        mesh.colors.as_mut().unwrap().truncate(10);
        mesh.colors.as_mut().unwrap().extend(light.map(color));
        let materials = light_mtl(&format!(r#"{GLOW} StringGenMask="{flags}""#));
        let plan = plan_split(&mesh, &materials, &[0, 0, 1, 2, 3, 3, 3], 4, None).unwrap();
        plan.split_slots.first().map(|&(_, host)| host)
    };
    let flat = |_: usize, place: [f32; 2]| place;
    let all_blue = |_: [f32; 2]| BLUE;
    let middle_blue = |place: [f32; 2]| if place == P { BLUE } else { DARK };
    assert_eq!(host("%VERTCOLORS", &flat, &all_blue), Some(3), "one UV map and one colour");
    assert_eq!(host("", &|triangle, [u, v]| [u + 0.3 * triangle as f32, v], &all_blue), None, "other UVs on two of the three triangles");
    assert_eq!(host("", &|triangle, [u, v]| [u + triangle as f32, v], &all_blue), Some(3), "whole repeats away: the same texels");
    assert_eq!(host("%VERTCOLORS", &flat, &middle_blue), None, "the corners of the relief are dark, the light is not");
    assert_eq!(host("", &flat, &middle_blue), Some(3), "a light that does not read the vertex colour");
}

/// WOR-4195: the hull under a lamp can be another object, so the lamp is the only
/// host of its mesh. A relief face beside it, or mostly beside it, does not take it:
/// the copy would glow where there is no light (the hull lamps of the Terrapin).
#[test]
fn a_relief_face_beside_a_light_does_not_take_it() {
    // The relief and the light have one outline, 0.4 wide; the light lies `x` beside the relief.
    let host = |x: f32| {
        let (mut mesh, _) = colour_decal_scene([0.0101; 3], ("Illum", ""), ("MeshDecal", POM));
        mesh.indices[..6].iter().for_each(|&vertex| mesh.positions[vertex as usize][2] = -100.0);
        mesh.indices[12..15].iter().for_each(|&vertex| mesh.positions[vertex as usize][0] += x);
        let plan = plan_split(&mesh, &light_mtl(GLOW), &[0, 0, 1, 2, 3], 4, None).unwrap();
        plan.split_slots.first().map(|&(_, host)| host)
    };
    assert_eq!(host(0.0), Some(3), "on the light");
    assert_eq!(host(0.41), None, "beside it");
    assert_eq!(host(0.2), None, "a quarter of the face is on it");
}

/// WOR-3597: the relief's own alpha is read when the mesh has a light and no
/// colour decal, on any node; without both there is nothing to hide.
#[test]
fn the_relief_alpha_is_read_for_a_light() {
    let read = |attributes: &str| {
        let (mut mesh, _) = colour_decal_scene([0.007; 3], ("Illum", ""), ("MeshDecal", POM));
        mesh.submeshes.last_mut().unwrap().node_parent_index = 1;
        super::decal_paint::alpha_materials(&mesh, &light_mtl(attributes).unwrap())
    };
    assert_eq!(read(GLOW), vec![1]);
    assert_eq!(read(r#"Shader="Illum""#), Vec::<usize>::new(), "no glow");
}

/// An opaque light for [`light_mtl`].
const GLOW: &str = r#"Shader="Illum" Glow="0.05""#;

/// An NMC node that stands at `x` in its parent.
fn node(parent_index: Option<u16>, x: f32) -> crate::nmc::NmcNode {
    crate::nmc::NmcNode {
        name: String::new(),
        parent_index,
        world_to_bone: crate::NMC_IDENTITY,
        bone_to_world: [[1.0, 0.0, 0.0, x], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]],
        scale: [1.0; 3],
        geometry_type: 0,
        properties: HashMap::new(),
    }
}

/// WOR-3597: each NMC node is its own object, and the light of one node can lie
/// under the relief of another: the light is found in the space of the relief.
/// A surface that does not glow, or a light the host covers, changes nothing.
#[test]
fn a_relief_face_over_a_light_of_another_node_binds_no_host() {
    // The light sits 5 m along x in its own node, which stands at `x`.
    let binds = |attributes: &str, x: f32, z: f32| {
        let (mut mesh, _) = colour_decal_scene([z; 3], ("Illum", ""), ("MeshDecal", POM));
        mesh.submeshes.last_mut().unwrap().node_parent_index = 1;
        mesh.positions[10..].iter_mut().for_each(|position| position[0] += 5.0);
        let materials = light_mtl(attributes);
        let nmc = NodeMeshCombo { nodes: vec![node(None, 2.0), node(Some(0), x)], material_indices: vec![0, 0] };
        let covers = super::decal_paint::NodeCovers::new(&mesh, &materials, &nmc);
        let (body, _) = mesh.subset(&[0, 1, 2]);
        let plan = plan_node_split(&body, &materials, &[0, 0, 1, 2], 3, None, Some((&covers, 0))).unwrap();
        !plan.split_slots.is_empty()
    };
    assert!(!binds(GLOW, -5.0, 0.007), "the light is under the relief");
    assert!(binds(GLOW, 0.0, 0.007), "the light is beside it");
    assert!(!binds(r#"Shader="Illum" MtlFlags="32768" Emissive="1,1,1""#, -5.0, 0.007), "a linked glow");
    assert!(!binds(GLOW, -5.0, 0.012), "above the relief: the lift draws the copy over it");
    assert!(binds(GLOW, -5.0, 0.017), "above the lifted relief");
    assert!(binds(r#"Shader="Illum" MtlFlags="32768" Emissive="0,0,0""#, -5.0, 0.007), "no glow");
    assert!(binds(GLOW, -5.0, -0.0005), "0.5 mm under the host: the offset does not lift a light");
}

/// The materials of [`colour_decal_scene`] with `attributes` on slot 3.
fn light_mtl(attributes: &str) -> Option<MtlFile> {
    let xml = format!(
        r#"<Material><SubMaterials><Material Name="host" Shader="HardSurface" Opacity="1"/><Material Name="relief" Shader="MeshDecal" Opacity="1" StringGenMask="{POM}"/><Material Name="glass" Shader="GlassPBR" Opacity="1"/><Material Name="light" Opacity="1" {attributes}/></SubMaterials></Material>"#
    );
    Some(crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).unwrap())
}

/// WOR-3402: a tint mask in `TexSlot6` is no colour of its own with the relief
/// bit of `MtlFlags` (WOR-3325), so such a relief decal follows the same rule.
#[test]
fn a_tint_masked_relief_face_over_a_colour_decal_binds_no_host() {
    let binds = |flags: u32| {
        let (mesh, _) = colour_decal_scene([0.0095; 3], ("MeshDecal", ""), ("MeshDecal", POM));
        let xml = format!(
            r#"<Material><SubMaterials><Material Name="host" Shader="HardSurface" Opacity="1"/><Material Name="relief" Shader="MeshDecal" Opacity="1" MtlFlags="{flags}" StringGenMask="{POM}"><Textures><Texture Map="TexSlot1" File="relief.tif"/><Texture Map="TexSlot6" File="tint.tif"/></Textures></Material><Material Name="glass" Shader="GlassPBR" Opacity="1"/><Material Name="paint" Shader="MeshDecal" Opacity="1"/></SubMaterials></Material>"#
        );
        let mut materials = Some(crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).unwrap());
        materials.as_mut().unwrap().materials[3].decal_alpha = alpha_map(|_, _| 255);
        !plan_split(&mesh, &materials, &[0, 0, 1, 2, 3], 4, None).unwrap().split_slots.is_empty()
    };
    assert!(!binds(0x2000_0000), "the relief bit: relief only");
    assert!(binds(0), "no relief bit: the tint mask is a colour signal");
}

/// WOR-3528: an Illum relief decal follows the same rule as a `MeshDecal` one.
/// The relief bit of `MtlFlags` tells it from an Illum decal with its own colour.
#[test]
fn an_illum_relief_face_over_a_colour_decal_binds_no_host() {
    let binds = |flags: u32, z: f32| {
        let (mesh, _) = colour_decal_scene([z; 3], ("MeshDecal", ""), ("MeshDecal", POM));
        let xml = format!(
            r#"<Material><SubMaterials><Material Name="host" Shader="HardSurface" Opacity="1"/><Material Name="relief" Shader="Illum" Opacity="1" MtlFlags="{flags}" StringGenMask="%DECAL{POM}"><Textures><Texture Map="TexSlot1" File="relief.tif"/></Textures></Material><Material Name="glass" Shader="GlassPBR" Opacity="1"/><Material Name="paint" Shader="MeshDecal" Opacity="1"/></SubMaterials></Material>"#
        );
        let mut materials = Some(crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).unwrap());
        materials.as_mut().unwrap().materials[3].decal_alpha = alpha_map(|_, _| 255);
        !plan_split(&mesh, &materials, &[0, 0, 1, 2, 3], 4, None).unwrap().split_slots.is_empty()
    };
    assert!(!binds(0x2000_0000, 0.0095), "the relief bit: relief only");
    assert!(binds(0x2000_0000, -0.002), "the host covers the paint");
    assert!(binds(0, 0.0095), "no relief bit: a decal with its own colour");
}

/// WOR-3538: an Illum relief decal without parallax (a seat stitch: a white
/// `Diffuse`, all of its shape in the normal map) binds the surface under it. A
/// decal with its own colour or a glow does not.
#[test]
fn an_illum_relief_face_without_parallax_binds_its_host() {
    let splits = |attributes: &str| {
        let xml = format!(
            r#"<Material><SubMaterials><Material Name="host" Shader="HardSurface" Opacity="1"/><Material Name="stitch" Shader="Illum" Opacity="1" StringGenMask="%DECAL" {attributes}/><Material Name="glass" Shader="GlassPBR" Opacity="1"/></SubMaterials></Material>"#
        );
        let materials = Some(crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).unwrap());
        plan_split(&scene(), &materials, &[0, 0, 1, 2], 3, None).map(|plan| plan.split_slots)
    };
    assert_eq!(splits(r#"MtlFlags="536870912""#), Some(vec![(1, 0)]), "the relief bit");
    assert_eq!(splits(""), None, "no relief bit: a colour decal");
    assert_eq!(splits(r#"MtlFlags="536870912" Emissive="0,1,0""#), None, "a glow");
}

/// WOR-3538: a relief decal without parallax is no painted marking, so relief
/// over it keeps its host; over a marking it has no host itself.
#[test]
fn an_illum_relief_decal_without_parallax_follows_the_painted_markings_rule() {
    // Slot 1 is the upper decal (z = 0.01), slot 3 the lower one (z = 0.0095).
    let upper_binds = |upper: &str, lower: &str| {
        let (mesh, _) = colour_decal_scene([0.0095; 3], ("MeshDecal", ""), ("MeshDecal", POM));
        let decal = |name: &str, attributes: &str| {
            format!(r#"<Material Name="{name}" Opacity="1" {attributes}><Textures><Texture Map="TexSlot1" File="{name}.tif"/></Textures></Material>"#)
        };
        let xml = format!(
            r#"<Material><SubMaterials><Material Name="host" Shader="HardSurface" Opacity="1"/>{}<Material Name="glass" Shader="GlassPBR" Opacity="1"/>{}</SubMaterials></Material>"#,
            decal("upper", upper),
            decal("lower", lower),
        );
        let mut materials = Some(crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).unwrap());
        materials.as_mut().unwrap().materials[3].decal_alpha = alpha_map(|_, _| 255);
        plan_split(&mesh, &materials, &[0, 0, 1, 2, 3], 4, None).unwrap().split_slots.contains(&(1, 0))
    };
    const STITCH: &str = r#"Shader="Illum" MtlFlags="536870912" StringGenMask="%DECAL""#;
    const PRINT: &str = r#"Shader="Illum" StringGenMask="%DECAL""#;
    const RELIEF: &str = r#"Shader="MeshDecal" StringGenMask="%PARALLAX_OCCLUSION_MAPPING""#;
    assert!(!upper_binds(STITCH, PRINT), "a stitch over a marking");
    assert!(!upper_binds(RELIEF, PRINT), "relief over a marking");
    assert!(upper_binds(RELIEF, STITCH), "relief over a stitch");
}

/// WOR-3323: only paint that the relief covers counts. A vent in the empty
/// middle of a painted ring keeps its host, and so does one over dirt streaks.
#[test]
fn a_relief_face_over_no_paint_keeps_its_host() {
    let binds = |relief, colour| {
        let (mut mesh, mut materials) = colour_decal_scene([0.0095; 3], ("MeshDecal", ""), ("MeshDecal", POM));
        // The colour decal has the UVs of the relief face over it.
        mesh.uvs.as_mut().unwrap()[10..].copy_from_slice(&[[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]);
        let subs = &mut materials.as_mut().unwrap().materials;
        (subs[1].decal_alpha, subs[3].decal_alpha) = (relief, colour);
        !plan_split(&mesh, &materials, &[0, 0, 1, 2, 3], 4, None).unwrap().split_slots.is_empty()
    };
    let left = |x: u32, _: u32| if x < 30 { 255 } else { 0 };
    let right = |x: u32, _: u32| if x < 30 { 0 } else { 255 };
    assert!(!binds(None, alpha_map(left)), "paint under a part of the relief");
    assert!(!binds(alpha_map(left), alpha_map(left)), "paint under what the relief covers");
    assert!(binds(alpha_map(right), alpha_map(left)), "the relief is empty where the paint is");
    assert!(binds(None, alpha_map(|_, _| 0)), "no paint");
    assert!(binds(None, alpha_map(|_, y| if y % 4 == 0 { 255 } else { 180 })), "dirt: mostly translucent");
    assert!(binds(None, alpha_map(|x, _| if x < 1 { 255 } else { 0 })), "it only touches the edge of the paint");
    assert!(binds(None, None), "the map was not read");
}

/// The relief face of [`colour_decal_scene`] with the alpha `relief`, 3 mm over
/// a light or 0.5 mm over paint in slot 3: whether it binds the host below.
fn relief_binds(over_light: bool, relief: impl Fn(u32, u32) -> u8, cover: impl Fn(u32, u32) -> u8) -> bool {
    let z = if over_light { 0.007 } else { 0.0095 };
    let (mut mesh, mut materials) = colour_decal_scene([z; 3], ("MeshDecal", ""), ("MeshDecal", POM));
    mesh.uvs.as_mut().unwrap()[10..].copy_from_slice(&[[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]);
    if over_light {
        materials = light_mtl(r#"Shader="Illum" Glow="0.05" StringGenMask="%DECAL""#);
    }
    let subs = &mut materials.as_mut().unwrap().materials;
    (subs[1].decal_alpha, subs[3].decal_alpha) = (alpha_map(relief), alpha_map(cover));
    !plan_split(&mesh, &materials, &[0, 0, 1, 2, 3], 4, None).unwrap().split_slots.is_empty()
}

/// WOR-3629: the copy of the host is drawn wherever the relief's alpha is above
/// 0, so over a light any alpha counts (the seat controls of the Valkyrie).
#[test]
fn a_faint_relief_face_over_a_light_binds_no_host() {
    let left = |x: u32, _: u32| if x < 30 { 255 } else { 0 };
    assert!(!relief_binds(true, |_, _| 10, |_, _| 255), "faint everywhere");
    assert!(!relief_binds(true, |x, _| if x < 30 { 10 } else { 255 }, left), "the soft rim of a strong relief");
    assert!(relief_binds(true, |x, _| if x < 30 { 0 } else { 255 }, left), "clear over the light");
    assert!(relief_binds(true, |_, _| 0, |_, _| 255), "a clear stamp draws nothing");
}

/// WOR-3629: over paint a faint relief counts from half its strongest alpha (the
/// red bars on the nose of the Valkyrie). The soft rim of a strong relief does
/// not count, or its large nose decals would lose their lines.
#[test]
fn a_faint_relief_face_over_paint_binds_no_host() {
    let left = |x: u32, _: u32| if x < 30 { 255 } else { 0 };
    let rim = |faint: u8, strong: u8| move |x: u32, _: u32| if x < 30 { faint } else { strong };
    assert!(!relief_binds(false, |_, _| 60, |_, _| 255), "faint everywhere");
    assert!(!relief_binds(false, rim(30, 60), left), "half the strongest alpha");
    assert!(relief_binds(false, rim(29, 60), left), "less than half of it: the rim of a faint relief");
    assert!(relief_binds(false, rim(100, 255), left), "the rim of a strong relief");
    assert!(relief_binds(false, |_, _| 0, |_, _| 255), "a clear stamp draws nothing");
}

/// WOR-3629: a wide faint part of the stamp does not thin out what its strong
/// part hides: 4 of the 31 strong samples, but under 3 % of all 136.
#[test]
fn a_faint_part_does_not_thin_out_what_the_strong_part_hides() {
    let corner = |x: u32, y: u32| if x < 10 && y < 10 { 255 } else { 0 };
    assert!(!relief_binds(true, |x, _| if x < 10 { 255 } else { 10 }, corner), "over a light");
    assert!(!relief_binds(false, |x, _| if x < 10 { 200 } else { 110 }, corner), "over paint");
}

/// WOR-3494: a name that comes from the palette is paint. Where the palettes
/// are not known, it is paint on its whole card.
#[test]
fn a_relief_face_over_a_palette_stencil_binds_no_host() {
    let binds = |mask: &str, slot: &str, path: &str| {
        let (mesh, mut materials) = colour_decal_scene([0.0095; 3], ("MeshDecal", mask), ("MeshDecal", POM));
        materials.as_mut().unwrap().materials[3].texture_slots.push(crate::mtl::TextureSlotBinding {
            slot: slot.into(),
            path: path.into(),
            is_virtual: path.starts_with('$'),
        });
        !plan_split(&mesh, &materials, &[0, 0, 1, 2, 3], 4, None).unwrap().split_slots.is_empty()
    };
    assert!(!binds("%STENCIL_MAP", "TexSlot7", "$TintPaletteDecal"), "the name of the palette");
    assert!(binds("%STENCIL_MAP", "TexSlot1", "$RenderToTexture"), "another virtual texture");
    assert!(binds("", "TexSlot7", "$TintPaletteDecal"), "the shader reads no stencil");
}

/// WOR-3692: the card is paint only where the picture of one of the ship's
/// palettes has some (the bolt on the wing of the F7C Hornet).
#[test]
fn a_relief_face_over_an_empty_part_of_a_palette_card_keeps_its_host() {
    // The card shows the left half of its picture under the relief face.
    let binds_with = |pictures: Option<&[&str]>, tiling: &str| {
        let (mut mesh, mut materials) = colour_decal_scene([0.0095; 3], ("MeshDecal", "%STENCIL_MAP"), ("MeshDecal", POM));
        mesh.uvs.as_mut().unwrap()[10..].copy_from_slice(&[[0.0, 0.0], [0.4, 0.0], [0.0, 1.0]]);
        let card = &mut materials.as_mut().unwrap().materials[3];
        card.texture_slots.push(crate::mtl::TextureSlotBinding {
            slot: "TexSlot7".into(),
            path: "$TintPaletteDecal".into(),
            is_virtual: true,
        });
        card.public_params.push(crate::mtl::PublicParam { name: "StencilTiling".into(), value: tiling.into() });
        let pictures = pictures.map(|paths| paths.iter().map(|path| path.to_string()).collect());
        // Paint in the blue mask of one half; the alpha of a mask says nothing.
        let read = |path: &str| {
            let painted = |x: u32| match path {
                "left" => x < 2,
                "right" => x >= 2,
                _ => false,
            };
            let pixels = (0..4 * 4).flat_map(|i| [0, 0, if painted(i % 4) { 200 } else { 100 }, 255]).collect();
            (path != "missing").then_some((4, 4, pixels))
        };
        super::decal_paint::set_decal_alpha(&mut Default::default(), &mesh, &mut materials, pictures.as_ref(), read);
        !plan_split(&mesh, &materials, &[0, 0, 1, 2, 3], 4, None).unwrap().split_slots.is_empty()
    };
    let binds = |pictures: &[&str]| binds_with(Some(pictures), "1");
    assert!(binds(&["right"]), "the picture is empty under the relief");
    assert!(binds(&[]), "no palette has a picture");
    assert!(!binds(&["left"]), "paint under the relief");
    assert!(!binds(&["left", "right"]), "one of two palettes has paint there");
    assert!(!binds(&["missing", "right"]), "a picture that does not read");
    assert!(!binds_with(None, "1"), "the palettes are not known");
    assert!(!binds_with(Some(&["right"]), "2"), "a repeated picture is not read");
}

/// WOR-3323: one stamp of the relief atlas gets one look. The second triangle
/// of the vent is not over the paint, and still keeps its slot; a second vent
/// that only touches the first (other UVs) keeps its host.
#[test]
fn a_relief_stamp_is_decided_as_one() {
    let plan = |uvs: [[f32; 2]; 3]| {
        let (mut mesh, mut materials) = colour_decal_scene([0.0095; 3], ("MeshDecal", ""), ("MeshDecal", POM));
        materials.as_mut().unwrap().materials[3].decal_alpha = alpha_map(|_, _| 255);
        mesh.positions.extend([[0.6, 1.0, 0.01], [0.6, 1.4, 0.01], [0.2, 1.4, 0.01]]);
        mesh.indices.extend([13, 14, 15]);
        mesh.uvs.as_mut().unwrap().extend(uvs);
        mesh.secondary_uvs.as_mut().unwrap().extend([[0.0; 2]; 3]);
        mesh.colors.as_mut().unwrap().extend([[0; 4]; 3]);
        mesh.submeshes.push(submesh(1, 5, 1));
        plan_split(&mesh, &materials, &[0, 0, 1, 2, 3, 1], 4, None).unwrap().material_indices
    };
    assert_eq!(plan([[1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]), vec![0, 0, 1, 2, 3, 1]);
    assert_eq!(plan([[0.5, 0.0], [0.5, 0.5], [0.0, 0.5]]), vec![0, 0, 1, 2, 3, 4]);
}

/// WOR-3323, WOR-3239: the decal offset draws a face stored just under a
/// surface over it, so that surface is its host and not the one below. The
/// limit is the lift of a large hull (WOR-3532).
#[test]
fn a_surface_just_above_the_face_is_its_host() {
    // The paint `above` the face, another surface `below` it, a colour decal `marking` under it.
    let host_of = |above: f32, below: f32, marking: Option<f32>| {
        let (mut mesh, _) = colour_decal_scene([0.01 - marking.unwrap_or(-0.1); 3], ("MeshDecal", ""), ("MeshDecal", POM));
        for p in &mut mesh.positions[..4] {
            p[2] = 0.01 + above;
        }
        let z = 0.01 - below;
        mesh.positions.extend([[0.0, 0.0, z], [2.0, 0.0, z], [2.0, 2.0, z], [0.0, 2.0, z]]);
        mesh.indices.extend([13, 14, 15, 13, 15, 16]);
        mesh.uvs.as_mut().unwrap().extend([[0.0; 2]; 4]);
        mesh.secondary_uvs.as_mut().unwrap().extend([[0.0; 2]; 4]);
        mesh.colors.as_mut().unwrap().extend([[0; 4]; 4]);
        mesh.submeshes.push(submesh(4, 5, 2));
        let mut materials =
            mtl(&[("HardSurface", ""), ("MeshDecal", POM), ("GlassPBR", ""), ("MeshDecal", ""), ("HardSurface", "")]);
        materials.as_mut().unwrap().materials[3].decal_alpha = alpha_map(|_, _| 255);
        plan_split(&mesh, &materials, &[0, 0, 1, 2, 3, 4, 4], 5, None).unwrap().split_slots
    };
    assert_eq!(host_of(0.0005, 0.005, None), vec![(1, 0)], "0.5 mm above, nearer than the one below");
    assert_eq!(host_of(0.0005, 0.0002, None), vec![(1, 0)], "the one below is nearer, but a copy of it would hide the paint");
    assert_eq!(host_of(0.00125, 0.126, None), vec![(1, 0)], "1.25 mm above, a part of the frame far below");
    assert_eq!(host_of(0.006, 0.126, None), vec![(1, 4)], "farther above than the lift");
    assert_eq!(host_of(0.00125, 0.126, Some(0.0005)), vec![], "the lift draws a marking over that paint too");
}

/// WOR-3532: a surface 1 to 5 mm above the face that crosses only a small part
/// of it is not its host; within 1 mm it is, as before.
#[test]
fn a_narrow_surface_above_the_face_is_not_its_host() {
    // A strip `above` the face from x = 0.3 to `right`: over the centre of the face (x = 0.33).
    let host_below = |below: f32, above: f32, right: f32| {
        let mut mesh = scene();
        for p in &mut mesh.positions[..4] {
            p[2] = 0.01 - below;
        }
        let z = 0.01 + above;
        mesh.positions.extend([[0.3, 0.9, z], [right, 0.9, z], [right, 1.5, z], [0.3, 1.5, z]]);
        mesh.indices.extend([10, 11, 12, 10, 12, 13]);
        mesh.uvs.as_mut().unwrap().extend([[0.0; 2]; 4]);
        mesh.secondary_uvs.as_mut().unwrap().extend([[0.0; 2]; 4]);
        mesh.colors.as_mut().unwrap().extend([[0; 4]; 4]);
        mesh.submeshes.push(submesh(3, 4, 2));
        let materials = mtl(&[("HardSurface", ""), ("MeshDecal", POM), ("GlassPBR", ""), ("HardSurface", "")]);
        plan_split(&mesh, &materials, &[0, 0, 1, 2, 3, 3], 4, None).unwrap().split_slots
    };
    let host_of = |above: f32, right: f32| host_below(0.01, above, right);
    assert_eq!(host_of(0.00125, 0.36), vec![(1, 0)], "most of the face lies over the surface below");
    assert_eq!(host_of(0.00125, 0.7), vec![(1, 3)], "most of the face lies under the strip");
    assert_eq!(host_of(0.0005, 0.36), vec![(1, 3)], "within the smallest lift the centre decides");
    // WOR-3636: also a strip that is farther from the face than the surface below.
    assert_eq!(host_below(0.0002, 0.0005, 0.36), vec![(1, 0)], "the face lies on the surface below");
    assert_eq!(host_below(0.0002, 0.0005, 0.7), vec![(1, 3)], "most of it shows the strip");
}

/// WOR-3636: two surfaces lie over the face within the lift. The decal is drawn
/// over both, so its host is the top one, which shows without it (the red bars
/// on the nose of the Valkyrie: paint 0.06 mm and a bar 1.7 mm above the relief).
#[test]
fn the_top_surface_within_the_lift_is_the_host() {
    // The paint `paint` above the face (below it when negative), a bar `bar` above the face.
    let host_of = |paint: f32, bar: f32| {
        let mut mesh = scene();
        for p in &mut mesh.positions[..4] {
            p[2] = 0.01 + paint;
        }
        let z = 0.01 + bar;
        mesh.positions.extend([[0.0, 0.0, z], [2.0, 0.0, z], [2.0, 2.0, z], [0.0, 2.0, z]]);
        mesh.indices.extend([10, 11, 12, 10, 12, 13]);
        mesh.uvs.as_mut().unwrap().extend([[0.0; 2]; 4]);
        mesh.secondary_uvs.as_mut().unwrap().extend([[0.0; 2]; 4]);
        mesh.colors.as_mut().unwrap().extend([[0; 4]; 4]);
        mesh.submeshes.push(submesh(3, 4, 2));
        let materials = mtl(&[("HardSurface", ""), ("MeshDecal", POM), ("GlassPBR", ""), ("Illum", "")]);
        plan_split(&mesh, &materials, &[0, 0, 1, 2, 3, 3], 4, None).unwrap().split_slots
    };
    assert_eq!(host_of(0.00006, 0.0017), vec![(1, 3)], "both above the face");
    assert_eq!(host_of(-0.0002, 0.0017), vec![(1, 3)], "the paint is nearer, below the face");
    assert_eq!(host_of(0.00006, 0.006), vec![(1, 0)], "the bar is farther above than the lift");
}

/// WOR-3553: the paint can pass over the centre of a flat decal just out of the
/// lift's reach. A host far below the centre gives way to the surface of the larger
/// share of the face; one within the lift is under the decal, and the centre decides.
#[test]
fn a_far_surface_below_the_centre_is_no_host_when_paint_carries_the_face() {
    // Paint 2 mm above the face from its left edge (x = 0.2) to `right`, short of the
    // centre (x = 0.33), and another surface `below` the whole face.
    let host_of = |below: f32, right: f32| host_with_patch(below, [0.1, right], 0.012);
    assert_eq!(host_of(0.126, 0.325), vec![(1, 3)], "the paint has the larger share of the face");
    assert_eq!(host_of(0.126, 0.25), vec![(1, 0)], "the surface far below has the larger share");
    assert_eq!(host_of(0.004, 0.325), vec![(1, 0)], "a surface within the lift at the centre");
    // Paint 20 mm below the centre only (x = 0.3 to 0.36).
    assert_eq!(host_with_patch(0.126, [0.3, 0.36], -0.01), vec![(1, 3)], "a part behind the paint does not replace it");
    assert_eq!(host_with_patch(0.126, [0.1, 0.325], -0.01), vec![(1, 0)], "nor does a nearer one the face does not lie on");
}

/// The split slots of [`scene`] with its surface `below` the decal face, and a
/// patch (slot 3) at height `z` over `x`.
fn host_with_patch(below: f32, x: [f32; 2], z: f32) -> Vec<(usize, usize)> {
    let [left, right] = x;
    let mut mesh = scene();
    for p in &mut mesh.positions[..4] {
        p[2] = 0.01 - below;
    }
    mesh.positions.extend([[left, 0.9, z], [right, 0.9, z], [right, 1.5, z], [left, 1.5, z]]);
    mesh.indices.extend([10, 11, 12, 10, 12, 13]);
    mesh.uvs.as_mut().unwrap().extend([[0.0; 2]; 4]);
    mesh.secondary_uvs.as_mut().unwrap().extend([[0.0; 2]; 4]);
    mesh.colors.as_mut().unwrap().extend([[0; 4]; 4]);
    mesh.submeshes.push(submesh(3, 4, 2));
    let materials = mtl(&[("HardSurface", ""), ("MeshDecal", POM), ("GlassPBR", ""), ("HardSurface", "")]);
    plan_split(&mesh, &materials, &[0, 0, 1, 2, 3, 3], 4, None).unwrap().split_slots
}

/// WOR-3725: a glow card goes up with the relief under it, but not where it would
/// come out through a surface over it.
#[test]
fn a_light_that_blends_is_lifted_with_the_relief_under_it() {
    // The relief lies at 0.01. `glass`: the height of the glass triangle.
    let lifted = |light: [f32; 3], glass: f32, opacity: f32, attributes: &str, nodes: [u16; 5]| {
        let (mut mesh, _) = colour_decal_scene(light, ("Illum", ""), ("MeshDecal", POM));
        mesh.positions[7..10].iter_mut().for_each(|position| position[2] = glass);
        let mut materials = light_mtl(attributes);
        materials.as_mut().unwrap().materials[3].opacity = opacity;
        let lamps = super::lamp_lift::lifted_lamps(&mesh, &materials, &nodes, None);
        assert_eq!(lamps[..4], [false; 4], "only the light");
        lamps[4]
    };
    let at = |z: f32| lifted([z; 3], 0.005, 0.19, GLOW, [0; 5]);
    assert!(at(0.0103) && at(0.014), "relief under it, within the lift");
    assert!(at(0.01), "in one plane");
    assert!(!at(0.0096), "relief over it");
    assert!(!at(0.017), "further than the lift");
    assert!(!lifted([0.0103; 3], 0.013, 0.19, GLOW, [0; 5]), "glass over it, within the lift");
    assert!(lifted([0.0103; 3], 0.017, 0.19, GLOW, [0; 5]), "glass above the lifted light");
    assert!(!lifted([0.0103; 3], 0.005, 1.0, GLOW, [0; 5]), "an opaque light");
    assert!(!lifted([0.0103; 3], 0.005, 0.19, r#"Shader="Illum""#, [0; 5]), "no glow");
    assert!(!lifted([0.0103; 3], 0.005, 0.19, GLOW, [0, 0, 0, 0, 1]), "relief of another object");
}

/// WOR-3831: the four red lights of the Tyilui are opaque and lie just over the metal
/// caps of another object. A cap draws its own surface, so the lights go up with it.
#[test]
fn an_opaque_light_is_lifted_with_the_mark_under_it() {
    // The mark lies at 0.01. The light sits 5 m along x in its own node, which stands at
    // `x`; `cover`: the height of another surface over the mark, in the node of the mark.
    let lifted = |mark: &str, z: f32, x: f32, cover: f32| {
        let (mut mesh, _) = colour_decal_scene([z; 3], ("Illum", ""), ("MeshDecal", POM));
        mesh.positions[10..].iter_mut().for_each(|position| position[0] += 5.0);
        mesh.positions[7..10].iter_mut().for_each(|position| position[2] = cover);
        let xml = format!(
            r#"<Material><SubMaterials><Material Name="host" Shader="HardSurface" Opacity="1"/><Material Name="mark" Shader="MeshDecal" Opacity="1" StringGenMask="{mark}"/><Material Name="cover" Shader="HardSurface" Opacity="1"/><Material Name="light" Opacity="1" {GLOW}/></SubMaterials></Material>"#
        );
        let materials = Some(crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).unwrap());
        let nmc = NodeMeshCombo { nodes: vec![node(None, 2.0), node(Some(0), x)], material_indices: vec![0, 0] };
        let places = super::decal_paint::node_places(&nmc);
        let lamps = super::lamp_lift::lifted_lamps(&mesh, &materials, &[0, 0, 0, 0, 1], Some(&places));
        assert_eq!(lamps[..4], [false; 4], "only the light");
        lamps[4]
    };
    const OWN_SURFACE: &str = "%PARALLAX_OCCLUSION_MAPPING%DISABLE_ALPHA_BLEND";
    assert!(lifted(OWN_SURFACE, 0.0102, -5.0, 0.0), "0.2 mm over the mark");
    assert!(lifted(OWN_SURFACE, 0.0112, -5.0, 0.0), "1.2 mm over the mark");
    assert!(!lifted(OWN_SURFACE, 0.0102, 0.0, 0.0), "beside the mark");
    assert!(!lifted(OWN_SURFACE, 0.0098, -5.0, 0.0), "under the mark");
    assert!(!lifted(OWN_SURFACE, 0.016, -5.0, 0.0), "further than the lift");
    assert!(!lifted(OWN_SURFACE, 0.0102, -5.0, 0.013), "a surface over it, within the lift");
    assert!(!lifted(POM, 0.0102, -5.0, 0.0), "relief multiplies over the light");
}

/// WOR-3768: the game draws a glow card over relief that crosses it or lies over
/// it, so the card goes up over that relief, and the relief keeps its host.
#[test]
fn a_light_that_blends_is_raised_over_the_relief_above_it() {
    // The relief lies at 0.01, the hull at -0.02. `glass`: the height of the glass triangle, in a node
    // of its own when `apart`. Gives the heights of the light, and whether the relief binds.
    let raised = |light: [f32; 3], glass: f32, opacity: f32, apart: bool| {
        let (mut mesh, _) = colour_decal_scene(light, ("Illum", ""), ("MeshDecal", POM));
        mesh.positions[..4].iter_mut().for_each(|position| position[2] = -0.02);
        mesh.positions[7..10].iter_mut().for_each(|position| position[2] = glass);
        let mut materials = light_mtl(GLOW);
        materials.as_mut().unwrap().materials[3].opacity = opacity;
        if apart {
            mesh.submeshes[2].node_parent_index = 1;
            mesh.positions[7..10].iter_mut().for_each(|position| position[0] += 5.0);
        }
        let nmc = NodeMeshCombo { nodes: vec![node(None, 2.0), node(Some(0), -5.0)], material_indices: vec![0, 0] };
        let before = mesh.positions.clone();
        super::lamp_raise::raise_lamps(&mut mesh, &materials, Some(&nmc));
        assert_eq!(mesh.positions[..10], before[..10], "only the light moves");
        let binds = !plan_split(&mesh, &materials, &[0, 0, 1, 2, 3], 4, None).unwrap().split_slots.is_empty();
        ([10, 11, 12].map(|vertex| mesh.positions[vertex][2]), binds)
    };
    let moves = |light: [f32; 3], glass, opacity, apart| raised(light, glass, opacity, apart).0 != light;
    let (crossing, binds) = raised([0.009, 0.011, 0.009], 0.005, 0.19, false);
    assert!(crossing.iter().all(|&z| z > 0.01) && binds, "it crosses the relief: {crossing:?}");
    assert!(crossing.iter().all(|&z| z < 0.0125), "no higher than it must: {crossing:?}");
    let (under, binds) = raised([0.001; 3], -0.01, 0.19, false);
    assert!(under.iter().all(|&z| (z - 0.0101).abs() < 1e-5) && binds, "9 mm under the relief: {under:?}");
    assert!(!moves([0.0103; 3], 0.005, 0.19, false), "over the relief");
    assert!(moves([-0.004; 3], -0.01, 0.19, false), "14 mm under the relief");
    assert!(!moves([-0.006; 3], -0.01, 0.19, false), "further than it may move");
    assert!(!moves([0.001; 3], 0.005, 0.19, false), "glass between the light and the relief");
    assert!(!moves([0.009; 3], 0.0145, 0.19, false), "glass over it, within the lift");
    assert!(!moves([0.009; 3], 0.0145, 0.19, true), "glass of another object");
    assert!(moves([0.009; 3], 0.0165, 0.19, true), "glass above the lifted light");
    assert!(!moves([0.009; 3], 0.005, 1.0, false), "an opaque light");
}

/// WOR-3768: a corner of a flat card dips into a curved hull; only a surface over a
/// good part of the card keeps it in its place.
#[test]
fn a_light_with_only_a_corner_under_a_surface_is_raised_and_lifted() {
    // The light is the triangle (0.2, 1), (0.6, 1), (0.2, 1.4); the glass covers its
    // left side up to `x`, 3 mm above the relief.
    let moves = |x: f32| {
        let (mut mesh, _) = colour_decal_scene([0.009; 3], ("Illum", ""), ("MeshDecal", POM));
        mesh.positions[..4].iter_mut().for_each(|position| position[2] = -0.02);
        mesh.positions[7..10].clone_from_slice(&[[x - 5.0, -9.0, 0.013], [x, -9.0, 0.013], [x, 11.0, 0.013]]);
        let mut materials = light_mtl(GLOW);
        materials.as_mut().unwrap().materials[3].opacity = 0.19;
        super::lamp_raise::raise_lamps(&mut mesh, &materials, None);
        let up = mesh.positions[10][2] > 0.01;
        assert_eq!(super::lamp_lift::lifted_lamps(&mesh, &materials, &[0; 5], None)[4], up, "both rules agree");
        up
    };
    assert!(moves(0.22), "10 % of the light");
    assert!(!moves(0.35), "60 % of the light");
}

/// WOR-3768: the normals of a card with a front and a back face on the same corners
/// cancel out, so it has no way up and keeps its place.
#[test]
fn a_two_sided_light_under_relief_keeps_its_place() {
    let (mut mesh, _) = colour_decal_scene([0.009; 3], ("Illum", ""), ("MeshDecal", POM));
    mesh.positions[..4].iter_mut().for_each(|position| position[2] = -0.02);
    mesh.positions[7..10].iter_mut().for_each(|position| position[2] = -0.01);
    mesh.indices.extend([10, 12, 11]);
    mesh.submeshes.last_mut().unwrap().num_indices = 6;
    let mut materials = light_mtl(GLOW);
    materials.as_mut().unwrap().materials[3].opacity = 0.19;
    let before = mesh.positions.clone();
    super::lamp_raise::raise_lamps(&mut mesh, &materials, None);
    assert_eq!(mesh.positions, before);
}
