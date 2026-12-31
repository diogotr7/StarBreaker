//! Tests of the mesh steps (`mesh_steps`): the step maths, the claim that
//! any pair of steps gives the game's `CalcUV2Context` frame, the gate on
//! the submaterial's flags, and the six attributes in a written `.blend`.

use starbreaker_nodes::{UV_DENSITY_ATTRIBUTE, UNPACKED_COLOR_ALPHA_ATTRIBUTE, UNPACKED_COLOR_ATTRIBUTE};

use super::mesh_steps::{
    has_attributes, has_mesh_steps, needed_attributes, reads_mesh_steps, reads_uv_metric, vertex_steps, vertex_uv_density, vertex_uv_metric,
    MESH_STEP_ATTRIBUTES, UV_METRIC_ATTRIBUTE,
};
use super::*;
use crate::types::{Mesh, SubMesh};

const FLAGS: &str = "%PARALLAX_OCCLUSION_MAPPING%MACRO_HEIGHT_MAP%USE_UV2_FOR_MACRO_MAPS";

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn comb(a: [f32; 3], x: f32, b: [f32; 3], y: f32) -> [f32; 3] {
    [a[0] * x + b[0] * y, a[1] * x + b[1] * y, a[2] * x + b[2] * y]
}

/// A tilted triangle whose two UV sets are affine in the position (so each
/// gradient is exact at each vertex), with the normal of its plane.
fn tilted_triangle(submeshes: Vec<SubMesh>) -> Mesh {
    let positions = vec![[0.0, 0.0, 0.0], [2.0, 0.0, 1.0], [0.5, 1.5, -0.25]];
    let uv = |p: &[f32; 3]| [0.3 * p[0] - 0.7 * p[1] + 0.2 * p[2] + 0.1, 0.9 * p[0] + 0.4 * p[1] - 0.5 * p[2]];
    let uv2 = |p: &[f32; 3]| [-1.5 * p[0] + 0.25 * p[1] + 2.0 * p[2], 0.6 * p[0] + 1.75 * p[1] + 0.1 * p[2] - 0.3];
    let n = cross([2.0, 0.0, 1.0], [0.5, 1.5, -0.25]);
    let len = dot(n, n).sqrt();
    let n = [n[0] / len, n[1] / len, n[2] / len];
    Mesh {
        uvs: Some(positions.iter().map(uv).collect()),
        secondary_uvs: Some(positions.iter().map(uv2).collect()),
        normals: Some(vec![n; 3]),
        positions,
        indices: vec![0, 1, 2],
        tangents: None,
        colors: None,
        submeshes,
        model_min: [0.0; 3],
        model_max: [2.0, 1.5, 1.0],
        scaling_min: [0.0; 3],
        scaling_max: [2.0, 1.5, 1.0],
        skin: None,
        morph_targets: Vec::new(),
    }
}

/// The outputs of the game's `CalcUV2Context` that `ApplyPOM_MacroUV2` uses,
/// from two steps `a`, `b` and the change of each UV set along them: the
/// two frame rows, and the ratios `tan1Length * invTan2Length` and
/// `bitan1Length * invBitan2Length` (the UV1 offset is these times dots
/// with the rows).
fn game_frame(n: [f32; 3], a: [f32; 3], b: [f32; 3], uv_a: [f32; 2], uv_b: [f32; 2], uv2_a: [f32; 2], uv2_b: [f32; 2]) -> Vec<f32> {
    let (px, py) = (cross(a, n), cross(n, b));
    let t2 = comb(py, uv2_a[0], px, uv2_b[0]);
    let b2 = comb(py, uv2_a[1], px, uv2_b[1]);
    let t1 = comb(py, uv_a[0], px, uv_b[0]);
    let b1 = comb(py, uv_a[1], px, uv_b[1]);
    let (it2, ib2) = (1.0 / dot(t2, t2).sqrt(), 1.0 / dot(b2, b2).sqrt());
    let (l1, lb1) = (dot(t1, t1).sqrt(), dot(b1, b1).sqrt());
    vec![t2[0] * it2, t2[1] * it2, t2[2] * it2, b2[0] * ib2, b2[1] * ib2, b2[2] * ib2, l1 * it2, lb1 * ib2]
}

