//! Tests of the decal host rule of WOR-2488 in the exporter (WOR-2527): the
//! border cut (`decal_host_split`) and the host straight under each decal
//! face (`decal_host::plan_split`). The Aurora Mk2 cases are in the child module `aurora`,
//! faces with many cuts in `many_cuts`.

use std::collections::BTreeSet;

use super::decal_host::plan_split;
use super::decal_host_polygon::{face_size, triangulate};
use super::decal_host_split::{cut_decal_faces, split_decal_faces_at_host_borders};
use super::*;
use crate::types::{Mesh, SubMesh};

const POM: &str = "%PARALLAX_OCCLUSION_MAPPING";
pub(super) const DECAL: u32 = 1;
const TILTED: [f32; 3] = [0.173_648_18, 0.0, 0.984_807_75];

/// A material file whose slot `decal` is a POM decal and every other slot a host.
pub(super) fn materials(slots: u32, decal: u32) -> Option<MtlFile> {
    let subs = (0..slots)
        .map(|i| {
            let (shader, flags) = if i == decal { ("MeshDecal", POM) } else { ("HardSurface", "") };
            format!(r#"<Material Name="m{i}" Shader="{shader}" StringGenMask="{flags}"/>"#)
        })
        .collect::<String>();
    let xml = format!("<Material><SubMaterials>{subs}</SubMaterials></Material>");
    Some(crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).unwrap())
}

fn submesh(material_id: u32, first_face: usize, faces: usize) -> SubMesh {
    SubMesh {
        zone: None,
        material_name: None,
        material_id,
        source_material_id: None,
        first_index: first_face as u32 * 3,
        num_indices: faces as u32 * 3,
        first_vertex: 0,
        num_vertices: 0,
        node_parent_index: 0,
    }
}

/// A mesh of polygon faces, each in a material slot.
struct Scene {
    mesh: Mesh,
    faces: Vec<Vec<u32>>,
    slots: Vec<u32>,
}

impl Scene {
    fn new(positions: &[[f32; 3]], faces: &[(u32, &[u32])]) -> Self {
        Self {
            mesh: Mesh {
                positions: positions.to_vec(),
                indices: Vec::new(),
                uvs: None,
                secondary_uvs: None,
                normals: None,
                tangents: None,
                colors: None,
                submeshes: Vec::new(),
                model_min: [0.0; 3],
                model_max: [0.0; 3],
                scaling_min: [0.0; 3],
                scaling_max: [0.0; 3],
                skin: None,
                morph_targets: Vec::new(),
            },
            faces: faces.iter().map(|(_, face)| face.to_vec()).collect(),
            slots: faces.iter().map(|&(slot, _)| slot).collect(),
        }
    }

    /// Cut the polygon faces as the exporter does; return the cuts and the decal polygons.
    fn cut(&mut self) -> (usize, Vec<Vec<u32>>) {
        let decal = (0..self.faces.len()).filter(|&f| self.slots[f] == DECAL).collect::<Vec<_>>();
        let host = (0..self.faces.len()).filter(|&f| self.slots[f] != DECAL).collect::<Vec<_>>();
        let mut parent = (0..self.faces.len()).collect::<Vec<_>>();
        let cuts = cut_decal_faces(&mut self.mesh, &mut self.faces, &mut parent, &decal, &host, &self.slots, &[]);
        self.slots = parent.iter().map(|&p| self.slots[p]).collect();
        let decal = (0..self.faces.len()).filter(|&f| self.slots[f] == DECAL).map(|f| self.faces[f].clone()).collect();
        (cuts, decal)
    }

