//! Which slots of a mesh are raised sheets: [`raised_sheet_slots`], bit for bit as the add-on's
//! `runtime/importer/raised_sheets.py` at the tag `last-material-builder` found them (WOR-3324; that
//! file has the rule and its reason).
//!
//! A paint stripe can be an opaque sheet a few millimetres above the panel. Such a slot must cast no
//! shadow, or a ray tracer draws the shadow of the step. [`largest_scale`] gives the size of the object.

use std::collections::BTreeSet;

use crate::blender_bvh::BlenderBvh;
use crate::relief_hosts::Mesh;
use crate::relief_hosts::arithmetic::{P3, narrow, np_cross, np_dot, np_norm, np_sub, np_sum, wide};
pub use crate::relief_hosts::arithmetic::largest_scale;
use crate::relief_hosts::part::Triangles;

/// The nearest and the farthest height above the surface below, in metres (`RAISED_SHEET_GAP_M`).
const GAP: [f64; 2] = [0.0005, 0.012];
/// The share of the area that lies over that surface (`RAISED_SHEET_MIN_COVER`).
const MIN_COVER: f64 = 0.9;
/// A smaller piece shows no line, a more detailed one is a part (`RAISED_SHEET_MIN_AREA_M2`,
/// `RAISED_SHEET_MAX_TRIANGLES`).
const MIN_AREA: f64 = 0.005;
const MAX_TRIANGLES: usize = 600;
/// Two surfaces face the same way when their normals are less than 60 degrees apart (`_SAME_WAY`).
const SAME_WAY: f64 = 0.5;
/// How far a ray starts past a surface that it went through (`_STEP`).
const STEP: f64 = 1e-5;

/// A triangle of an opaque slot.
struct Face {
    slot: u32,
    verts: [u32; 3],
    centre: P3,
    normal: P3,
    /// Twice the area.
    area: f64,
}

/// The slots of `opaque` that are raised sheets. `scale`: metres for each unit of the mesh.
pub fn raised_sheet_slots(mesh: &Mesh, scale: f64, opaque: &BTreeSet<u32>) -> Result<BTreeSet<u32>, String> {
    let arrays = &mesh.arrays;
    let triangles = Triangles::new(arrays)?;
    let point = |vert: u32| wide(arrays.positions[vert as usize]).map(|c| c * scale);
    let faces: Vec<Face> = triangles
        .corners
        .iter()
        .zip(&triangles.face)
        .filter_map(|(corners, &face)| {
            let slot = arrays.material_index.get(face as usize).map_or(0, |&slot| slot as u32);
            if !opaque.contains(&slot) {
                return None;
            }
            let verts = corners.map(|corner| arrays.corner_verts[corner as usize]);
            let [a, b, c] = verts.map(point);
            let normal = np_cross(np_sub(b, a), np_sub(c, a));
            let area = np_norm(normal);
            let centre = std::array::from_fn(|axis| (a[axis] + b[axis] + c[axis]) / 3.0);
            (area > 0.0).then(|| Face { slot, verts, centre, normal: normal.map(|c| c / area), area })
        })
        .collect();

    let simple = opaque.iter().filter_map(|&slot| {
        let mut own: Vec<usize> = (0..faces.len()).filter(|&face| faces[face].slot == slot).collect();
        let areas = |own: &[usize]| np_sum(&own.iter().map(|&face| faces[face].area).collect::<Vec<_>>());
        if own.is_empty() || own.len() > MAX_TRIANGLES || 0.5 * areas(&own) < MIN_AREA {
            return None;
        }
        // Largest first: a hull slot is out after a few rays.
        own.sort_by(|&a, &b| faces[b].area.total_cmp(&faces[a].area));
        let spare = (1.0 - MIN_COVER) * areas(&own);
        Some((slot, own, spare))
    });
    let simple: Vec<_> = simple.collect();
    if simple.is_empty() || faces.iter().all(|face| face.slot == faces[0].slot) {
        return Ok(BTreeSet::new());
    }

    let points = (0..arrays.positions.len() as u32).map(|vert| narrow(point(vert))).collect();
    let tree = BlenderBvh::from_triangles(points, faces.iter().map(|face| face.verts).collect());
    let is_sheet = |(_, own, spare): &(u32, Vec<usize>, f64)| {
        let mut spare = *spare;
        own.iter().all(|&face| {
            if !is_over_another_slot(&tree, &faces, &faces[face]) {
                spare -= faces[face].area;
            }
            spare >= 0.0
        })
    };
    Ok(simple.iter().filter(|slot| is_sheet(slot)).map(|(slot, ..)| *slot).collect())
}

