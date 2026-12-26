//! Blender 5.1 custom split normals: per-vertex normals encoded as the
//! `custom_normal` corner attribute (`INT16_2D`, one `short2` per corner).
//!
//! Blender stores custom normals relative to each corner's *fan space* (the
//! smooth fan of face corners around a vertex): `x` scales the angle away from
//! the fan's default normal, `y` the angle around it from the fan's first edge.
//! Unlike a free `FLOAT3` `custom_normal` attribute, this encoding follows the
//! surface when an Armature modifier or shape key deforms the mesh.
//!
//! [`encode_polygon_normals`] mirrors Blender 5.1's
//! `normals_split_custom_set_from_vertices` (`mesh_normals.cc`) for a smooth
//! polygon mesh with no sharp edges or faces: the same face normals
//! (`face_normal_calc`: two edges of a triangle, the diagonals of a quad,
//! Newell's sum for a larger face), the same fans (split at boundary,
//! non-manifold and flipped-winding edges), the same fan normals
//! (angle-weighted face normals, `safe_acos_approx`) and the same space
//! definition, so Blender decodes exactly the given normals.
//! [`decode_polygon_normals`] is the reverse (Blender's corner normals for
//! given data), used to verify an encoding. [`encode_vertex_normals`] and
//! [`decode_corner_normals`] are the same for a triangle list.
//! [`short2_data`] serializes the result. The `corner` module encodes one
//! normal per *corner*, where edges become sharp, and decodes a mesh with sharp
//! edges and faces.

mod corner;
use corner::SharpTags;
pub use corner::{CornerMesh, CornerNormals, decode_mesh_normals, encode_corner_normals, vector_normalized};

/// Name of the custom-normal attribute (corner domain, `INT16_2D`).
pub const CUSTOM_NORMAL_ATTRIBUTE: &str = "custom_normal";

type V3 = [f32; 3];

/// `LNOR_SPACE_TRIGO_THRESHOLD`.
const TRIGO_THRESHOLD: f32 = 1.0 - 1e-4;
const PI2: f32 = std::f32::consts::PI * 2.0;

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale(a: V3, s: f32) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}

fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// `math::normalize`: zero for tiny or NaN input.
fn normalize(v: V3) -> V3 {
    let len_sq = dot(v, v);
    if len_sq > 1.0e-35 {
        let len = len_sq.sqrt();
        [v[0] / len, v[1] / len, v[2] / len]
    } else {
        [0.0; 3]
    }
}

/// π/2, as Blender's acos has it.
const HALF_PI: f32 = std::f32::consts::FRAC_PI_2;
/// π/2, one bit lower: the encoders of one normal per vertex use it, and with [`HALF_PI`] some of the
/// `custom_normal` values in the mesh files would change by one step (WOR-3848).
const VERTEX_ENCODER_HALF_PI: f32 = f32::from_bits(HALF_PI.to_bits() - 1);

/// `math::safe_acos_approx` (Blender's fast acos, max error 4.5e-5). The
/// encoder must use it too: Blender's decoder scales by angles computed with it.
fn safe_acos_approx(x: f32, half_pi: f32) -> f32 {
    let f = x.abs();
    let m = if f < 1.0 { 1.0 - (1.0 - f) } else { 1.0 };
    let a = (1.0 - m).sqrt() * (half_pi + m * (-0.213_300_99 + m * (0.077_980_48 + m * -0.021_640_95)));
    if x < 0.0 { std::f32::consts::PI - a } else { a }
}

fn unit_float_to_short(v: f32) -> i16 {
    (v * i16::MAX as f32 + 0.5).floor() as i16
}

fn unit_short_to_float(v: i16) -> f32 {
    v as f32 / i16::MAX as f32
}

/// Blender's `CornerNormalSpace`; `ref_alpha == ref_beta == 0` marks it invalid.
#[derive(Debug, Clone, Copy, Default)]
struct Space {
    vec_lnor: V3,
    vec_ref: V3,
    vec_ortho: V3,
    ref_alpha: f32,
    ref_beta: f32,
}