    /// The scene as an exporter mesh: triangles, one submesh per slot (in slot order).
    fn triangle_mesh(&self) -> Mesh {
        let mut mesh = self.mesh.clone();
        let slots = self.slots.iter().copied().collect::<BTreeSet<_>>();
        for slot in slots {
            let first = mesh.indices.len() / 3;
            for (_, poly) in self.faces.iter().enumerate().filter(|(f, _)| self.slots[*f] == slot) {
                mesh.indices.extend(triangulate(poly, &mesh.positions).into_iter().flatten());
            }
            mesh.submeshes.push(submesh(slot, first, mesh.indices.len() / 3 - first));
        }
        mesh
    }
}

fn point(mesh: &Mesh, vertex: u32) -> [f64; 3] {
    mesh.positions[vertex as usize].map(f64::from)
}

fn polygon_area(mesh: &Mesh, poly: &[u32]) -> f64 {
    let p = poly.iter().map(|&v| point(mesh, v)).collect::<Vec<_>>();
    let mut n = [0.0; 3];
    for i in 1..p.len().saturating_sub(1) {
        let (a, b) = ([0, 1, 2].map(|k| p[i][k] - p[0][k]), [0, 1, 2].map(|k| p[i + 1][k] - p[0][k]));
        n = [n[0] + a[1] * b[2] - a[2] * b[1], n[1] + a[2] * b[0] - a[0] * b[2], n[2] + a[0] * b[1] - a[1] * b[0]];
    }
    0.5 * (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt()
}

/// The triangles (face index) of the mesh's submeshes with material `slot`.
pub(super) fn faces_of(mesh: &Mesh, slot: u32) -> Vec<usize> {
    mesh.submeshes
        .iter()
        .filter(|s| s.material_id == slot)
        .flat_map(|s| (s.first_index / 3) as usize..((s.first_index + s.num_indices) / 3) as usize)
        .collect()
}

fn triangle(mesh: &Mesh, face: usize) -> [u32; 3] {
    [0, 1, 2].map(|k| mesh.indices[face * 3 + k])
}

/// Per decal triangle: the host slot `plan_split` binds it to (`None` when not bound).
fn hosts(mesh: &Mesh, mtl: &Option<MtlFile>, slots: usize) -> Vec<(usize, Option<i32>)> {
    let mut indices = vec![0i32; mesh.indices.len() / 3];
    for s in &mesh.submeshes {
        for face in (s.first_index / 3) as usize..((s.first_index + s.num_indices) / 3) as usize {
            indices[face] = s.material_id as i32;
        }
    }
    let plan = plan_split(mesh, mtl, &indices, slots, None).expect("the mesh has a POM decal face");
    faces_of(mesh, DECAL)
        .into_iter()
        .map(|face| {
            let slot = plan.material_indices[face] as usize;
            (face, (slot >= slots).then(|| plan.host_slots[slot]))
        })
        .collect()
}

fn host_set(mesh: &Mesh, mtl: &Option<MtlFile>, slots: usize) -> BTreeSet<i32> {
    hosts(mesh, mtl, slots).into_iter().map(|(face, host)| host.unwrap_or_else(|| panic!("face {face} unbound"))).collect()
}

// ---- the host straight under the face -------------------------------------------------

/// A floor (slot 0) meets a wall (slot 2) at x = 2; a decal strip floats 0.05
/// over the floor close to the wall: the wall is nearer its centre, the floor is under it.
#[test]
fn host_is_the_surface_under_the_face_not_a_wall_beside_it() {
    let positions = [
        [0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [2.0, 1.0, 0.0], [0.0, 1.0, 0.0], [2.0, 0.0, 1.0], [2.0, 1.0, 1.0],
        [1.9, 0.2, 0.05], [1.98, 0.2, 0.05], [1.98, 0.8, 0.05], [1.9, 0.8, 0.05],
    ];
    let mut scene = Scene::new(&positions, &[(0, &[0, 1, 2, 3]), (2, &[1, 4, 5, 2]), (DECAL, &[6, 7, 8, 9])]);
    scene.cut();
    assert_eq!(host_set(&scene.triangle_mesh(), &materials(3, DECAL), 3), BTreeSet::from([0]));
}

/// A floor (slot 0) at z = 0 and a lip (slot 2) over it at z = 0.06; a decal
/// floats 0.05 over the floor: the lip above is nearer, the floor is under it.
#[test]
fn host_is_the_surface_under_the_face_not_a_lip_over_it() {
    let positions = [
        [0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [2.0, 1.0, 0.0], [0.0, 1.0, 0.0],
        [0.0, 0.0, 0.06], [2.0, 0.0, 0.06], [2.0, 1.0, 0.06], [0.0, 1.0, 0.06],
        [0.5, 0.2, 0.05], [1.5, 0.2, 0.05], [1.5, 0.8, 0.05], [0.5, 0.8, 0.05],
    ];
    let mut scene = Scene::new(&positions, &[(0, &[0, 1, 2, 3]), (2, &[4, 7, 6, 5]), (DECAL, &[8, 9, 10, 11])]);
    scene.cut();
    assert_eq!(host_set(&scene.triangle_mesh(), &materials(3, DECAL), 3), BTreeSet::from([0]));
}

/// A near panel (slot 0) ends at x = 1 and a far surface (slot 2) lies 1 below;
/// a decal floats beyond the panel's end. The far surface is straight under it
/// but out of reach (many times the face size), so the nearest host binds.
#[test]
fn host_out_of_reach_under_the_face_gives_way_to_the_nearest() {
    let positions = [
        [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0],
        [-1.0, -1.0, -1.0], [3.0, -1.0, -1.0], [3.0, 2.0, -1.0], [-1.0, 2.0, -1.0],
        [1.2, 0.2, 0.005], [1.4, 0.2, 0.005], [1.4, 0.8, 0.005], [1.2, 0.8, 0.005],
    ];
    let mut scene = Scene::new(&positions, &[(0, &[0, 1, 2, 3]), (2, &[4, 5, 6, 7]), (DECAL, &[8, 9, 10, 11])]);
    scene.cut();
    assert_eq!(host_set(&scene.triangle_mesh(), &materials(3, DECAL), 3), BTreeSet::from([0]));
}

// ---- the border cut --------------------------------------------------------------------

fn host_uv(slot: u32, p: [f64; 3]) -> [f32; 2] {
    match slot {
        0 => [(0.1 * p[0] + 0.2) as f32, (0.05 * p[1] + 0.3) as f32],
        _ => [(0.5 - 0.2 * p[0]) as f32, (0.1 * p[1] + 0.6) as f32],
    }
}

fn own_uv(p: [f64; 3]) -> [f32; 2] {
    [(0.3 * p[0] + 0.05) as f32, (0.4 * p[1] - 0.1) as f32]
}

/// Two host quads (slot 0 left of x = 2, slot 2 right; each its own vertices, as
/// a UV seam) and a decal strip of two triangles across the border.
pub(super) fn first_scene(normals: bool) -> Mesh {
    let mut positions = vec![[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [2.0, 4.0, 0.0], [0.0, 4.0, 0.0]];
    positions.extend([[2.0, 0.0, 0.0], [4.0, 0.0, 0.0], [4.0, 4.0, 0.0], [2.0, 4.0, 0.0]]);
    positions.extend([[0.5, 0.5, 0.001], [3.5, 0.5, 0.001], [3.5, 1.5, 0.001], [0.5, 1.5, 0.001]]);
    let p = |i: usize| positions[i].map(f64::from);
    let uvs = (0..12)
        .map(|i| match i {
            0..4 => host_uv(0, p(i)),
            4..8 => host_uv(2, p(i)),
            _ => own_uv(p(i)),
        })
        .collect();
    let mut scene = Scene::new(
        &positions,
        &[(0, &[0, 1, 2]), (0, &[0, 2, 3]), (DECAL, &[8, 9, 10]), (DECAL, &[8, 10, 11]), (2, &[4, 5, 6]), (2, &[4, 6, 7])],
    );
    scene.mesh.uvs = Some(uvs);
    if normals {
        let mut n = vec![[0.0, 0.0, 1.0]; 8];
        n.extend([TILTED; 4]);
        scene.mesh.normals = Some(n);
    }
    scene.triangle_mesh()
}

fn decal_area(mesh: &Mesh) -> f64 {
    faces_of(mesh, DECAL).into_iter().map(|f| polygon_area(mesh, &triangle(mesh, f))).sum()
}

#[test]
fn a_face_across_a_host_border_is_cut_along_it() {
    let mtl = materials(3, DECAL);
    let mut mesh = first_scene(false);
    let size = face_size(&triangle(&mesh, faces_of(&mesh, DECAL)[0]).map(|v| point(&mesh, v))) as f32; // of both faces
    let parts = split_decal_faces_at_host_borders(&mut mesh, &mtl, false);
    let parts = parts.expect("the face is cut");
    assert_eq!(parts.len(), mesh.indices.len() / 3, "one part per triangle");
    // The size of the face before the cut, on the parts of the cut faces only (WOR-4195).
    let decal = faces_of(&mesh, DECAL);
    assert!((0..parts.len()).all(|face| parts[face].source_size == if decal.contains(&face) { size } else { 0.0 }), "{parts:?}");
    for face in faces_of(&mesh, DECAL) {
        let xs = triangle(&mesh, face).map(|v| point(&mesh, v)[0]);
        let left = xs.iter().all(|&x| x <= 2.0 + 1e-4);
        let right = xs.iter().all(|&x| x >= 2.0 - 1e-4);
        assert!(left || right, "face {face} lies across x = 2: {xs:?}");
    }
    assert!((decal_area(&mesh) - 3.0).abs() < 1e-5, "area {}", decal_area(&mesh));
    assert_eq!(host_set(&mesh, &mtl, 3), BTreeSet::from([0, 2]));
    for face in faces_of(&mesh, DECAL) {
        for v in triangle(&mesh, face) {
            let uv = mesh.uvs.as_ref().unwrap()[v as usize];
            let want = own_uv(point(&mesh, v));
            assert!((uv[0] - want[0]).abs() < 1e-5 && (uv[1] - want[1]).abs() < 1e-5, "own UV {uv:?} != {want:?}");
        }
    }
}

#[test]
fn each_part_takes_the_host_uv_of_its_side() {
    let mtl = materials(3, DECAL);
    let mut mesh = first_scene(false);
    split_decal_faces_at_host_borders(&mut mesh, &mtl, false);
    let mut indices = vec![0i32; mesh.indices.len() / 3];
    for s in &mesh.submeshes {
        for face in (s.first_index / 3) as usize..((s.first_index + s.num_indices) / 3) as usize {
            indices[face] = s.material_id as i32;
        }
    }
    let plan = plan_split(&mesh, &mtl, &indices, 3, None).unwrap();
    let host_uvs = plan.host_uv.unwrap();
    for face in faces_of(&mesh, DECAL) {
        let host = plan.host_slots[plan.material_indices[face] as usize] as u32;
        for k in 0..3 {
            let v = mesh.indices[face * 3 + k];
            let want = uv_to_blender(host_uv(host, point(&mesh, v)));
            let got = host_uvs[face * 3 + k];
            assert!((got[0] - want[0]).abs() < 1e-4 && (got[1] - want[1]).abs() < 1e-4, "host UV {got:?} != {want:?}");
        }
    }
}

#[test]
fn a_second_split_cuts_nothing() {
    let mtl = materials(3, DECAL);
    let mut mesh = first_scene(false);
    split_decal_faces_at_host_borders(&mut mesh, &mtl, false);
    let (indices, positions) = (mesh.indices.clone(), mesh.positions.len());
    assert!(split_decal_faces_at_host_borders(&mut mesh, &mtl, false).is_none());
    assert_eq!((mesh.indices.clone(), mesh.positions.len()), (indices, positions));
}

/// A two-node NMC (identity transforms) for `MeshDataEntry::new`.
pub(super) fn two_nodes() -> crate::nmc::NodeMeshCombo {
    let node = |name: &str, parent_index| crate::nmc::NmcNode {
        name: name.to_string(),
        parent_index,
        world_to_bone: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]],
        bone_to_world: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]],
        scale: [1.0, 1.0, 1.0],
        geometry_type: 0,
        properties: Default::default(),
    };
    crate::nmc::NodeMeshCombo { nodes: vec![node("decal", None), node("host", Some(0))], material_indices: vec![] }
}

