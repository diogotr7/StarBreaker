//! A mesh whose submeshes are all left out (NoDraw, or a decal with no texture)
//! is not written: glTF wants at least one primitive in each mesh, and
//! importers refuse the file otherwise (WOR-4693).

use super::glb_builder::GlbBuilder;
use super::tests_rig::{export_with, nmc_node, quad_mesh, submesh};
use crate::mtl::MtlFile;
use crate::nmc::NodeMeshCombo;
use crate::pipeline::{InteriorCgfEntry, InteriorContainerData, LoadedInteriors, MaterialMode};
use crate::types::{InteriorPlacement, Mesh};

/// Slot 0 draws, slot 1 is NoDraw, slot 2 is a decal (no texture is loaded here).
fn materials() -> MtlFile {
    let xml = r#"<Material><SubMaterials>
        <Material Name="paint" Shader="Illum"><Textures/></Material>
        <Material Name="proxy" Shader="NoDraw"><Textures/></Material>
        <Material Name="sticker" Shader="MeshDecal"><Textures/></Material>
    </SubMaterials></Material>"#;
    crate::mtl::parse_mtl(&crate::test_xml::encode(xml)).unwrap()
}

/// Two triangles on NMC nodes 0 and 1, with these material slots.
fn mesh(slots: [u32; 2]) -> Mesh {
    let mut mesh = quad_mesh();
    mesh.submeshes = vec![submesh(0, 0), submesh(3, 1)];
    for (sub, slot) in mesh.submeshes.iter_mut().zip(slots) {
        sub.material_id = slot;
    }
    mesh
}

/// Name of each node and whether it has a mesh; every written mesh has a primitive.
/// The last node is the axis change that `write_glb` puts above the scene.
fn nodes(glb: &[u8]) -> Vec<(String, bool)> {
    let (doc, _, _) = gltf::import_slice(glb).expect("glb");
    assert!(doc.meshes().all(|mesh| mesh.primitives().len() > 0), "a mesh has no primitives");
    doc.nodes().map(|node| (node.name().unwrap_or_default().into(), node.mesh().is_some())).collect()
}

#[test]
fn an_nmc_node_with_nothing_to_draw_has_no_mesh() {
    for hidden in [1, 2] {
        let nmc = NodeMeshCombo {
            nodes: vec![nmc_node("Root", None, 0.0), nmc_node("Panels", Some(0), 5.0)],
            material_indices: vec![0, 0],
        };
        let glb = export_with(mesh([0, hidden]), Some(materials()), Some(nmc), Vec::new(), MaterialMode::Textures);
        assert_eq!(nodes(&glb), [("Root".into(), true), ("Panels".into(), false), ("CryEngine_Z_up".into(), false)], "slot {hidden}");
    }
}

#[test]
fn a_flat_node_with_nothing_to_draw_has_no_mesh() {
    let glb = export_with(mesh([1, 2]), Some(materials()), None, Vec::new(), MaterialMode::Textures);
    assert_eq!(nodes(&glb), [(String::new(), false), ("CryEngine_Z_up".into(), false)]);
}

#[test]
fn an_interior_placement_with_nothing_to_draw_adds_no_node() {
    let placement = |mesh_index| InteriorPlacement {
        mesh_index,
        transform: glam::Mat4::IDENTITY.to_cols_array_2d(),
        palette: None,
        ui_bindings: Vec::new(),
        identity: Default::default(),
    };
    let entry = |name: &str| InteriorCgfEntry {
        animation_controller: None,
        cgf_path: format!("Data/{name}.cgf"),
        material_path: None,
        cover: None,
        name: name.into(),
    };
    let interiors = LoadedInteriors {
        unique_cgfs: vec![entry("proxy"), entry("wall")],
        containers: vec![InteriorContainerData {
            name: "room".into(),
            parent_entity_name: None,
            parent_node_name: None,
            container_transform: glam::Mat4::IDENTITY.to_cols_array_2d(),
            // The second proxy placement comes from the cache.
            placements: vec![placement(0), placement(0), placement(1)],
            lights: Vec::new(),
            room_volumes: Vec::new(),
            environment_probes: Vec::new(),
            fog_volumes: Vec::new(),
            projectors: Vec::new(),
            projector_refusals: Vec::new(),
            palette: None,
            proximity_sensors: Vec::new(),
        }],
    };
    let mut builder = GlbBuilder::new();
    builder.attach_interiors(&interiors, MaterialMode::Textures, None, &mut |_, _| None, &mut |entry| {
        let slots = if entry.name == "proxy" { [1, 1] } else { [0, 0] };
        Some((mesh(slots), Some(materials()), None))
    });
    let meshes: Vec<_> = builder.nodes_json.iter().map(|node| node.mesh.map(|mesh| mesh.value())).collect();
    assert_eq!(meshes, [None, Some(0)], "the room node, then the wall");
    assert_eq!(builder.meshes_json[0].primitives.len(), 2);
}