/// `corner_fan_space_define`.
fn define_space(lnor: V3, vec_ref: V3, vec_other: V3, edge_vectors: &[V3], half_pi: f32) -> Space {
    let mut space = Space::default();
    let dtp_ref = dot(vec_ref, lnor);
    let dtp_other = dot(vec_other, lnor);
    if dtp_ref.abs() >= TRIGO_THRESHOLD || dtp_other.abs() >= TRIGO_THRESHOLD {
        return space;
    }
    space.vec_lnor = lnor;
    space.ref_alpha = if edge_vectors.is_empty() {
        (safe_acos_approx(dot(vec_ref, lnor), half_pi) + safe_acos_approx(dot(vec_other, lnor), half_pi)) / 2.0
    } else {
        let mut alpha = 0.0f32;
        for &v in edge_vectors {
            alpha += safe_acos_approx(dot(v, lnor), half_pi);
        }
        alpha / edge_vectors.len() as f32
    };
    space.vec_ref = normalize(sub(vec_ref, scale(lnor, dtp_ref)));
    space.vec_ortho = normalize(cross(lnor, space.vec_ref));
    let other = normalize(sub(vec_other, scale(lnor, dtp_other)));
    let dtp = dot(space.vec_ref, other);
    space.ref_beta = if dtp < TRIGO_THRESHOLD {
        let beta = safe_acos_approx(dtp, half_pi);
        if dot(space.vec_ortho, other) < 0.0 { PI2 - beta } else { beta }
    } else {
        PI2
    };
    space
}

/// `corner_space_custom_normal_to_data`.
fn normal_to_data(space: &Space, custom: V3, half_pi: f32) -> [i16; 2] {
    let near_default = (0..3).all(|i| (space.vec_lnor[i] - custom[i]).abs() <= 1e-4);
    if custom == [0.0; 3] || near_default {
        return [0, 0];
    }
    let cos_alpha = dot(space.vec_lnor, custom);
    let alpha = safe_acos_approx(cos_alpha, half_pi);
    let x = if alpha > space.ref_alpha {
        unit_float_to_short(-(PI2 - alpha) / (PI2 - space.ref_alpha))
    } else {
        unit_float_to_short(alpha / space.ref_alpha)
    };
    let vec = normalize(add(scale(space.vec_lnor, -cos_alpha), custom));
    let cos_beta = dot(space.vec_ref, vec);
    let y = if cos_beta < TRIGO_THRESHOLD {
        let mut beta = safe_acos_approx(cos_beta, half_pi);
        if dot(space.vec_ortho, vec) < 0.0 {
            beta = PI2 - beta;
        }
        if beta > space.ref_beta {
            unit_float_to_short(-(PI2 - beta) / (PI2 - space.ref_beta))
        } else {
            unit_float_to_short(beta / space.ref_beta)
        }
    } else {
        0
    };
    [x, y]
}

/// `corner_space_custom_data_to_normal`.
fn data_to_normal(space: &Space, data: [i16; 2]) -> V3 {
    if data[0] == 0 || space.ref_alpha == 0.0 || space.ref_beta == 0.0 {
        return space.vec_lnor;
    }
    let alphafac = unit_short_to_float(data[0]);
    let alpha = if alphafac > 0.0 { space.ref_alpha } else { PI2 - space.ref_alpha } * alphafac;
    let betafac = unit_short_to_float(data[1]);
    let mut out = scale(space.vec_lnor, alpha.cos());
    if betafac == 0.0 {
        out = add(out, scale(space.vec_ref, alpha.sin()));
    } else {
        let sinalpha = alpha.sin();
        let beta = if betafac > 0.0 { space.ref_beta } else { PI2 - space.ref_beta } * betafac;
        out = add(out, scale(space.vec_ref, sinalpha * beta.cos()));
        out = add(out, scale(space.vec_ortho, sinalpha * beta.sin()));
    }
    out
}

/// One face corner around the current vertex (`VertCornerInfo`); edges are
/// indices into the vertex's local edge list.
#[derive(Debug, Clone, Copy)]
struct CornerInfo {
    face: usize,
    corner: usize,
    corner_prev: usize,
    edge_prev: usize,
    edge_next: usize,
}

/// How an edge around the current vertex connects its corners (`VertEdgeInfo`).
#[derive(Debug, Clone, Copy)]
enum EdgeInfo {
    Uninitialized,
    One { corner: usize, towards_vert: bool },
    Two(usize, usize),
    Sharp,
}

/// `add_corner_to_edge` for an edge without a sharp tag: a second corner with the same
/// winding direction, or a third corner, makes the edge sharp.
fn add_corner_to_edge(info: &mut EdgeInfo, local_corner: usize, towards_vert: bool) {
    *info = match *info {
        EdgeInfo::Uninitialized => EdgeInfo::One { corner: local_corner, towards_vert },
        EdgeInfo::One { corner, towards_vert: first } if first != towards_vert => {
            EdgeInfo::Two(corner, local_corner)
        }
        _ => EdgeInfo::Sharp,
    };
}