/// The first scene with the decal on node 0 and the hosts on node 1, as the
/// entry of an asset in `space`.
fn two_node_entry(space: AssetSpace) -> (MeshDataEntry, Option<MtlFile>) {
    let mtl = materials(3, DECAL);
    let mut mesh = first_scene(false);
    for submesh in &mut mesh.submeshes {
        submesh.node_parent_index = if submesh.material_id == DECAL { 0 } else { 1 };
    }
    (MeshDataEntry::new(mesh, mtl.clone(), Some(two_nodes()), space), mtl)
}

/// WOR-2550 (Aurora Mk2 nav light): an asset written as one object per node
/// keeps each node in its own space. The hosts of another node that overlap a
/// decal face in that space are no border under it: the face is not cut.
#[test]
fn a_border_of_another_node_object_does_not_cut() {
    let (entry, _) = two_node_entry(AssetSpace::Entity);
    let before = first_scene(false);
    assert!(entry.parts.is_none());
    assert_eq!((entry.mesh.indices.len(), entry.mesh.positions.len()), (before.indices.len(), before.positions.len()));
}

/// WOR-2550 review: an interior CGF is baked to one space (`bake_nmc_into_mesh`)
/// and written as one object, so a decal on one node is still cut along the
/// host borders of another node and binds to both hosts.
#[test]
fn a_flat_interior_cuts_and_binds_across_nodes() {
    let (entry, mtl) = two_node_entry(AssetSpace::InteriorFlat);
    assert!(entry.parts.is_some(), "the decal face is cut");
    assert_eq!(host_set(&entry.mesh, &mtl, 3), BTreeSet::from([0, 2]));
}