#[test]
fn the_steps_are_a_unit_pair_on_the_plane_with_the_exact_uv_changes() {
    let mesh = tilted_triangle(Vec::new());
    let steps = vertex_steps(&mesh).unwrap();
    let n = mesh.normals.as_ref().unwrap()[0];
    let (uv1, uv2) = (mesh.uvs.as_ref().unwrap(), mesh.secondary_uvs.as_ref().unwrap());
    // UV changes along an edge: the gradient dotted with the edge.
    let edge = [mesh.positions[1][0], mesh.positions[1][1], mesh.positions[1][2]];
    for v in 0..3 {
        let (a, b) = (steps[0][v], steps[1][v]);
        assert!((dot(a, a) - 1.0).abs() < 1e-5 && dot(a, n).abs() < 1e-5, "{a:?}");
        assert!((dot(n, cross(a, b)) + 1.0).abs() < 1e-5, "handedness");
        // The edge in the (a, b) basis: the UV change along it from the steps.
        let (x, y) = (dot(edge, a), dot(edge, b));
        for (k, (set, (sa, sb))) in [(uv1, (2, 3)), (uv2, (4, 5))].into_iter().enumerate() {
            for c in 0..2 {
                let from_steps = x * steps[sa][v][c] + y * steps[sb][v][c];
                let exact = set[1][c] - set[0][c];
                assert!((from_steps - exact).abs() < 1e-4, "set {k} component {c}: {from_steps} vs {exact}");
            }
            assert_eq!(steps[sa][v][2], 0.0);
        }
    }
}

/// The claim the design rests on (docs/retirement/hardsurface-uv2-frame.md):
/// the exported pair gives the same frame as a real screen pair (any two
/// steps with `N . (ddx P x ddy P) < 0`), of other lengths and angle.
#[test]
fn the_exported_steps_give_the_frame_of_any_screen_pair_of_the_same_handedness() {
    let mesh = tilted_triangle(Vec::new());
    let steps = vertex_steps(&mesh).unwrap();
    let n = mesh.normals.as_ref().unwrap()[0];
    let ours = game_frame(
        n, steps[0][0], steps[1][0],
        [steps[2][0][0], steps[2][0][1]], [steps[3][0][0], steps[3][0][1]],
        [steps[4][0][0], steps[4][0][1]], [steps[5][0][0], steps[5][0][1]],
    );
    // A skewed, scaled screen pair with the same handedness: UV changes from
    // the affine UV of the triangle.
    let (a0, b0) = (steps[0][0], steps[1][0]);
    let sx = comb(a0, 0.003, b0, 0.001);
    let sy = comb(a0, -0.0005, b0, 0.002);
    assert!(dot(n, cross(sx, sy)) < 0.0);
    let along = |s: [f32; 3], set: usize| {
        let (x, y) = (dot(s, a0), dot(s, b0));
        [x * steps[set][0][0] + y * steps[set + 1][0][0], x * steps[set][0][1] + y * steps[set + 1][0][1]]
    };
    let screen = game_frame(n, sx, sy, along(sx, 2), along(sy, 2), along(sx, 4), along(sy, 4));
    for (o, s) in ours.iter().zip(&screen) {
        assert!((o - s).abs() < 1e-3, "{ours:?} vs {screen:?}");
    }
    // The other handedness flips the frame rows: the material does that.
    let flipped = game_frame(n, sy, sx, along(sy, 2), along(sx, 2), along(sy, 4), along(sx, 4));
    assert!((flipped[0] + ours[0]).abs() < 1e-3);
}

fn materials(shader: &str, flags: &str) -> Option<crate::mtl::MtlFile> {
    let xml = format!(r#"<Material Name="m" Shader="{shader}" StringGenMask="{flags}"/>"#);
    Some(crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).unwrap())
}

fn submesh() -> SubMesh {
    SubMesh { zone: None,
        material_name: None,
        material_id: 0,
        source_material_id: None,
        first_index: 0,
        num_indices: 3,
        first_vertex: 0,
        num_vertices: 3,
        node_parent_index: 0,
    }
}

#[test]
fn only_a_mesh_with_both_uv_sets_and_a_named_submaterial_reads_the_steps() {
    let mesh = tilted_triangle(vec![submesh()]);
    assert!(reads_mesh_steps(&mesh, &materials("HardSurface", FLAGS)));
    assert!(!reads_mesh_steps(&mesh, &materials("HardSurface", "%PARALLAX_OCCLUSION_MAPPING%USE_UV2_FOR_MACRO_MAPS")));
    assert!(!reads_mesh_steps(&mesh, &materials("Illum", FLAGS)));
    assert!(!reads_mesh_steps(&mesh, &None));
    let mut no_uv2 = mesh.clone();
    no_uv2.secondary_uvs = None;
    assert!(!reads_mesh_steps(&no_uv2, &materials("HardSurface", FLAGS)));
}