/// `traverse_fan_local_corners`, bounded so malformed input cannot loop.
fn traverse_fan(corners: &[CornerInfo], edges: &[EdgeInfo], start: usize, fan: &mut Vec<usize>) {
    fan.clear();
    fan.push(start);
    let limit = corners.len();
    let mut current = start;
    let mut edge = corners[current].edge_next;
    let mut cyclic = false;
    while let EdgeInfo::Two(a, b) = edges[edge] {
        current = if a == current { b } else { a };
        if current == start {
            cyclic = true;
            break;
        }
        if fan.len() >= limit {
            break;
        }
        fan.push(current);
        edge = corners[current].edge_next;
    }
    fan.reverse();
    if cyclic {
        // Blender rotates a cyclic fan so its smallest corner index comes first.
        let first = (0..fan.len()).min_by_key(|&i| corners[fan[i]].corner).unwrap_or(0);
        fan.rotate_left(first);
        return;
    }
    current = start;
    edge = corners[current].edge_prev;
    while let EdgeInfo::Two(a, b) = edges[edge] {
        current = if current == a { b } else { a };
        if fan.len() >= limit {
            break;
        }
        fan.push(current);
        edge = corners[current].edge_prev;
    }
}

/// The face offsets of a triangle list (`indices`, three per face).
fn triangle_offsets(indices: &[u32]) -> Result<Vec<i32>, String> {
    if indices.len() % 3 != 0 {
        return Err(format!("custom normals: {} indices is not a triangle list", indices.len()));
    }
    Ok((0..=indices.len() / 3).map(|face| face as i32 * 3).collect())
}

fn validate(positions: &[V3], corner_verts: &[u32], offsets: &[i32], corner_values: usize) -> Result<(), String> {
    let well_formed = offsets.first() == Some(&0)
        && offsets.last() == Some(&(corner_verts.len() as i32))
        && offsets.windows(2).all(|w| w[1] - w[0] >= 3);
    if !well_formed {
        return Err(format!("custom normals: face offsets do not cover {} corners in faces of 3 or more", corner_verts.len()));
    }
    if corner_values != corner_verts.len() {
        return Err(format!("custom normals: {corner_values} corner values for {} corners", corner_verts.len()));
    }
    if let Some(&bad) = corner_verts.iter().find(|&&i| i as usize >= positions.len()) {
        return Err(format!("custom normals: index {bad} out of range for {} vertices", positions.len()));
    }
    Ok(())
}

/// `face_normal_calc`: a triangle's two edges, a quad's diagonals, Newell's
/// sum for a larger face; +Z for a degenerate face.
fn face_normal(positions: &[V3], face: &[u32]) -> V3 {
    let p = |i: usize| positions[face[i] as usize];
    let n = match face.len() {
        3 => cross(sub(p(0), p(1)), sub(p(1), p(2))),
        4 => cross(sub(p(0), p(2)), sub(p(1), p(3))),
        len => {
            let mut sum = [0.0f32; 3];
            let mut prev = p(len - 1);
            for i in 0..len {
                let cur = p(i);
                // `add_newell_cross_v3_v3v3`
                sum[0] += (prev[1] - cur[1]) * (prev[2] + cur[2]);
                sum[1] += (prev[2] - cur[2]) * (prev[0] + cur[0]);
                sum[2] += (prev[0] - cur[0]) * (prev[1] + cur[1]);
                prev = cur;
            }
            sum
        }
    };
    let n = normalize(n);
    if n == [0.0; 3] { [0.0, 0.0, 1.0] } else { n }
}

/// Find `other` in the vertex's local edge list, adding it if new
/// (`index_of_or_add`).
fn local_edge(local_edges: &mut Vec<u32>, other: u32) -> usize {
    match local_edges.iter().position(|&e| e == other) {
        Some(index) => index,
        None => {
            local_edges.push(other);
            local_edges.len() - 1
        }
    }
}

/// The [`face_normal`] of every face.
fn face_normals(positions: &[V3], indices: &[u32], offsets: &[i32]) -> Vec<V3> {
    offsets.windows(2).map(|w| face_normal(positions, &indices[w[0] as usize..w[1] as usize])).collect()
}

