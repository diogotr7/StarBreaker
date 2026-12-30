//! Coincident duplicate triangles on opaque materials (WOR-2278, WOR-2305,
//! WOR-3545, WOR-4314, WOR-4315).
//!
//! Some game meshes store a surface twice: a second copy of a submesh's
//! triangles on its own vertices (the left hand of the male body `.skinm`, a
//! Star Runner nacelle). On an opaque material the game shows one copy; a
//! path tracer hits the other with its shadow and SSS rays and shades the
//! part darker. On a blended material (the engine's pass blend state,
//! [`SubMaterial::draws_blended`]) both copies draw and the surface is
//! denser, so the copy stays.
//!
//! - [`drop_opaque_coincident_triangles`]: the drop for a loaded mesh and its
//!   resolved materials, for a mesh that must keep its vertices.
//! - [`cut_opaque_covered_triangles`]: the same drop, and the cut of the faces
//!   covered in part (`pipeline::entity_export::load_single_mesh`).
//! - [`drop_coincident_triangles`]: the drop with the comparison
//!   ([`CopyRule`]) that a function gives for each submesh.
//!
//! A triangle is a copy when a later triangle of the same submesh has the
//! same three vertices in the same cyclic order. The LAST copy stays: the
//! game draws its opaque passes (Z prepass and G-buffer) with depth writes
//! and the depth test `GREATER_OR_EQUAL` (read from a RenderDoc capture), so
//! at an equal depth the later triangle of the index buffer replaces the
//! earlier one.
//!
//! Which vertices are the same depends on the material:
//!
//! - [`CopyRule::SamePlace`]: the same position and skin influences (joint
//!   and weight of each nonzero weight). For a surface that covers every
//!   pixel ([`SubMaterial::covers_every_pixel`]): the last copy hides the
//!   others whatever their UVs, normal and colour.
//! - [`CopyRule::SameLook`]: also the same UVs, normal and vertex colour. For
//!   a surface that can cut pixels out (alpha test, hair cards): the other
//!   copy shows through the holes unless its holes are the same.
//!
//! Under [`CopyRule::SamePlace`] a face also goes when later faces of the
//! submesh cover all of it, cut into triangles in another way (a patch across
//! the diagonal of a plate; [`crate::mesh_cover`]). A face covered only in
//! part loses that part: the triangles that are left take its place in the
//! index buffer, on new vertices where they need them ([`crate::mesh_cut`]).
//! Faces that can move apart stay: triangles whose corners or covers differ
//! in skin influences, and meshes with morph targets.
//!
//! All values compare by their bits. The tangent frame is never compared (the
//! copies of the male body's hand differ in tangent bits). A reversed-winding
//! twin (a back face) is a different triangle and stays. The file's vertices
//! are kept, in their order, and new ones follow them. The character rig
//! reshapes by vertex index and needs the file's number of vertices, so a
//! character part is dropped from but never cut. Submesh index ranges shift
//! to the new index buffer.

use std::collections::{HashMap, HashSet};

use crate::mesh_cover::{Cover, Triangle, covered_triangles};
use crate::mesh_cut::{PartVertices, can_add_vertices};
use crate::mtl::{MtlFile, SubMaterial};
use crate::types::{Mesh, SubMesh};

/// Which vertices count as the same when a submesh is searched for copies
/// (see the module docs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyRule {
    SamePlace,
    SameLook,
}

/// Drop the coincident copies (see the module docs) in the submeshes whose
/// resolved material ([`crate::material_slots`]) draws opaque. Without
/// materials nothing is dropped. Returns the number of triangles dropped.
pub fn drop_opaque_coincident_triangles(mesh: &mut Mesh, materials: Option<&MtlFile>) -> usize {
    materials.map_or(0, |mtl| drop_coincident_triangles(mesh, |s| opaque_rule(mtl, s)))
}

/// [`drop_opaque_coincident_triangles`], and cut the faces that later faces
/// cover only in part, which can add vertices (see the module docs). Returns
/// the number of triangles dropped or cut.
pub fn cut_opaque_covered_triangles(mesh: &mut Mesh, materials: Option<&MtlFile>) -> usize {
    materials.map_or(0, |mtl| {
        let cut = can_add_vertices(mesh);
        drop_or_cut(mesh, |s| opaque_rule(mtl, s), cut)
    })
}

