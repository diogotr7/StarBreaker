//! Tests of the LOD1 texture coordinates for broken LOD0 decals: the rule on
//! small meshes, and the live game files it was made from.

use starbreaker_p4k::MappedP4k;

use super::*;
use crate::types::SubMesh;

const PAINT: u32 = 0;
const DECAL: u32 = 1;
/// Quads along x in each part: 3 x 3 metres of decal in 18 triangles.
const CELLS: u32 = 3;

fn materials() -> MtlFile {
    let xml = r#"<Material><SubMaterials>
        <Material Name="paint" Shader="HardSurface" StringGenMask=""/>
        <Material Name="decal" Shader="MeshDecal" StringGenMask=""/>
    </SubMaterials></Material>"#;
    crate::mtl::parse_mtl(&crate::test_xml::encode(xml)).unwrap()
}

/// A square grid of quads per material, each with its own texture density and
/// offset. The decal lies 1 cm over the paint.
fn mesh(paint: f32, decal: f32, decal_offset: f32) -> Mesh {
    let mut mesh = Mesh::empty();
    let (mut uvs, mut tangents) = (Vec::new(), Vec::new());
    for (slot, density, offset) in [(PAINT, paint, 0.0), (DECAL, decal, decal_offset)] {
        let first = mesh.positions.len() as u32;
        let first_index = mesh.indices.len() as u32;
        for y in 0..=CELLS {
            for x in 0..=CELLS {
                mesh.positions.push([x as f32, y as f32, slot as f32 * 0.01]);
                uvs.push([offset + x as f32 * density, offset + y as f32 * density]);
                tangents.push([1.0, 0.0, 0.0, 1.0]);
            }
        }
        for y in 0..CELLS {
            for x in 0..CELLS {
                let a = first + y * (CELLS + 1) + x;
                let c = a + CELLS + 1;
                mesh.indices.extend([a, a + 1, c, a + 1, c + 1, c]);
            }
        }
        mesh.submeshes.push(SubMesh {
            material_name: None,
            material_id: slot,
            source_material_id: Some(slot),
            first_index,
            num_indices: mesh.indices.len() as u32 - first_index,
            first_vertex: first,
            num_vertices: (CELLS + 1) * (CELLS + 1),
            node_parent_index: 0,
            zone: None,
        });
    }
    (mesh.uvs, mesh.tangents) = (Some(uvs), Some(tangents));
    mesh
}

fn broken() -> Mesh {
    mesh(0.1, 0.1, 0.0)
}

fn good() -> Mesh {
    mesh(0.5, 1.0, 7.0)
}

/// Position and coordinates of each corner the submesh draws.
fn drawn(mesh: &Mesh, submesh: usize) -> Vec<([f32; 3], [f32; 2])> {
    let (sub, uvs) = (&mesh.submeshes[submesh], mesh.uvs.as_ref().unwrap());
    mesh.indices[sub.first_index as usize..(sub.first_index + sub.num_indices) as usize]
        .iter()
        .map(|&v| (mesh.positions[v as usize], uvs[v as usize]))
        .collect()
}

/// The rule leaves `lod0` as it is when LOD1 is `lod1`.
fn assert_unchanged(lod0: Mesh, lod1: Option<Mesh>, why: &str) {
    let mut mesh = lod0.clone();
    assert!(take_lod1_decal_uvs(&mut mesh, Some(&materials()), || lod1).is_empty(), "{why}");
    assert_eq!((mesh.indices, mesh.uvs, mesh.positions), (lod0.indices, lod0.uvs, lod0.positions), "{why}");
}

#[test]
fn a_broken_decal_takes_the_coordinates_of_lod1() {
    let (before, mut mesh, mut lod1) = (broken(), broken(), good());
    lod1.tangents = Some(vec![[0.0, 1.0, 0.0, -1.0]; lod1.positions.len()]);
    assert_eq!(take_lod1_decal_uvs(&mut mesh, Some(&materials()), || Some(lod1)), [(0, DECAL)]);
    assert_eq!(drawn(&mesh, 0), drawn(&before, 0), "the paint stays");
    for ((position, uv), (old_position, _)) in drawn(&mesh, 1).into_iter().zip(drawn(&before, 1)) {
        assert_eq!(position, old_position, "the shape stays");
        assert!((uv[0] - 7.0 - position[0]).abs() < 1e-5 && (uv[1] - 7.0 - position[1]).abs() < 1e-5, "{position:?} {uv:?}");
    }
    assert_eq!(mesh.positions.len(), before.positions.len(), "no vertex is copied without a texture seam");
    let decal_vertex = mesh.submeshes[1].first_vertex as usize;
    assert_eq!(mesh.tangents.as_ref().unwrap()[decal_vertex], [0.0, 1.0, 0.0, -1.0], "tangents follow");
    assert_eq!(mesh.tangents.as_ref().unwrap()[0], [1.0, 0.0, 0.0, 1.0]);
}

