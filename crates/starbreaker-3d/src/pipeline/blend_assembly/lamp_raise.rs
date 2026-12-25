//! Which lamps that blend go up over the relief above them (WOR-3768).
//!
//! The game draws a glow card after the relief decals and tests its depth only
//! against solid surfaces, so relief that crosses the card, or lies over it,
//! does not hide it. Here the higher one is seen. `lamp_lift` keeps the order of
//! the two, so it cannot help where the relief is the higher one.
//!
//! - [`raise_lamps`]: moves such a card (a connected sheet) in the mesh to just
//!   over the highest relief of its object, before anything reads the mesh. The
//!   order then holds for every lift of an instance. The card is never drawn
//!   higher than the relief is already. A card keeps its place when the way is
//!   longer than [`MAX_RAISE`], when a solid surface or glass of any object is in
//!   the way or within the lift above it, and when it folds too sharply to move.

use std::collections::{HashMap, HashSet};

use super::decal_host::face_values;
use super::decal_host_polygon::{add, cross, dot, face_size, length, scale, sub, Vec3};
use super::decal_host_split::face_nodes;
use super::decal_paint::node_places;
use super::decal_sheets::{corners, gap_range, sheets, DecalFace, SHEET_STEP_WEIGHT, TOUCH_GAP};
use super::lamp_lift::{layer, Layer, LAMP_SHEET};
use super::nearest_triangle::TriangleTree;
use super::{LARGE_HULL_DECAL_LIFT, MIN_DECAL_OFFSET_STRENGTH};
use crate::mtl::MtlFile;
use crate::nmc::NodeMeshCombo;
use crate::types::Mesh;

/// The furthest a card moves (metres). Measured on 22 ships: the lamps of the
/// Hyun need up to 14 mm and those of the Syulen 8 mm. Cards further under relief
/// have a surface between, but for two at 21 mm in the cargo bed of the Hyun.
const MAX_RAISE: f64 = 0.015;
/// How far over the relief the card ends (metres): one step of two decal sheets
/// at the smallest lift, so the two count as apart.
const GAP: f64 = SHEET_STEP_WEIGHT as f64 * MIN_DECAL_OFFSET_STRENGTH;
/// The smallest cosine between a face of the card and the way of its corner. A
/// corner goes further by one over it, so that each face clears the relief.
const MIN_CORNER_FACING: f64 = 0.5;

/// Whether two triangles that face the same way at all can hide each other, as in
/// `decal_paint`; the bevelled edge of a relief is not parallel to the card.
const ANY_FACING: f64 = 0.0;

fn bounds(triangle: &[Vec3; 3], margin: f64) -> (Vec3, Vec3) {
    let edge = |pick: fn(f64, f64) -> f64, margin: f64| {
        [0, 1, 2].map(|axis| pick(pick(triangle[0][axis], triangle[1][axis]), triangle[2][axis]) + margin)
    };
    (edge(f64::min, -margin), edge(f64::max, margin))
}