/// The rule for a submesh by its resolved material; `None` when it blends.
fn opaque_rule(mtl: &MtlFile, submesh: &SubMesh) -> Option<CopyRule> {
    let material: &SubMaterial = mtl.materials.get(submesh.material_id as usize)?;
    match (material.draws_blended(), material.covers_every_pixel()) {
        (true, _) => None,
        (false, true) => Some(CopyRule::SamePlace),
        (false, false) => Some(CopyRule::SameLook),
    }
}

/// Drop each triangle that later triangles of its submesh repeat or cover, by
/// the rule that `rule` gives for the submesh (`None`: keep all), shift the
/// submesh index ranges, and return the number of triangles dropped.
pub fn drop_coincident_triangles(mesh: &mut Mesh, rule: impl Fn(&SubMesh) -> Option<CopyRule>) -> usize {
    drop_or_cut(mesh, rule, false)
}

/// [`drop_coincident_triangles`]; with `cut`, also cut the triangles that are
/// covered in part.
fn drop_or_cut(mesh: &mut Mesh, rule: impl Fn(&SubMesh) -> Option<CopyRule>, cut: bool) -> usize {
    let indices = &mesh.indices;
    // What is left of a cut triangle, by its first index slot.
    let mut parts: HashMap<usize, Vec<[[f64; 3]; 3]>> = HashMap::new();
    let mut dropped = vec![false; indices.len()];
    let mut count = 0;
    for wanted in [CopyRule::SamePlace, CopyRule::SameLook] {
        let mut submeshes = mesh.submeshes.iter().filter(|s| rule(s) == Some(wanted)).peekable();
        if submeshes.peek().is_none() {
            continue;
        }
        let ids = vertex_ids(mesh, wanted);
        let covers = wanted == CopyRule::SamePlace && mesh.morph_targets.is_empty();
        let motions = covers.then(|| motion_ids(mesh));
        for submesh in submeshes {
            let start = (submesh.first_index as usize).min(indices.len());
            let end = (start + submesh.num_indices as usize).min(indices.len());
            let mut seen = HashSet::new();
            // From the last triangle back: the first one met is the one shown.
            for (t, tri) in indices[start..end].chunks_exact(3).enumerate().rev() {
                let id = |i: u32| ids.get(i as usize).copied();
                let (Some(a), Some(b), Some(c)) = (id(tri[0]), id(tri[1]), id(tri[2])) else { continue };
                // Rotate the smallest id first: same cyclic order, same key.
                let key = if a <= b && a <= c { [a, b, c] } else if b <= c { [b, c, a] } else { [c, a, b] };
                if !seen.insert(key) {
                    let at = start + 3 * t;
                    dropped[at..at + 3].fill(true);
                    count += 1;
                }
            }
            let Some(motions) = &motions else { continue };
            let triangles: Vec<Option<Triangle>> = (start..end - (end - start) % 3)
                .step_by(3)
                .map(|at| if dropped[at] { None } else { triangle(mesh, motions, &indices[at..at + 3]) })
                .collect();
            for (t, cover) in covered_triangles(&triangles).into_iter().enumerate() {
                let at = start + 3 * t;
                match cover {
                    Cover::All => {}
                    Cover::Part(left) if cut => _ = parts.insert(at, left),
                    Cover::Part(_) | Cover::Nothing => continue,
                }
                dropped[at..at + 3].fill(true);
                count += 1;
            }
        }
    }
    if count == 0 {
        return 0;
    }
    // moved[i]: where slot i starts in the new index buffer.
    let mut moved = Vec::with_capacity(dropped.len() + 1);
    let old = std::mem::take(&mut mesh.indices);
    let mut new = Vec::with_capacity(old.len());
    for (slot, &index) in old.iter().enumerate() {
        moved.push(new.len() as u32);
        if let Some(left) = parts.get(&slot) {
            let mut vertices = PartVertices::new([index, old[slot + 1], old[slot + 2]]);
            new.extend(left.iter().flatten().map(|&weights| vertices.at(mesh, weights)));
        }
        if !dropped[slot] {
            new.push(index);
        }
    }
    moved.push(new.len() as u32);
    mesh.indices = new;
    for submesh in &mut mesh.submeshes {
        let start = (submesh.first_index as usize).min(dropped.len());
        let end = (start + submesh.num_indices as usize).min(dropped.len());
        submesh.first_index = moved[start];
        submesh.num_indices = moved[end] - moved[start];
    }
    count
}

