//! WOR-2582: the `.blend` writers write each cut decal part as one polygon. A part with a short
//! edge (a cut end just past the snap tolerance from a corner) written as triangles holds a needle
//! triangle, which the `StarBreaker Decal Offset` Displace modifier flips; the flipped face turns
//! the corner fan and the decoded custom normals.

use starbreaker_blend::custom_normals::decode_polygon_normals;
use starbreaker_blend::reader::{cstr, i32_at, ptr_at, BlendFile, Block};

use super::*;

/// The host border runs from the decal's top edge at x = 2 to its bottom edge
/// 5e-4 short of the corner (3.5, 0.5): past the snap tolerance (1e-4 of the
/// face size), so the cut leaves a 5e-4 edge in the part by that corner.
const SHORT: f32 = 5e-4;

/// Two host quads (slot 0 left of the slanted border, slot 2 right, each its
/// own vertices) and a decal quad of two triangles across the border, all with
/// authored normals (+Z on the hosts, `TILTED` on the decal).
fn short_edge_scene() -> Mesh {
    let (bottom, top) = ([3.5 - SHORT, 0.5f32], [2.0f32, 1.5f32]);
    let x_at = |y: f32| bottom[0] + (y - bottom[1]) * (top[0] - bottom[0]) / (top[1] - bottom[1]);
    let (b0, b4) = (x_at(0.0), x_at(4.0));
    let mut positions = vec![[-4.0, 0.0, 0.0], [b0, 0.0, 0.0], [b4, 4.0, 0.0], [-4.0, 4.0, 0.0]];
    positions.extend([[b0, 0.0, 0.0], [8.0, 0.0, 0.0], [8.0, 4.0, 0.0], [b4, 4.0, 0.0]]);
    positions.extend([[0.5, 0.5, 0.001], [3.5, 0.5, 0.001], [3.5, 1.5, 0.001], [0.5, 1.5, 0.001]]);
    let mut scene = Scene::new(
        &positions,
        &[(0, &[0, 1, 2]), (0, &[0, 2, 3]), (DECAL, &[8, 9, 10]), (DECAL, &[8, 10, 11]), (2, &[4, 5, 6]), (2, &[4, 6, 7])],
    );
    let mut normals = vec![[0.0, 0.0, 1.0]; 8];
    normals.extend([TILTED; 4]);
    scene.mesh.normals = Some(normals);
    scene.triangle_mesh()
}

/// The raw data of the mesh attribute `name`.
fn attribute_data<'a>(file: &'a BlendFile, me: Block<'_>, name: &str) -> &'a [u8] {
    let attrs = file.block(ptr_at(me.data, 456)).expect("attributes");
    let entry = attrs
        .data
        .chunks_exact(24)
        .take(i32_at(me.data, 464) as usize)
        .find(|a| file.block(ptr_at(a, 0)).is_some_and(|b| cstr(b.data, 0, b.data.len()) == name))
        .unwrap_or_else(|| panic!("no attribute {name}"));
    let array = file.block(ptr_at(entry, 16)).expect("attribute array");
    file.block(ptr_at(array.data, 0)).expect("attribute data").data
}

fn ints(data: &[u8]) -> Vec<i32> {
    data.chunks_exact(4).map(|c| i32_at(c, 0)).collect()
}

/// The written mesh: (positions, face offsets, corner vertices, material index per face, custom normals).
struct Written {
    positions: Vec<[f32; 3]>,
    offsets: Vec<i32>,
    corner_verts: Vec<u32>,
    material: Vec<i32>,
    custom: Vec<[i16; 2]>,
}

fn written(bytes: &[u8], name: &str) -> Written {
    let file = BlendFile::parse(bytes).unwrap();
    let me = file.ids(b"ME").find(|me| me.id_name() == name).expect("mesh");
    let faces = i32_at(me.data, 440) as usize;
    let offsets = ints(file.block(ptr_at(me.data, 448)).expect("face offsets").data)[..=faces].to_vec();
    let positions = attribute_data(&file, me, "position")
        .chunks_exact(12)
        .map(|c| [0, 4, 8].map(|o| f32::from_le_bytes(c[o..o + 4].try_into().unwrap())))
        .collect();
    let custom = attribute_data(&file, me, "custom_normal")
        .chunks_exact(4)
        .map(|c| [i16::from_le_bytes([c[0], c[1]]), i16::from_le_bytes([c[2], c[3]])])
        .collect();
    Written {
        positions,
        offsets,
        corner_verts: ints(attribute_data(&file, me, ".corner_vert")).into_iter().map(|v| v as u32).collect(),
        material: ints(attribute_data(&file, me, "material_index")),
        custom,
    }
}

impl Written {
    fn face(&self, face: usize) -> &[u32] {
        &self.corner_verts[self.offsets[face] as usize..self.offsets[face + 1] as usize]
    }

    /// Area over squared longest edge: small for a needle.
    fn shape(&self, face: usize) -> f64 {
        let p = self.face(face).iter().map(|&v| self.positions[v as usize].map(f64::from)).collect::<Vec<_>>();
        let mut n = [0.0; 3];
        let mut longest = 0.0f64;
        for i in 0..p.len() {
            let (a, b) = (p[i], p[(i + 1) % p.len()]);
            n = [n[0] + a[1] * b[2] - a[2] * b[1], n[1] + a[2] * b[0] - a[0] * b[2], n[2] + a[0] * b[1] - a[1] * b[0]];
            longest = longest.max((0..3).map(|k| (b[k] - a[k]).powi(2)).sum::<f64>());
        }
        0.5 * (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt() / longest
    }
}

#[test]
fn each_cut_decal_part_is_written_as_one_polygon_with_no_needle() {
    let mtl = materials(3, DECAL);
    let mut mesh = short_edge_scene();
    let parts = split_decal_faces_at_host_borders(&mut mesh, &mtl, false).expect("the decal is cut");
    let decal_parts = faces_of(&mesh, DECAL).into_iter().map(|f| parts[f].id).collect::<BTreeSet<_>>();
    let bytes = mesh_parts_to_blend("decal", &mesh, &mtl, None, None, &[], &[], Some(&parts)).unwrap();
    let out = written(&bytes, "decal");
    // Each part has a host, so none looks for one farther out (WOR-4195).
    assert!(!super::super::mesh_steps::has_attributes(&bytes, &[starbreaker_blend::relief_hosts::SOURCE_SIZE_LAYER]));

    // The decal faces moved to split slots (3 and up): one per cut part.
    let decal_faces = (0..out.material.len()).filter(|&f| out.material[f] >= 3).collect::<Vec<_>>();
    assert_eq!(decal_faces.len(), decal_parts.len(), "one face per cut part");
    assert!(decal_faces.iter().any(|&f| out.face(f).len() > 3), "a cut part is an n-gon");
    for &face in &decal_faces {
        assert!(out.shape(face) > 1e-2, "face {face} {:?} is a needle ({})", out.face(face), out.shape(face));
    }

    // The custom normals decode to the authored ones on the polygons.
    let decoded = decode_polygon_normals(&out.positions, &out.corner_verts, &out.offsets, &out.custom).unwrap();
    let normals = mesh.normals.as_ref().unwrap();
    for (corner, n) in decoded.iter().enumerate() {
        let want = normals[out.corner_verts[corner] as usize];
        let err = (0..3).map(|i| (n[i] - want[i]).abs()).fold(0.0, f32::max);
        assert!(err < 1e-3, "corner {corner}: {n:?} vs {want:?}");
    }
}