#[test]
fn a_seam_in_lod1_splits_the_decal_vertices_on_it() {
    // Every LOD1 quad has its own place in the texture.
    let (mut mesh, mut lod1) = (broken(), good());
    let (positions, uvs) = (lod1.positions.clone(), lod1.uvs.clone().unwrap());
    let first = lod1.submeshes[1].first_index as usize;
    for slot in first..lod1.indices.len() {
        let old = lod1.indices[slot] as usize;
        lod1.indices[slot] = lod1.positions.len() as u32;
        lod1.positions.push(positions[old]);
        lod1.tangents.as_mut().unwrap().push([1.0, 0.0, 0.0, 1.0]);
        let quad = ((slot - first) / 6) as f32;
        lod1.uvs.as_mut().unwrap().push([uvs[old][0] + quad * 10.0, uvs[old][1]]);
    }
    assert_eq!(take_lod1_decal_uvs(&mut mesh, Some(&materials()), || Some(lod1)), [(0, DECAL)]);
    for (corner, (position, uv)) in drawn(&mesh, 1).into_iter().enumerate() {
        let want = 7.0 + position[0] + (corner / 6) as f32 * 10.0;
        assert!((uv[0] - want).abs() < 1e-4, "corner {corner}: {uv:?}, want {want}");
    }
    let count = mesh.positions.len();
    assert!(count > broken().positions.len());
    assert_eq!((mesh.uvs.unwrap().len(), mesh.tangents.unwrap().len()), (count, count));
}

#[test]
fn a_mesh_without_the_fault_stays() {
    assert_unchanged(broken(), None, "no LOD1");
    assert_unchanged(mesh(0.5, 0.1, 0.0), Some(good()), "the materials have their own densities: LOD0 is authored");
    assert_unchanged(broken(), Some(mesh(0.5, 0.25, 7.0)), "the decal has more than a third of the LOD1 density");
    assert_unchanged(broken(), Some(mesh(0.5, 1.0, 0.0)), "a sixteenth of the shared corners keeps its coordinates");
    let mut moved = good();
    for position in &mut moved.positions {
        position[0] += 0.5;
    }
    assert_unchanged(broken(), Some(moved), "LOD1 has another shape");
    let mut one_material = broken();
    one_material.submeshes.remove(0);
    assert_unchanged(one_material, Some(good()), "one material shows no common density");
}

#[test]
fn a_few_slivers_with_their_own_density_do_not_hide_the_fault() {
    let mut lod0 = broken();
    let first = lod0.positions.len() as u32;
    let mut sliver = lod0.submeshes[PAINT as usize].clone();
    (sliver.material_id, sliver.first_index, sliver.num_indices) = (2, lod0.indices.len() as u32, 3);
    lod0.submeshes.push(sliver);
    lod0.indices.extend([first, first + 1, first + 2]);
    // 0.5 cm2, at five times the density of the rest.
    lod0.positions.extend([[0.0, 0.0, 1.0], [0.01, 0.0, 1.0], [0.0, 0.01, 1.0]]);
    lod0.uvs.as_mut().unwrap().extend([[0.0, 0.0], [0.005, 0.0], [0.0, 0.005]]);
    lod0.tangents.as_mut().unwrap().extend([[1.0, 0.0, 0.0, 1.0]; 3]);
    assert_eq!(take_lod1_decal_uvs(&mut lod0, Some(&materials()), || Some(good())), [(0, DECAL)]);
}

/// The files the rule was made from, through the loader of the exporter.
#[test]
#[ignore = "requires Data.p4k; set STARBREAKER_TEST_P4K"]
fn the_loader_repairs_the_live_files_and_leaves_the_mk5_gear() {
    const ROOT: &str = "Data/Objects/Spaceships";
    let path = std::env::var("STARBREAKER_TEST_P4K").expect("set STARBREAKER_TEST_P4K");
    let p4k = MappedP4k::open(std::path::Path::new(&path)).expect("open Data.p4k");
    let opts = crate::ExportOptions { material_mode: crate::MaterialMode::Colors, lod_level: 0, ..Default::default() };
    // The decal nodes whose drawn coordinates differ from the file's.
    let changed = |file: &str| {
        let geometry = format!("{ROOT}/{file}");
        let (mesh, _, _, nodes) = super::super::entity_export::load_single_mesh(
            &p4k, &geometry, "", &opts, &mut super::super::PngCache::new(), false,
        )
        .expect("load the mesh");
        let bytes = p4k.read(p4k.entry_case_insensitive(&format!("{}m", geometry.replace('/', "\\"))).unwrap()).unwrap();
        let file = crate::parse_skin(&bytes).unwrap();
        let nodes = nodes.unwrap().nodes;
        let mut names = (0..mesh.submeshes.len())
            .filter(|&i| mesh.submeshes[i].num_indices == file.submeshes[i].num_indices && drawn(&mesh, i) != drawn(&file, i))
            .map(|i| nodes[mesh.submeshes[i].node_parent_index as usize].name.clone())
            .collect::<Vec<_>>();
        names.sort();
        names.dedup();
        names
    };
    assert_eq!(
        changed("Ships/DRAK/Corsair/exterior/DRAK_Corsair.cga"),
        ["front_rail_door_mesh", "landing_gear_door_left_slider_mesh", "landing_gear_door_right_slider_mesh", "rear_rail_door_mesh"],
    );
    assert_eq!(changed("Weapons/KLWE/KLWE_Merged_Weapons/KLWE_Las_Rep_S3/KLWE_Las_Rep_S3_L1.cga").len(), 1);
    for door in ["left_inner", "right_inner"] {
        assert_eq!(changed(&format!("Ships/AEGS/Sabre/Firebird/AEGS_Sabre_Firebird_bombay_door_{door}.cga")).len(), 1, "{door}");
    }
    // LOD1 has no plate on this door.
    assert!(changed("Ships/AEGS/Sabre/Firebird/AEGS_Sabre_Firebird_bombay_door_left_outer.cga").is_empty());
    assert!(changed("Ships/RSI/LandingGear/constellation_mk5/rsi_constellation_mk5_landing_gear_front_left.cga").is_empty());
}