/// The triangle on the vertices `corners`; `None` when its corners do not
/// move together.
pub(crate) fn triangle(mesh: &Mesh, motions: &[u32], corners: &[u32]) -> Option<Triangle> {
    let position = |i: usize| mesh.positions.get(corners[i] as usize).copied();
    let motion = |i: usize| motions.get(corners[i] as usize).copied();
    let first = motion(0)?;
    (motion(1)? == first && motion(2)? == first)
        .then_some(Triangle { corners: [position(0)?, position(1)?, position(2)?], motion: first })
}

/// One id per vertex; vertices share an id exactly when their skin influences
/// hold the same bits.
pub(crate) fn motion_ids(mesh: &Mesh) -> Vec<u32> {
    if mesh.skin.is_none() {
        return vec![0; mesh.positions.len()];
    }
    ids_by(mesh.positions.len(), |v, key| push_influences(mesh, v, key))
}

/// Append the joint and weight of each nonzero weight of vertex `v`.
fn push_influences(mesh: &Mesh, v: usize, key: &mut Vec<u32>) {
    let Some(skin) = &mesh.skin else { return };
    if let (Some(joints), Some(weights)) = (skin.joints.get(v), skin.weights.get(v)) {
        for (j, w) in joints.iter().zip(weights).filter(|(_, w)| **w != 0.0) {
            key.extend([u32::from(*j), w.to_bits()]);
        }
    }
}

/// One id per vertex; vertices share an id exactly when `write_key` writes
/// the same key for them.
fn ids_by(vertices: usize, write_key: impl Fn(usize, &mut Vec<u32>)) -> Vec<u32> {
    let mut table: HashMap<Vec<u32>, u32> = HashMap::with_capacity(vertices);
    let mut key = Vec::new();
    (0..vertices)
        .map(|v| {
            key.clear();
            write_key(v, &mut key);
            if let Some(&id) = table.get(&key) {
                return id;
            }
            let id = table.len() as u32;
            table.insert(key.clone(), id);
            id
        })
        .collect()
}