#[test]
fn the_written_blend_has_the_six_step_attributes_only_when_read() {
    let has = |bytes: &[u8], name: &str| {
        let needle = format!("{name}\0");
        bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
    };
    let mesh = tilted_triangle(vec![submesh()]);
    let with = mesh_to_blend("steps", &mesh, &materials("HardSurface", FLAGS), None, None, &[], &[]).unwrap();
    for name in MESH_STEP_ATTRIBUTES {
        assert!(has(&with, name), "{name}");
    }
    let without = mesh_to_blend("steps", &mesh, &materials("HardSurface", ""), None, None, &[], &[]).unwrap();
    assert!(MESH_STEP_ATTRIBUTES.iter().all(|name| !has(&without, name)));
    // A reused asset is checked the same way.
    assert!(has_mesh_steps(&with) && !has_mesh_steps(&without));
}

/// The UV metric (WOR-2102): `Pu`, `Pv` from the metric give back the
/// position change of any UV change on the triangle, as lengths and angle.
#[test]
fn the_uv_metric_is_the_exact_metric_of_the_uv_set() {
    let mesh = tilted_triangle(Vec::new());
    let metric = vertex_uv_metric(&mesh).unwrap();
    let uv = mesh.uvs.as_ref().unwrap();
    // Each edge: |e|^2 = du^2 G11 + 2 du dv G12 + dv^2 G22.
    for (i, j) in [(0, 1), (1, 2), (0, 2)] {
        let e = [0, 1, 2].map(|c| mesh.positions[j][c] - mesh.positions[i][c]);
        let (du, dv) = (uv[j][0] - uv[i][0], uv[j][1] - uv[i][1]);
        for g in &metric {
            let from_metric = du * du * g[0] + 2.0 * du * dv * g[1] + dv * dv * g[2];
            assert!((from_metric - dot(e, e)).abs() < 1e-3, "edge {i}-{j}: {from_metric} vs {}", dot(e, e));
        }
    }
}

#[test]
fn a_hair_mesh_gets_the_uv_metric_and_no_steps() {
    let mut mesh = tilted_triangle(vec![submesh()]);
    mesh.secondary_uvs = None;
    let hair = materials("HairPBR", "%HAIR_CARDS");
    assert!(reads_uv_metric(&mesh, &hair));
    assert!(!reads_uv_metric(&mesh, &materials("Illum", "")));
    assert_eq!(needed_attributes(&mesh, &hair), [UV_METRIC_ATTRIBUTE]);
    let with = mesh_to_blend("hair", &mesh, &hair, None, None, &[], &[]).unwrap();
    assert!(has_attributes(&with, &[UV_METRIC_ATTRIBUTE]) && !has_mesh_steps(&with));
    let without = mesh_to_blend("hair", &mesh, &materials("Illum", ""), None, None, &[], &[]).unwrap();
    assert!(!has_attributes(&without, &[UV_METRIC_ATTRIBUTE]));
}

/// The snow on a rock lies by the slope of the bumps in its textures, so far away its textures get smaller (WOR-4925).
#[test]
fn a_mesh_that_takes_a_cover_gets_the_uv_density() {
    let mesh = tilted_triangle(vec![submesh()]);
    let rock = materials("Organic", "%PLANET_DRIVEN_SHADING");
    assert_eq!(needed_attributes(&mesh, &rock), [UV_DENSITY_ATTRIBUTE]);
    let has = |materials: &Option<crate::mtl::MtlFile>| has_attributes(&mesh_to_blend("rock", &mesh, materials, None, None, &[], &[]).unwrap(), &[UV_DENSITY_ATTRIBUTE]);
    assert!(has(&rock) && !has(&materials("Organic", "")) && !has(&None));

    // One metric on the whole triangle: 1 / its determinant is the square of the density.
    let [uu, uv, vv] = vertex_uv_metric(&mesh).unwrap()[0];
    let wanted = (uu * vv - uv * uv).sqrt().recip();
    let densities = vertex_uv_density(&mesh).unwrap();
    assert!(densities.len() == 3 && densities.iter().all(|density| (density / wanted - 1.0).abs() < 1e-4), "{densities:?}, not {wanted}");
    // Each submesh has its own. One with no area has none.
    let mut two = mesh.clone();
    two.positions.extend(mesh.positions.iter().map(|place| place.map(|part| 2.0 * part)));
    two.uvs.as_mut().unwrap().extend(mesh.uvs.clone().unwrap());
    two.positions.extend([[1.0; 3]; 3]);
    two.uvs.as_mut().unwrap().extend([[0.0; 2]; 3]);
    two.indices.extend(3..9);
    two.submeshes = [0, 3, 6].map(|first_index| SubMesh { first_index, ..submesh() }).into();
    let densities = vertex_uv_density(&two).unwrap();
    assert!((densities[3] / wanted - 0.25).abs() < 1e-4 && densities[6..] == [0.0; 3], "{densities:?}");
}

