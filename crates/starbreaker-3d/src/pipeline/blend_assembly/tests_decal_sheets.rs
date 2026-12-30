//! Tests of `decal_sheets` through `decal_group`, on small meshes of
//! quads (two triangles each).

use super::*;
use crate::types::SubMesh;

pub(super) type Quad = [[f32; 3]; 4];

/// A mesh with one submesh and one node 0 per (submaterial, quad).
pub(super) fn quads(quads: &[(u32, Quad)]) -> Mesh {
    let submeshes = quads.iter().enumerate().map(|(i, (material, _))| SubMesh {
        material_name: None,
        material_id: *material,
        source_material_id: None,
        first_index: i as u32 * 6,
        num_indices: 6,
        first_vertex: i as u32 * 4,
        num_vertices: 4,
        node_parent_index: 0,
        zone: None,
    });
    Mesh {
        positions: quads.iter().flat_map(|(_, quad)| *quad).collect(),
        indices: (0..quads.len() as u32).flat_map(|i| [0, 1, 2, 2, 3, 0].map(|corner| i * 4 + corner)).collect(),
        uvs: None,
        secondary_uvs: None,
        normals: None,
        tangents: None,
        colors: None,
        submeshes: submeshes.collect(),
        model_min: [0.0; 3],
        model_max: [0.0; 3],
        scaling_min: [0.0; 3],
        scaling_max: [0.0; 3],
        skin: None,
        morph_targets: Vec::new(),
    }
}

/// The weight of the first corner of each quad. Submaterials 0 to 2 are stencil
/// decals, 3 is a plain decal, 4 is a `HardSurface` with a stencil.
fn weights(mesh: &Mesh, node_objects: bool) -> Vec<f32> {
    weights_with_lamps(mesh, node_objects, &[])
}

fn weights_with_lamps(mesh: &Mesh, node_objects: bool, lamps: &[usize]) -> Vec<f32> {
    let group = group_with_lamps(mesh, node_objects, lamps);
    (0..mesh.positions.len()).step_by(4).map(|vertex| group.weights.get(&vertex).copied().unwrap_or(1.0)).collect()
}

fn group_with_lamps(mesh: &Mesh, node_objects: bool, lamps: &[usize]) -> VertexGroup {
    let stencil = ("MeshDecal", "%STENCIL_MAP%USE_DAMAGE_MAP");
    let materials = [stencil, stencil, stencil, ("MeshDecal", "%DIFFUSE_MAP"), ("HardSurface", "%STENCIL_MAP")];
    let sources = materials.iter().enumerate();
    let sources = sources.map(|(i, (shader, mask))| (i.to_string(), shader.to_string(), mask.to_string(), vec![])).collect();
    let decals = identify_meshes_with_decals(&[("hull".to_string(), sources)]).unwrap().remove(0);
    let kind = |i: usize| DecalLiftKind {
        plain: is_plain_mesh_decal(materials[i].0, materials[i].1),
        sheet: materials[i].0 == "MeshDecal",
    };
    let nodes = if node_objects { decal_host_split::face_nodes(mesh) } else { vec![0; mesh.indices.len() / 3] };
    let lamps = (0..nodes.len()).map(|face| lamps.contains(&face)).collect::<Vec<_>>();
    decal_group(mesh, &decals, Some(kind), &nodes, &lamps).unwrap()
}

/// A 1 m square at `x`, with the height of its left and right side.
pub(super) fn square(x: f32, left: f32, right: f32) -> Quad {
    [[x, 0.0, left], [x + 1.0, 0.0, right], [x + 1.0, 1.0, right], [x, 1.0, left]]
}

/// The two name sheets of the Zeus (right wing, mesh values of 4.x): they cross
/// within 0.06 mm, and each paint shows one of them.
#[test]
fn crossing_logo_sheets_get_a_different_lift() {
    let a = [[6.728088, -8.209406, 1.529529], [6.709298, -4.313715, 1.526441], [5.829465, -4.321701, 1.8668], [5.848256, -8.21686, 1.869888]];
    let b = [[6.73251, -8.228041, 1.527918], [6.713167, -4.29508, 1.52483], [5.825044, -4.302534, 1.868411], [5.844387, -8.236027, 1.871499]];
    let mesh = quads(&[(0, a), (1, b)]);
    assert_eq!(weights(&mesh, true), [0.9, 1.0]);
    // Every corner goes down by the same amount: the sheet stays flat.
    let mirrored = quads(&[(1, b), (0, a)]);
    assert_eq!(weights(&mirrored, true), [1.0, 0.9]);
}