/// One id per vertex; vertices share an id exactly when the values that `rule`
/// compares ([`CopyRule`]) hold the same bits.
fn vertex_ids(mesh: &Mesh, rule: CopyRule) -> Vec<u32> {
    fn bits(v: &[f32]) -> impl Iterator<Item = u32> + '_ {
        v.iter().map(|f| f.to_bits())
    }
    ids_by(mesh.positions.len(), |v, key| {
        key.extend(bits(&mesh.positions[v]));
        if rule == CopyRule::SameLook {
            for stream in [&mesh.uvs, &mesh.secondary_uvs] {
                match stream.as_ref().and_then(|s| s.get(v)) {
                    Some(uv) => key.extend(bits(uv)),
                    None => key.push(u32::MAX),
                }
            }
            if let Some(n) = mesh.normals.as_ref().and_then(|n| n.get(v)) {
                key.extend(bits(n));
            }
            if let Some(c) = mesh.colors.as_ref().and_then(|c| c.get(v)) {
                key.push(u32::from_le_bytes(*c));
            }
        }
        push_influences(mesh, v, key);
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh_rig::{MAX_INFLUENCES, MorphTarget, Skin};

    fn submesh(material_id: u32, first_index: u32, num_indices: u32) -> SubMesh {
        SubMesh {
            zone: None,
            material_name: None,
            material_id,
            source_material_id: Some(material_id),
            first_index,
            num_indices,
            first_vertex: 0,
            num_vertices: 0,
            node_parent_index: 0,
        }
    }

    /// Submesh 0: triangle (0,1,2), its copy on vertices (3,4,5), its
    /// reversed-winding twin (0,2,1) and a twin on vertices (6,7,8) whose UVs
    /// differ. Submesh 1: triangle (0,1,2) again (other submesh: kept).
    fn mesh() -> Mesh {
        let tri = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let positions: Vec<[f32; 3]> = tri.iter().chain(&tri).chain(&tri).copied().collect();
        let mut uvs = vec![[0.0f32, 0.0]; 9];
        uvs[6] = [1.0, 1.0];
        let mut weights = [0.0; MAX_INFLUENCES];
        weights[0] = 1.0;
        Mesh {
            positions,
            indices: vec![0, 1, 2, 3, 4, 5, 0, 2, 1, 6, 7, 8, 0, 1, 2],
            uvs: Some(uvs),
            secondary_uvs: None,
            normals: Some(vec![[0.0, 0.0, 1.0]; 9]),
            // Tangents differ between the copies: not compared.
            tangents: Some((0..9).map(|i| [i as f32, 0.0, 0.0, 1.0]).collect()),
            colors: None,
            submeshes: vec![submesh(0, 0, 12), submesh(1, 12, 3)],
            model_min: [0.0; 3],
            model_max: [1.0; 3],
            scaling_min: [0.0; 3],
            scaling_max: [1.0; 3],
            skin: Some(Skin { joint_names: vec!["a".into(), "b".into()], joints: vec![[0; MAX_INFLUENCES]; 9], weights: vec![weights; 9] }),
            morph_targets: Vec::new(),
        }
    }

    #[test]
    fn drops_only_the_coincident_copy_and_shifts_later_submeshes() {
        let mut mesh = mesh();
        assert_eq!(drop_coincident_triangles(&mut mesh, |_| Some(CopyRule::SameLook)), 1);
        assert_eq!(mesh.indices, vec![3, 4, 5, 0, 2, 1, 6, 7, 8, 0, 1, 2], "the later copy stays");
        assert_eq!((mesh.submeshes[0].first_index, mesh.submeshes[0].num_indices), (0, 9));
        assert_eq!((mesh.submeshes[1].first_index, mesh.submeshes[1].num_indices), (9, 3));
        assert_eq!(mesh.positions.len(), 9, "vertices stay");
    }

    /// A copy whose skin weights differ is a different surface; a joint
    /// index under a zero weight is not an influence.
    #[test]
    fn compares_nonzero_skin_influences() {
        let mut mesh = mesh();
        mesh.skin.as_mut().unwrap().joints[4][3] = 1;
        assert_eq!(drop_coincident_triangles(&mut mesh, |_| Some(CopyRule::SameLook)), 1);
        let mut mesh = self::mesh();
        let skin = mesh.skin.as_mut().unwrap();
        skin.joints[4][1] = 1;
        skin.weights[4][..2].copy_from_slice(&[0.5, 0.5]);
        assert_eq!(drop_coincident_triangles(&mut mesh, |_| Some(CopyRule::SameLook)), 0);
    }

    /// Where a surface can cut pixels out, a copy whose vertex colour differs
    /// is a different surface and stays.
    #[test]
    fn compares_vertex_colours() {
        let mut mesh = mesh();
        mesh.colors = Some(vec![[255; 4]; 9]);
        assert_eq!(drop_coincident_triangles(&mut mesh.clone(), |_| Some(CopyRule::SameLook)), 1);
        mesh.colors.as_mut().unwrap()[5] = [0, 255, 255, 255];
        assert_eq!(drop_coincident_triangles(&mut mesh, |_| Some(CopyRule::SameLook)), 0);
    }

    /// The gate: a copy on a blended material (hair cap, alpha blend) stays;
    /// on an opaque one (hair cards, G-buffer) it goes; no materials, no drop.
    #[test]
    fn drops_only_on_opaque_materials() {
        let xml = |mask: &str| {
            format!(r#"<Material><SubMaterials><Material Name="m" Shader="HairPBR" Opacity="1" StringGenMask="{mask}"/></SubMaterials></Material>"#)
        };
        let mtl = |mask: &str| crate::mtl::parse_mtl(&crate::test_xml::encode(&xml(mask))).unwrap();
        assert_eq!(drop_opaque_coincident_triangles(&mut mesh(), Some(&mtl("%HAIR_CAP"))), 0);
        assert_eq!(drop_opaque_coincident_triangles(&mut mesh(), Some(&mtl("%HAIR_CARDS"))), 1);
        assert_eq!(drop_opaque_coincident_triangles(&mut mesh(), None), 0);
    }

    /// WOR-3545: on a solid material the later of two faces in one place hides
    /// the other, also when their UVs, normal and colour differ. A material
    /// that can cut pixels out (alpha test, hair cards) keeps both; so does a
    /// decal. The reversed face and the other submesh's face stay.
    #[test]
    fn solid_material_keeps_the_last_face_in_one_place_whatever_its_look() {
        let mut twins = mesh();
        twins.colors = Some((0..9).map(|v| [v * 20, 255, 255, 255]).collect());
        twins.normals = Some((0..9).map(|v| if v < 3 { [0.0, 0.0, 1.0] } else { [0.0, 0.046, 0.999] }).collect());
        let dropped = |attributes: &str| {
            let sub = format!(r#"<Material Name="m" Opacity="1" {attributes}/>"#);
            let xml = format!("<Material><SubMaterials>{sub}{sub}</SubMaterials></Material>");
            let mtl = crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).unwrap();
            let mut mesh = twins.clone();
            (drop_opaque_coincident_triangles(&mut mesh, Some(&mtl)), mesh)
        };
        let (count, solid) = dropped(r#"Shader="HardSurface""#);
        assert_eq!(count, 2);
        assert_eq!(solid.indices, vec![0, 2, 1, 6, 7, 8, 0, 1, 2]);
        assert_eq!((solid.submeshes[0].first_index, solid.submeshes[0].num_indices), (0, 6));
        assert_eq!((solid.submeshes[1].first_index, solid.submeshes[1].num_indices), (6, 3));
        for keeps in [
            r#"Shader="HardSurface" AlphaTest="0.5""#,
            r#"Shader="HairPBR" StringGenMask="%HAIR_CARDS""#,
            r#"Shader="MeshDecal""#,
            r#"Shader="Illum" StringGenMask="%DECAL""#,
        ] {
            assert_eq!(dropped(keeps).0, 0, "{keeps}");
        }
    }

    /// Faces in one place whose skin weights differ move apart: both stay.
    #[test]
    fn same_place_compares_skin_influences() {
        let mut mesh = mesh();
        let skin = mesh.skin.as_mut().unwrap();
        for v in [4, 7] {
            skin.joints[v][1] = 1;
            skin.weights[v][..2].copy_from_slice(&[v as f32 / 10.0, 1.0 - v as f32 / 10.0]);
        }
        assert_eq!(drop_coincident_triangles(&mut mesh, |_| Some(CopyRule::SamePlace)), 0);
    }

    /// Submesh 0: a patch (two triangles) that crosses the diagonal of a later
    /// plate (two triangles). Submesh 1: one more triangle of the plate.
    fn patch_under_plate() -> Mesh {
        let square = |lo: f32, hi: f32| [[lo, lo, 0.0], [hi, lo, 0.0], [hi, hi, 0.0], [lo, hi, 0.0]];
        let mut mesh = mesh();
        mesh.positions = [square(0.3, 0.7), square(0.0, 1.0)].concat();
        // The patch is cut along the other diagonal.
        mesh.indices = vec![0, 1, 3, 1, 2, 3, 4, 5, 6, 4, 6, 7, 4, 5, 6];
        mesh.submeshes = vec![submesh(0, 0, 12), submesh(1, 12, 3)];
        (mesh.uvs, mesh.normals, mesh.tangents) = (None, None, None);
        let skin = mesh.skin.as_mut().unwrap();
        skin.joints.truncate(8);
        skin.weights.truncate(8);
        mesh
    }

    /// WOR-4314: later faces that cover a face together hide it, though no
    /// corner is the same (the Valkyrie turret seat).
    #[test]
    fn solid_material_drops_a_face_that_later_faces_cover_together() {
        let dropped = |attributes: &str, mut mesh: Mesh| {
            let sub = format!(r#"<Material Name="m" Opacity="1" {attributes}/>"#);
            let xml = format!("<Material><SubMaterials>{sub}{sub}</SubMaterials></Material>");
            let mtl = crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).unwrap();
            (drop_opaque_coincident_triangles(&mut mesh, Some(&mtl)), mesh)
        };
        let solid = r#"Shader="HardSurface""#;
        let (count, mesh) = dropped(solid, patch_under_plate());
        assert_eq!(count, 2);
        assert_eq!(mesh.indices, vec![4, 5, 6, 4, 6, 7, 4, 5, 6]);
        assert_eq!((mesh.submeshes[0].first_index, mesh.submeshes[0].num_indices), (0, 6));
        assert_eq!((mesh.submeshes[1].first_index, mesh.submeshes[1].num_indices), (6, 3));
        for keeps in [
            r#"Shader="HardSurface" AlphaTest="0.5""#,
            r#"Shader="HairPBR" StringGenMask="%HAIR_CARDS""#,
            r#"Shader="MeshDecal""#,
        ] {
            assert_eq!(dropped(keeps, patch_under_plate()).0, 0, "{keeps}");
        }
        // The plate in another submesh does not hide the patch.
        let mut apart = patch_under_plate();
        apart.submeshes = vec![submesh(0, 0, 6), submesh(1, 6, 9)];
        assert_eq!(dropped(solid, apart).0, 1, "only the plate's own copy");
        // The last face is the one shown: a patch after the plate stays.
        let mut on_top = patch_under_plate();
        on_top.indices = vec![4, 5, 6, 4, 6, 7, 0, 1, 3, 1, 2, 3, 4, 5, 6];
        assert_eq!(dropped(solid, on_top).0, 0);
    }

    /// WOR-4315: later faces over a part of a face take only that part away,
    /// and what is left is on the face's own place in the index buffer. A
    /// mesh that must keep its vertices keeps the face.
    #[test]
    fn solid_material_cuts_a_face_that_later_faces_cover_in_part() {
        let xml = r#"<Material><SubMaterials><Material Name="m" Shader="HardSurface" Opacity="1"/><Material Name="n" Shader="HardSurface" Opacity="1"/></SubMaterials></Material>"#;
        let mtl = crate::mtl::parse_mtl(&crate::test_xml::encode(xml)).unwrap();
        // The plate first, the patch on it after.
        let mut mesh = patch_under_plate();
        mesh.indices = vec![4, 5, 6, 4, 6, 7, 0, 1, 3, 1, 2, 3, 4, 5, 6];
        mesh.uvs = Some(mesh.positions.iter().map(|p| [p[0], p[1]]).collect());
        assert_eq!(drop_opaque_coincident_triangles(&mut mesh.clone(), Some(&mtl)), 0);
        assert_eq!(cut_opaque_covered_triangles(&mut mesh, Some(&mtl)), 2, "both halves of the plate");
        let area = |mesh: &Mesh, submesh: &SubMesh| -> f32 {
            let range = submesh.first_index as usize..(submesh.first_index + submesh.num_indices) as usize;
            mesh.indices[range]
                .chunks_exact(3)
                .map(|t| {
                    let [a, b, c] = [0, 1, 2].map(|i| mesh.positions[t[i] as usize]);
                    ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])) / 2.0
                })
                .sum()
        };
        assert!((area(&mesh, &mesh.submeshes[0]) - 1.0).abs() < 1e-4, "plate and patch cover the plate once");
        let end = mesh.submeshes[0].num_indices as usize;
        assert_eq!(mesh.indices[end - 6..], [0, 1, 3, 1, 2, 3, 4, 5, 6], "the patch stays after the plate");
        assert_eq!((mesh.submeshes[1].first_index as usize, mesh.submeshes[1].num_indices), (end, 3));
        assert!(mesh.positions.len() > 8 && can_add_vertices(&mesh));
        for (p, uv) in mesh.positions.iter().zip(mesh.uvs.as_ref().unwrap()) {
            assert!((p[0] - uv[0]).abs() < 1e-6 && (p[1] - uv[1]).abs() < 1e-6, "the picture does not move");
        }
        assert_eq!(cut_opaque_covered_triangles(&mut mesh, Some(&mtl)), 0, "nothing is left to cut");
    }

    /// Faces that can move apart both stay.
    #[test]
    fn a_covered_face_that_can_move_alone_stays() {
        let same_place = |mesh: &mut Mesh| drop_coincident_triangles(mesh, |_| Some(CopyRule::SamePlace));
        // The patch on another joint than the plate, then one corner of it.
        for vertices in [0..4, 1..2] {
            let mut mesh = patch_under_plate();
            for v in vertices {
                mesh.skin.as_mut().unwrap().joints[v][0] = 1;
            }
            assert_eq!(same_place(&mut mesh), 0);
        }
        let mut mesh = patch_under_plate();
        mesh.morph_targets = vec![MorphTarget { name: "smile".into(), position_deltas: vec![[0.0, 0.0, 0.1]; 8], normal_deltas: None }];
        assert_eq!(same_place(&mut mesh), 0);
    }
}