/// The texture streamer of the game reads the number from the record of the submesh. The exporter works it out from the mesh, which can have
/// other submeshes than the file. Of the rocks of the planets 96 % are the same within 2 %, and no other one is far enough off to move the
/// size of a texture by a quarter of a level.
#[test]
#[ignore = "requires Data.p4k; set STARBREAKER_TEST_P4K"]
fn the_uv_density_is_the_one_of_the_file() {
    let path = std::env::var("STARBREAKER_TEST_P4K").expect("set STARBREAKER_TEST_P4K");
    let p4k = starbreaker_p4k::MappedP4k::open(std::path::Path::new(&path)).expect("open Data.p4k");
    let (mut near, mut far, mut most) = (0, Vec::new(), 0.0f32);
    let is_model = |name: &str| name.starts_with("data\\objects\\planets\\geology\\") && name.ends_with(".cgfm");
    for entry in p4k.entries().iter().filter(|entry| is_model(&entry.name.to_lowercase())).step_by(5) {
        let bytes = p4k.read(entry).unwrap();
        let Ok(starbreaker_chunks::ChunkFile::Ivo(ivo)) = starbreaker_chunks::ChunkFile::from_bytes(&bytes) else { continue };
        let Some(chunk) = ivo.chunks().iter().find(|chunk| chunk.chunk_type == starbreaker_chunks::known_types::ivo::IVO_SKIN2) else { continue };
        let (Ok(file), Ok(mesh)) = (crate::ivo::skin::SkinMesh::read(ivo.chunk_data(chunk)), crate::parse_skin(&bytes)) else { continue };
        let Some(densities) = vertex_uv_density(&mesh) else { continue };
        for submesh in &file.submeshes {
            let first = mesh.indices[submesh.first_index as usize] as usize;
            let ratio = densities[first] / submesh.uv_density;
            most = most.max((0.5 * ratio.log2()).abs());
            if (ratio - 1.0).abs() < 0.02 { near += 1 } else { far.push(format!("{} {ratio} of {}", entry.name, submesh.uv_density)) }
        }
    }
    println!("{near} submeshes within 2 %, {} not, at most {most} levels off: {far:#?}", far.len());
    assert!(near > 1000 && far.len() * 20 < near && most < 0.25);
}

/// A plant with packed values in the bits of its vertex colour (WOR-4759).
#[test]
fn a_plant_with_a_packed_vertex_colour_gets_the_unpacked_values() {
    let mut mesh = tilted_triangle(vec![submesh()]);
    let names = [UNPACKED_COLOR_ATTRIBUTE, UNPACKED_COLOR_ALPHA_ATTRIBUTE];
    let plant = materials("Organic", "%ORGANIC_WIND_BENDING");
    assert!(needed_attributes(&mesh, &plant).is_empty(), "the mesh has no colour");
    mesh.colors = Some(vec![[255, 0b1100_1101, 0b1110_1010, 0b1011_0011]; 3]);
    assert_eq!(needed_attributes(&mesh, &plant), names);
    assert!(needed_attributes(&mesh, &materials("Organic", "")).is_empty());
    let with = mesh_to_blend("plant", &mesh, &plant, None, None, &[], &[]).unwrap();
    assert!(has_attributes(&with, &names));
    // The values of the three vertices, one after the other.
    let vector: Vec<u8> = [10.0f32 / 15.0, 6.0 / 15.0, 5.0 / 7.0].iter().flat_map(|v| v.to_le_bytes()).collect();
    let mask: Vec<u8> = 1.0f32.to_le_bytes().to_vec();
    for values in [vector.repeat(3), mask.repeat(3)] {
        assert!(with.windows(values.len()).any(|w| w == values));
    }
    let without = mesh_to_blend("plant", &mesh, &materials("Organic", ""), None, None, &[], &[]).unwrap();
    assert!(!has_attributes(&without, &names[..1]));
}