/// Move the lamps of `mesh` that blend over the relief above them. `nmc`: the
/// nodes when each is written as its own object, else `None`. Relief counts for
/// the lamps of its own object; a surface in the way counts from every object.
pub(super) fn raise_lamps(mesh: &mut Mesh, materials: &Option<MtlFile>, nmc: Option<&NodeMeshCombo>) {
    let layers = face_values(mesh, materials, Layer::Other, layer);
    if !layers.contains(&Layer::Lamp) || !layers.contains(&Layer::Relief) {
        return;
    }
    let layers = layers.as_slice();
    let nodes = if nmc.is_some() { face_nodes(mesh) } else { vec![0; layers.len()] };
    let faces_of = |wanted: Layer| (0..layers.len()).filter(move |&face| layers[face] == wanted);
    let lamps = faces_of(Layer::Lamp)
        .map(|face| DecalFace { face, material: LAMP_SHEET, node: nodes[face], plain: false })
        .collect::<Vec<_>>();
    let triangles = lamps.iter().map(|lamp| corners(mesh, lamp.face)).collect::<Vec<_>>();
    let sheet_of = sheets(&lamps, &triangles);

    // How far each sheet must go up.
    let mut ways: HashMap<usize, f64> = HashMap::new();
    let tree = TriangleTree::new(triangles.clone());
    for face in faces_of(Layer::Relief) {
        let relief = corners(mesh, face);
        // As far as a relief looks for its host.
        let reach = face_size(&relief);
        let (min, max) = bounds(&relief, reach);
        for index in tree.overlapping(min, max).into_iter().filter(|&index| lamps[index].node == nodes[face]) {
            if let Some((low, high)) = gap_range(&triangles[index], &relief, ANY_FACING) {
                if high > TOUCH_GAP && low < reach {
                    let way = ways.entry(sheet_of[index]).or_insert(0.0);
                    *way = way.max(high + GAP);
                }
            }
        }
    }
    ways.retain(|_, way| *way <= MAX_RAISE);
    if ways.is_empty() {
        return;
    }

    // A surface in the way, in the space of the asset.
    let places = nmc.map(node_places);
    let placed = |face: usize| {
        let points = corners(mesh, face);
        let Some(places) = &places else { return Some(points) };
        let place = places.get(nodes[face] as usize).copied().flatten()?;
        let mut points = points.map(|point| place.transform_point3(point.into()).into());
        // A mirror turns the winding round.
        if place.matrix3.determinant() < 0.0 {
            points.swap(1, 2);
        }
        Some(points)
    };
    let covers = faces_of(Layer::Cover).filter_map(placed).collect::<Vec<[Vec3; 3]>>();
    let tree = TriangleTree::new(covers.clone());
    let mut kept = HashSet::new();
    for (lamp, sheet) in lamps.iter().zip(&sheet_of) {
        let Some(way) = ways.get(sheet).filter(|_| !kept.contains(sheet)) else { continue };
        let clear = way + LARGE_HULL_DECAL_LIFT;
        let free = placed(lamp.face).is_some_and(|triangle| {
            let (min, max) = bounds(&triangle, clear);
            !tree.overlapping(min, max).into_iter().any(|index| {
                gap_range(&triangle, &covers[index], ANY_FACING).is_some_and(|(low, high)| high > TOUCH_GAP && low < clear)
            })
        });
        if !free {
            kept.insert(*sheet);
        }
    }

    // The normals of the faces at each corner position of a sheet, by area.
    let key = |point: Vec3| point.map(|x| (x + 0.0).to_bits());
    let mut at_corner: HashMap<_, Vec<Vec3>> = HashMap::new();
    for (triangle, &sheet) in triangles.iter().zip(&sheet_of) {
        let normal = cross(sub(triangle[1], triangle[0]), sub(triangle[2], triangle[0]));
        if length(normal) > 0.0 {
            triangle.iter().for_each(|&corner| at_corner.entry((sheet, key(corner))).or_default().push(normal));
        }
    }
    let mut lamp_of_vertex = vec![None; mesh.positions.len()];
    for (lamp, &sheet) in lamps.iter().zip(&sheet_of) {
        mesh.indices[lamp.face * 3..lamp.face * 3 + 3].iter().for_each(|&vertex| lamp_of_vertex[vertex as usize] = Some(sheet));
    }
    // A vertex that another surface uses too cannot move without it.
    for face in (0..layers.len()).filter(|&face| layers[face] != Layer::Lamp) {
        kept.extend(mesh.indices[face * 3..face * 3 + 3].iter().filter_map(|&vertex| lamp_of_vertex[vertex as usize]));
    }
    let mut moved = Vec::new();
    for (vertex, sheet) in lamp_of_vertex.iter().enumerate() {
        let Some((sheet, way)) = sheet.and_then(|sheet| Some((sheet, ways.get(&sheet)?))) else { continue };
        let point = mesh.positions[vertex].map(f64::from);
        let Some(normals) = at_corner.get(&(sheet, key(point))) else { continue };
        let sum = normals.iter().fold([0.0; 3], |sum, &normal| add(sum, normal));
        let up = scale(sum, 1.0 / length(sum));
        let facing = normals.iter().map(|&normal| dot(up, normal) / length(normal)).fold(1.0, f64::min);
        // Not a number where the normals cancel out.
        if facing >= MIN_CORNER_FACING {
            moved.push((vertex, sheet, add(point, scale(up, way / facing))));
        } else {
            kept.insert(sheet);
        }
    }
    for (vertex, sheet, point) in moved {
        if !kept.contains(&sheet) {
            mesh.positions[vertex] = point.map(|x| x as f32);
        }
    }
    for (sheet, way) in &ways {
        let [x, y, z] = triangles[*sheet][0];
        let what = if kept.contains(sheet) { "keeps its place under" } else { "goes up over" };
        log::debug!("[blend] lamp at ({x:.2}, {y:.2}, {z:.2}) {what} relief {:.2} mm above it", way * 1e3);
    }
}