#[test]
fn authored_normals_are_kept_through_the_cut() {
    let mut mesh = first_scene(true);
    assert!(split_decal_faces_at_host_borders(&mut mesh, &materials(3, DECAL), false).is_some());
    let normals = mesh.normals.as_ref().unwrap();
    for face in faces_of(&mesh, DECAL) {
        for v in triangle(&mesh, face) {
            let n = normals[v as usize];
            assert!((0..3).all(|k| (n[k] - TILTED[k]).abs() < 1e-5), "normal {n:?}");
        }
    }
}

/// A bent border, two edges at a small angle: one decal quad across the bend is
/// cut once, along both edges, not once per edge.
#[test]
fn a_bent_border_cuts_a_face_once_along_the_chain() {
    let positions = [
        [0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [2.0, 2.0, 0.0], [2.02, 4.0, 0.0], [0.0, 4.0, 0.0],
        [4.0, 0.0, 0.0], [4.0, 4.0, 0.0],
        [0.5, 1.5, 0.001], [3.5, 1.5, 0.001], [3.5, 2.5, 0.001], [0.5, 2.5, 0.001],
    ];
    let mut scene = Scene::new(&positions, &[(0, &[0, 1, 2, 3, 4]), (2, &[1, 5, 6, 3, 2]), (DECAL, &[7, 8, 9, 10])]);
    let (cuts, decal) = scene.cut();
    assert!(cuts > 0);
    assert_eq!(decal.len(), 2, "{decal:?}");
    let area = decal.iter().map(|poly| polygon_area(&scene.mesh, poly)).sum::<f64>();
    assert!((area - 3.0).abs() < 1e-5, "area {area}");
    let border_x = |y: f64| if y <= 2.0 { 2.0 } else { 2.0 + 0.01 * (y - 2.0) };
    for poly in &decal {
        let side = poly.iter().map(|&v| point(&scene.mesh, v)).map(|p| p[0] - border_x(p[1])).collect::<Vec<_>>();
        assert!(side.iter().all(|&d| d <= 1e-4) || side.iter().all(|&d| d >= -1e-4), "across the border: {side:?}");
    }
    assert_eq!(host_set(&scene.triangle_mesh(), &materials(3, DECAL), 3), BTreeSet::from([0, 2]));
}

/// A junction inside the face (WOR-2537): slot 0 left of x = 2, slots 2 and 3
/// right of it, below and above y = 1. The three borders meet at (2, 1) under
/// the decal quad; each border chain ends there, inside the face, yet the
/// face lies over three hosts and is cut into three parts.
#[test]
fn borders_that_meet_inside_a_face_cut_it_into_one_part_per_host() {
    let positions = [
        [0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [2.0, 1.0, 0.0], [2.0, 4.0, 0.0], [0.0, 4.0, 0.0],
        [4.0, 0.0, 0.0], [4.0, 1.0, 0.0], [4.0, 4.0, 0.0],
        [0.5, 0.5, 0.001], [3.5, 0.5, 0.001], [3.5, 1.5, 0.001], [0.5, 1.5, 0.001],
    ];
    let mut scene = Scene::new(
        &positions,
        &[(0, &[0, 1, 2, 3, 4]), (2, &[1, 5, 6, 2]), (3, &[2, 6, 7, 3]), (DECAL, &[8, 9, 10, 11])],
    );
    let (_, decal) = scene.cut();
    let mut areas = decal.iter().map(|poly| polygon_area(&scene.mesh, poly)).collect::<Vec<_>>();
    areas.sort_by(f64::total_cmp);
    assert_eq!(areas.len(), 3, "{decal:?}");
    for (area, expected) in areas.iter().zip([0.75, 0.75, 1.5]) {
        assert!((area - expected).abs() < 1e-5, "areas {areas:?}");
    }
    assert_eq!(host_set(&scene.triangle_mesh(), &materials(4, DECAL), 4), BTreeSet::from([0, 2, 3]));
    assert_eq!(scene.cut().0, 0, "a second cut through the junction cuts nothing");
}

/// The cut does not depend on which corner of a decal face comes first
/// (WOR-2548, Aurora Mk2 wing face 10705). The border lies 0.7 off the face
/// plane: within the face's diameter (1.0), but further than every corner from
/// the apex (about 0.51). Both corner orders must cut the face.
#[test]
fn the_cut_does_not_depend_on_the_first_corner_of_the_face() {
    let positions = [
        [-1.0, -1.0, 0.7], [0.5, -1.0, 0.7], [0.5, 1.0, 0.7], [-1.0, 1.0, 0.7], [2.0, -1.0, 0.7], [2.0, 1.0, 0.7],
        [0.5, 0.1, 0.0], [0.0, 0.0, 0.0], [1.0, 0.0, 0.0],
    ];
    for decal in [[6, 7, 8], [7, 8, 6]] {
        let mut scene = Scene::new(&positions, &[(0, &[0, 1, 2, 3]), (2, &[1, 4, 5, 2]), (DECAL, &decal)]);
        let (cuts, parts) = scene.cut();
        assert_eq!((cuts, parts.len()), (1, 2), "corner order {decal:?}: {parts:?}");
        for poly in &parts {
            let side = poly.iter().map(|&v| point(&scene.mesh, v)[0] - 0.5).collect::<Vec<_>>();
            assert!(side.iter().all(|&d| d <= 1e-5) || side.iter().all(|&d| d >= -1e-5), "across the border: {side:?}");
        }
    }
}

/// A notch: slot 2 is a triangle cut into slot 0; the decal part over it is the
/// triangle's tip above y = 0.5 (area 0.25).
#[test]
fn a_notch_border_cuts_the_tip_out_of_a_face() {
    let positions = [
        [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 1.0, 0.0], [3.0, 0.0, 0.0], [4.0, 0.0, 0.0], [4.0, 2.0, 0.0],
        [0.0, 2.0, 0.0],
        [0.5, 0.5, 0.001], [3.5, 0.5, 0.001], [3.5, 1.5, 0.001], [0.5, 1.5, 0.001],
    ];
    let mut scene =
        Scene::new(&positions, &[(0, &[0, 1, 2, 3, 4, 5, 6]), (2, &[1, 3, 2]), (DECAL, &[7, 8, 9, 10])]);
    let (cuts, _) = scene.cut();
    assert!(cuts > 0);
    let mesh = scene.triangle_mesh();
    let mtl = materials(3, DECAL);
    assert!((decal_area(&mesh) - 3.0).abs() < 1e-5);
    let bound = hosts(&mesh, &mtl, 3);
    assert_eq!(bound.iter().map(|&(_, h)| h.unwrap()).collect::<BTreeSet<_>>(), BTreeSet::from([0, 2]));
    let notch = bound.iter().filter(|&&(_, h)| h == Some(2)).map(|&(f, _)| f).collect::<Vec<_>>();
    let area = notch.iter().map(|&f| polygon_area(&mesh, &triangle(&mesh, f))).sum::<f64>();
    assert!((area - 0.25).abs() < 1e-5, "notch area {area}");
    for f in notch {
        for p in triangle(&mesh, f).map(|v| point(&mesh, v)) {
            assert!(p[1] <= 1.0 - (p[0] - 2.0).abs() + 1e-4, "corner {p:?} outside the notch");
        }
    }
}

/// A seam: one host material in two faces that meet at x = 2 on their own
/// vertex copies (a UV or normal split, as in the exporter's meshes). The line
/// is no border, so the decal quad across it is not cut.
#[test]
fn a_seam_in_one_host_material_is_no_border() {
    let positions = [
        [0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [2.0, 2.0, 0.0], [0.0, 2.0, 0.0],
        [2.0, 0.0, 0.0], [4.0, 0.0, 0.0], [4.0, 2.0, 0.0], [2.0, 2.0, 0.0],
        [0.5, 0.5, 0.001], [3.5, 0.5, 0.001], [3.5, 1.5, 0.001], [0.5, 1.5, 0.001],
    ];
    let mut scene = Scene::new(&positions, &[(0, &[0, 1, 2, 3]), (0, &[4, 5, 6, 7]), (DECAL, &[8, 9, 10, 11])]);
    let (cuts, decal) = scene.cut();
    assert_eq!(cuts, 0, "{decal:?}");
}

/// A seam on a material border: the two host materials meet on their own
/// vertex copies; the line is still a border and cuts the decal quad.
#[test]
fn a_material_border_on_split_vertices_cuts() {
    let positions = [
        [0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [2.0, 2.0, 0.0], [0.0, 2.0, 0.0],
        [2.0, 0.0, 0.0], [4.0, 0.0, 0.0], [4.0, 2.0, 0.0], [2.0, 2.0, 0.0],
        [0.5, 0.5, 0.001], [3.5, 0.5, 0.001], [3.5, 1.5, 0.001], [0.5, 1.5, 0.001],
    ];
    let mut scene = Scene::new(&positions, &[(0, &[0, 1, 2, 3]), (2, &[4, 5, 6, 7]), (DECAL, &[8, 9, 10, 11])]);
    let (cuts, decal) = scene.cut();
    assert_eq!((cuts, decal.len()), (1, 2), "{decal:?}");
}

mod aurora;
mod many_cuts;
mod ngon;