#[test]
fn three_sheets_in_one_plane_stack_in_submaterial_order() {
    let mesh = quads(&[(0, square(0.0, 0.0, 0.0)), (1, square(0.0, 0.0, 0.0)), (2, square(0.0, 0.0, 0.0))]);
    assert_eq!(weights(&mesh, true), [0.8, 0.9, 1.0]);
}

/// The whole connected sheet goes down, also its part beside the other sheet.
#[test]
fn a_sheet_goes_down_as_a_whole() {
    let mesh = quads(&[(0, square(0.0, 0.0, 0.0)), (0, square(1.0, 0.0, 0.0)), (1, square(0.0, 0.0, 0.0))]);
    assert_eq!(weights(&mesh, true), [0.9, 0.9, 1.0]);
}

#[test]
fn sheets_that_do_not_touch_keep_their_lift() {
    let flat = square(0.0, 0.0, 0.0);
    let turned = [flat[0], flat[3], flat[2], flat[1]];
    for (what, other) in [
        ("apart, authored below", square(0.0, -5e-5, -5e-5)),
        ("apart, authored above", square(0.0, 3e-4, 3e-4)),
        ("side by side", square(1.0, 0.0, 0.0)),
        ("facing the other way", turned),
    ] {
        assert_eq!(weights(&quads(&[(0, flat), (1, other)]), true), [1.0, 1.0], "{what}");
    }
    assert_eq!(weights(&quads(&[(0, flat), (0, flat)]), true), [1.0, 1.0], "one material");
    assert_eq!(weights(&quads(&[(0, flat), (3, flat)]), true), [1.0, 0.5], "a plain decal is already lower");
    assert_eq!(weights(&quads(&[(0, flat), (4, flat)]), true), [1.0, 1.0], "not a decal surface");
}

/// Node objects each have their own space: equal local positions say nothing.
#[test]
fn sheets_of_two_nodes_are_compared_only_in_one_space() {
    let mut mesh = quads(&[(0, square(0.0, 0.0, 0.0)), (1, square(0.0, 0.0, 0.0))]);
    mesh.submeshes[1].node_parent_index = 1;
    assert_eq!(weights(&mesh, true), [1.0, 1.0]);
    assert_eq!(weights(&mesh, false), [0.9, 1.0]);
}

/// WOR-3725: the game draws a glow card after the decals, so in one plane with
/// one it stays on top, whatever its submaterial.
#[test]
fn a_lifted_lamp_lies_over_the_decals_of_its_plane() {
    let level = square(0.0, 0.0, 0.0);
    let mesh = quads(&[(4, level), (2, level)]);
    assert_eq!(weights_with_lamps(&mesh, true, &[0, 1]), [1.0, 0.9]);
}

#[test]
fn a_corner_shared_by_two_lower_decals_takes_the_higher_weight() {
    let level = square(0.0, 0.0, 0.0);
    let mut mesh = quads(&[(0, level), (1, level), (2, level)]);
    for corner in &mut mesh.indices[6..12] {
        if *corner == 4 {
            *corner = 0;
        }
    }
    let group = group_with_lamps(&mesh, true, &[]);
    assert_eq!(group.vertex_indices, [0, 1, 2, 3, 5, 6, 7, 8, 9, 10, 11]);
    assert_eq!(group.weights[&1], 0.8);
    assert_eq!(group.weights[&5], 0.9);
    assert_eq!(group.weights[&0], 0.9);
}

#[test]
fn a_lifted_lamp_joins_the_group_without_a_decal_material() {
    let level = square(0.0, 0.0, 0.0);
    let mesh = quads(&[(0, level), (5, level)]);
    let group = group_with_lamps(&mesh, true, &[2, 3]);
    assert_eq!(group.vertex_indices, [0, 1, 2, 3, 4, 5, 6, 7]);
    assert_eq!(group.weights, HashMap::from([(0, 0.9), (1, 0.9), (2, 0.9), (3, 0.9)]));
}