/// Walk every fan of a polygon mesh (`corner_verts`, face `offsets`; as
/// `normals_calc_corners`), calling `visit(fan_corners, space)` with global
/// corner indices. Without `sharp` all edges and faces are smooth.
fn for_each_fan(
    positions: &[V3],
    indices: &[u32],
    offsets: &[i32],
    face_normals: &[V3],
    sharp: Option<&SharpTags>,
    half_pi: f32,
    mut visit: impl FnMut(&[usize], &Space),
) {
    let face_range = |face: usize| offsets[face] as usize..offsets[face + 1] as usize;
    let faces = offsets.len() - 1;
    let mut face_of_corner = vec![0usize; indices.len()];
    for face in 0..faces {
        face_of_corner[face_range(face)].fill(face);
    }
    // vert -> faces in ascending order (Blender's `vert_to_face_map`; a face
    // using a vertex twice is listed twice).
    let mut offsets = vec![0usize; positions.len() + 1];
    for &v in indices {
        offsets[v as usize + 1] += 1;
    }
    for i in 0..positions.len() {
        offsets[i + 1] += offsets[i];
    }
    let mut fill = offsets.clone();
    let mut vert_faces = vec![0usize; indices.len()];
    for (corner, &v) in indices.iter().enumerate() {
        vert_faces[fill[v as usize]] = face_of_corner[corner];
        fill[v as usize] += 1;
    }

    let (mut corners, mut local_edges, mut edges, mut edge_dirs) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let (mut visited, mut fan, mut fan_corners, mut fan_edge_dirs) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for vert in 0..positions.len() {
        let faces = &vert_faces[offsets[vert]..offsets[vert + 1]];
        if faces.is_empty() {
            continue;
        }
        corners.clear();
        local_edges.clear();
        for &face in faces {
            let range = face_range(face);
            let (start, len) = (range.start, range.len());
            let k = (0..len).find(|&k| indices[start + k] as usize == vert).unwrap_or(0);
            let (prev, next) = (start + (k + len - 1) % len, start + (k + 1) % len);
            let edge_prev = local_edge(&mut local_edges, indices[prev]);
            let edge_next = local_edge(&mut local_edges, indices[next]);
            corners.push(CornerInfo { face, corner: start + k, corner_prev: prev, edge_prev, edge_next });
        }
        edges.clear();
        edges.resize(local_edges.len(), EdgeInfo::Uninitialized);
        for (local, info) in corners.iter().enumerate() {
            if let Some(tags) = sharp {
                // `Sharp` is final, so the corners added below cannot undo it.
                if tags.is_sharp(info.face, info.corner_prev) {
                    edges[info.edge_prev] = EdgeInfo::Sharp;
                }
                if tags.is_sharp(info.face, info.corner) {
                    edges[info.edge_next] = EdgeInfo::Sharp;
                }
            }
            // The "previous" edge winds towards the vertex, the "next" one away.
            add_corner_to_edge(&mut edges[info.edge_prev], local, true);
            add_corner_to_edge(&mut edges[info.edge_next], local, false);
        }
        let origin = positions[vert];
        edge_dirs.clear();
        edge_dirs.extend(local_edges.iter().map(|&other| normalize(sub(positions[other as usize], origin))));

        visited.clear();
        visited.resize(corners.len(), false);
        let mut visited_count = 0;
        let mut start = 0;
        loop {
            traverse_fan(&corners, &edges, start, &mut fan);
            let fan_normal = if fan.len() == 1 {
                face_normals[corners[fan[0]].face]
            } else {
                let mut sum = [0.0f32; 3];
                for &local in &fan {
                    let info = corners[local];
                    let factor = safe_acos_approx(dot(edge_dirs[info.edge_prev], edge_dirs[info.edge_next]), half_pi);
                    sum = add(sum, scale(face_normals[info.face], factor));
                }
                normalize(sum)
            };
            let edge_first = corners[fan[0]].edge_next;
            let edge_last = corners[fan[fan.len() - 1]].edge_prev;
            fan_edge_dirs.clear();
            if fan.len() > 1 {
                fan_edge_dirs.extend(fan.iter().map(|&local| edge_dirs[corners[local].edge_next]));
                if edge_last != edge_first {
                    fan_edge_dirs.push(edge_dirs[edge_last]);
                }
            }
            let space = define_space(fan_normal, edge_dirs[edge_first], edge_dirs[edge_last], &fan_edge_dirs, half_pi);
            fan_corners.clear();
            fan_corners.extend(fan.iter().map(|&local| corners[local].corner));
            visit(&fan_corners, &space);

            for &local in &fan {
                if !visited[local] {
                    visited[local] = true;
                    visited_count += 1;
                }
            }
            if visited_count >= corners.len() {
                break;
            }
            while visited[start] {
                start += 1;
            }
        }
    }
}