/// The first other slot below `face` that faces the same way is in the gap.
fn is_over_another_slot(tree: &BlenderBvh, faces: &[Face], face: &Face) -> bool {
    let [nearest, farthest] = GAP;
    let mut gone = 0.0;
    while gone < farthest {
        let origin: P3 = std::array::from_fn(|axis| face.centre[axis] - face.normal[axis] * gone);
        let Some(hit) = tree.ray_cast(narrow(origin), narrow(face.normal.map(|c| -c)), (farthest - gone) as f32) else { return false };
        gone += f64::from(hit.distance);
        let below = &faces[hit.index as usize];
        if gone >= nearest && below.slot != face.slot && np_dot(below.normal, face.normal) > SAME_WAY {
            return true;
        }
        gone += STEP;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blender_bmesh::MeshArrays;

    /// One square that faces up for each slot: (x0, x1, y0, y1, z).
    fn squares(squares: &[[f32; 5]]) -> Mesh {
        let mut arrays = MeshArrays { face_offsets: vec![0], ..MeshArrays::default() };
        for (slot, &[x0, x1, y0, y1, z]) in (0..).zip(squares) {
            let first = arrays.positions.len() as u32;
            arrays.positions.extend([[x0, y0, z], [x1, y0, z], [x1, y1, z], [x0, y1, z]]);
            arrays.edges.extend((0..4).map(|corner| [first + corner, first + (corner + 1) % 4]));
            arrays.corner_verts.extend(first..first + 4);
            arrays.corner_edges.extend(first..first + 4);
            arrays.face_offsets.push(first as i32 + 4);
            arrays.material_index.push(slot);
        }
        Mesh { arrays, ..Mesh::default() }
    }

    fn sheets(mesh: &Mesh, scale: f64, opaque: &[u32]) -> Vec<u32> {
        raised_sheet_slots(mesh, scale, &opaque.iter().copied().collect()).unwrap().into_iter().collect()
    }

    const PANEL: [f32; 5] = [-1.0, 1.0, -1.0, 1.0, 0.0];

    #[test]
    fn a_sheet_is_just_above_another_opaque_slot() {
        let at = |z: f32| [-0.2, 0.2, -0.2, 0.2, z];
        let mesh = squares(&[PANEL, at(0.006), at(0.05), at(0.0002)]);
        assert_eq!(sheets(&mesh, 1.0, &[0, 1, 2, 3]), [1], "slot 2 is too high and slot 3 lies on the panel");
        assert_eq!(sheets(&mesh, 1.0, &[1, 2, 3]), [1], "over slot 3");
        assert_eq!(sheets(&mesh, 1.0, &[1, 2]), [0u32; 0], "the panel is no solid surface");
        assert_eq!(sheets(&mesh, 0.2, &[0, 2]), [2], "the object is small");
        assert_eq!(sheets(&mesh, 0.1, &[0, 1]), [0u32; 0], "a tiny piece");
    }

    #[test]
    fn most_of_a_sheet_lies_over_the_panel() {
        // Two halves: only the left one is over the panel.
        let mut mesh = squares(&[PANEL, [0.5, 0.9, 0.0, 0.4, 0.006], [1.1, 1.5, 0.0, 0.4, 0.006]]);
        mesh.arrays.material_index = vec![0, 1, 1];
        assert_eq!(sheets(&mesh, 1.0, &[0, 1]), [0u32; 0]);
    }

    #[test]
    fn a_surface_that_faces_the_other_way_is_not_the_panel() {
        let mut mesh = squares(&[PANEL, [-0.2, 0.2, -0.2, 0.2, 0.006]]);
        mesh.arrays.corner_verts[..4].reverse();
        assert_eq!(sheets(&mesh, 1.0, &[0, 1]), [0u32; 0]);
    }

    /// `tests/data/raised_sheets_fixture.py` runs the code of the tag `last-material-builder` and
    /// has the format.
    #[test]
    fn the_sheets_are_those_of_the_add_on() {
        let bytes = |text: &str| (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect::<Vec<_>>();
        let list = |text: &str| if text == "-" { Vec::new() } else { text.split(',').map(|number| number.parse().unwrap()).collect::<Vec<u32>>() };
        let (mut cases, mut found) = (0, 0);
        for (number, line) in include_str!("../tests/data/raised_sheets.txt").lines().enumerate() {
            let words: Vec<_> = line.split(' ').collect();
            let [opaque, want, scale, points, offsets, corners, slots] = words[..] else { panic!("line {number}") };
            let floats: Vec<f32> = bytes(points).as_chunks().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
            let signed = |text: &str| list(text).into_iter().map(|number| number as i32).collect();
            let arrays = MeshArrays {
                positions: floats.as_chunks().0.to_vec(), corner_verts: list(corners), face_offsets: signed(offsets), material_index: signed(slots),
                ..MeshArrays::default()
            };
            let scale = f64::from_le_bytes(bytes(scale).try_into().unwrap());
            let made = sheets(&Mesh { arrays, ..Mesh::default() }, scale, &list(opaque));
            assert_eq!(made, list(want), "mesh {number}");
            (cases, found) = (cases + 1, found + made.len());
        }
        assert!(cases == 160 && found > 20, "{found} sheets in {cases} meshes");
    }
}