/// Encode unit per-vertex normals of a smooth polygon mesh (`corner_verts`,
/// face `offsets` with a final entry, as Blender's `face_offset_indices`) as
/// `custom_normal` corner data. Each fan encodes the average of its corners'
/// normals, as Blender does; normals are normalized first (a zero normal keeps
/// Blender's default). Errors on offsets that do not cover the corners in
/// faces of three or more, an out-of-range index, or a normal count that is
/// not one per vertex.
pub fn encode_polygon_normals(
    positions: &[[f32; 3]],
    corner_verts: &[u32],
    offsets: &[i32],
    vertex_normals: &[[f32; 3]],
) -> Result<Vec<[i16; 2]>, String> {
    if vertex_normals.len() != positions.len() {
        return Err(format!(
            "custom normals: {} normals for {} vertices",
            vertex_normals.len(),
            positions.len()
        ));
    }
    validate(positions, corner_verts, offsets, corner_verts.len())?;
    let normals: Vec<V3> = vertex_normals.iter().map(|&n| normalize(n)).collect();
    let mut out = vec![[0i16; 2]; corner_verts.len()];
    let face_normals = face_normals(positions, corner_verts, offsets);
    for_each_fan(positions, corner_verts, offsets, &face_normals, None, VERTEX_ENCODER_HALF_PI, |fan, space| {
        let custom = if fan.len() < 2 {
            normals[corner_verts[fan[0]] as usize]
        } else {
            let sum = fan.iter().fold([0.0f32; 3], |acc, &c| add(acc, normals[corner_verts[c] as usize]));
            scale(sum, 1.0 / fan.len() as f32)
        };
        let data = normal_to_data(space, custom, VERTEX_ENCODER_HALF_PI);
        for &corner in fan {
            out[corner] = data;
        }
    });
    Ok(out)
}

/// Decode `custom_normal` corner data to the corner normals Blender 5.1
/// computes for a smooth polygon mesh (each fan decodes the average of its
/// corners' data). Errors like [`encode_polygon_normals`].
pub fn decode_polygon_normals(
    positions: &[[f32; 3]],
    corner_verts: &[u32],
    offsets: &[i32],
    custom: &[[i16; 2]],
) -> Result<Vec<[f32; 3]>, String> {
    validate(positions, corner_verts, offsets, custom.len())?;
    let mut out = vec![[0.0f32; 3]; corner_verts.len()];
    let face_normals = face_normals(positions, corner_verts, offsets);
    for_each_fan(positions, corner_verts, offsets, &face_normals, None, VERTEX_ENCODER_HALF_PI, |fan, space| {
        // int2 average with C++ integer division (truncation towards zero).
        let n = fan.len() as i32;
        let sum = fan
            .iter()
            .fold([0i32; 2], |acc, &c| [acc[0] + custom[c][0] as i32, acc[1] + custom[c][1] as i32]);
        let normal = data_to_normal(space, [(sum[0] / n) as i16, (sum[1] / n) as i16]);
        for &corner in fan {
            out[corner] = normal;
        }
    });
    Ok(out)
}

/// [`encode_polygon_normals`] for a triangle list (`indices`, three per face).
pub fn encode_vertex_normals(
    positions: &[[f32; 3]],
    indices: &[u32],
    vertex_normals: &[[f32; 3]],
) -> Result<Vec<[i16; 2]>, String> {
    encode_polygon_normals(positions, indices, &triangle_offsets(indices)?, vertex_normals)
}

/// [`decode_polygon_normals`] for a triangle list (`indices`, three per face).
pub fn decode_corner_normals(
    positions: &[[f32; 3]],
    indices: &[u32],
    custom: &[[i16; 2]],
) -> Result<Vec<[f32; 3]>, String> {
    decode_polygon_normals(positions, indices, &triangle_offsets(indices)?, custom)
}

/// Raw little-endian bytes of `short2` corner data (the attribute array's payload).
pub fn short2_data(values: &[[i16; 2]]) -> Vec<u8> {
    values.iter().flat_map(|v| v.iter().flat_map(|s| s.to_le_bytes())).collect()
}

#[cfg(test)]
mod tests;
