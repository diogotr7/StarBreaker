//! A mesh that `mesh_file` writes reads back the same, with nothing of it lost.
//!
//! The ignored test takes the mesh assets of an export: `MESH_FILES=<folder> cargo test -p
//! starbreaker-blend --test mesh_file -- --ignored --nocapture`.

use std::path::{Path, PathBuf};

use starbreaker_blend::blender_bmesh::{Layer, MeshArrays};
use starbreaker_blend::mesh_file::StoredMesh;
use starbreaker_blend::reader::BlendFile;
use starbreaker_blend::relief_hosts::Mesh;
use starbreaker_blend::{build_mesh_stub, write_block, IdPropValue, Properties, PtrAlloc, BLEND_MAGIC, SDNA_IDX_MESH};

fn file(blocks: &[u8]) -> BlendFile {
    BlendFile::parse(&[BLEND_MAGIC, blocks].concat()).unwrap()
}

/// `stored` in a new file, with its materials as blocks that have only a name.
fn copy(stored: &StoredMesh, name: &str, mesh: &Mesh) -> StoredMesh {
    let mut ptrs = PtrAlloc::new(0x1000);
    let mut out = Vec::new();
    let materials: Vec<u64> = stored
        .materials
        .iter()
        .map(|material| {
            let Some(material) = material else { return 0 };
            let ptr = ptrs.alloc();
            let mut head = vec![0u8; 40];
            head.extend(format!("MA{material}\0").bytes());
            head.resize(400, 0);
            write_block(&mut out, b"MA\0\0", 0, ptr, 1, &head);
            ptr
        })
        .collect();
    let properties = Properties::new(&mut ptrs, stored.int_properties.clone());
    let ptr = ptrs.alloc();
    stored.write(&mut out, &mut ptrs, ptr, name, mesh, &materials, &properties).unwrap();
    StoredMesh::read(&file(&out), name).unwrap()
}

/// A mesh with every kind of attribute, on every domain.
fn stored() -> StoredMesh {
    let mut block = Vec::new();
    write_block(&mut block, b"ME\0\0", SDNA_IDX_MESH, 0x10, 1, &build_mesh_stub("body"));
    let mut stored = StoredMesh::read(&file(&block), "body").unwrap();
    stored.group_names = vec!["starbreaker_decal_offset".into(), "second".into()];
    stored.materials = vec![Some("paint".into()), None, Some("decal".into())];
    stored.int_properties = vec![("slots".into(), IdPropValue::IntArray(vec![-1, 0, 7])), ("cut".into(), IdPropValue::Int(3))];
    stored.mesh = Mesh {
        arrays: MeshArrays {
            positions: vec![[0.0, -0.0, 1.5], [1.0, 0.0, 0.0], [0.0, 1.0, f32::MIN_POSITIVE], [1.0, 1.0, 0.0]],
            edges: vec![[0, 1], [1, 2], [2, 0], [1, 3], [3, 2]],
            corner_verts: vec![0, 1, 2, 1, 3, 2],
            corner_edges: vec![0, 1, 2, 3, 4, 1],
            face_offsets: vec![0, 3, 6],
            material_index: vec![2, 0],
            sharp_face: vec![true, false],
            sharp_edge: vec![false, true, false, false, true],
            uv_seam: vec![true, false, false, false, false],
            vertex_groups: Some(vec![vec![(0, 1.0)], vec![], vec![(1, 0.25), (0, 0.5)], vec![]]),
            vert_layers: vec![Layer::Float(vec![0.5, 1.0, 2.0, 3.0])],
            face_layers: vec![Layer::Int(vec![4, -9])],
            corner_layers: vec![
                Layer::Float2(vec![[0.25, 0.75]; 6]),
                Layer::Short2(vec![[-3, 4]; 6]),
                Layer::ByteColor(vec![[1, 2, 3, 255]; 6]),
                Layer::FloatColor(vec![[0.1, 0.2, 0.3, 1.0]; 6]),
                Layer::Bool(vec![true, false, true, false, true, false]),
                Layer::Float3(vec![[0.0, 0.6, 0.8]; 6]),
            ],
            ..Default::default()
        },
        vert_names: vec!["height".into()],
        corner_names: ["UVMap", "custom_normal", "Color", "host_color", "pick", "tangent"].map(String::from).to_vec(),
    };
    stored
}

#[test]
fn a_mesh_reads_back_as_it_was_written() {
    let mut stored = stored();
    // The names of the face layers are private: a layer without one is an error.
    let mut ptrs = PtrAlloc::new(0x1000);
    let error = stored.write(&mut Vec::new(), &mut ptrs, 0x10, "body", &stored.mesh, &[], &Properties::default()).unwrap_err();
    assert!(error.contains("0 names for 1 attributes"), "{error}");
    stored.mesh.arrays.face_layers.clear();

    let read = copy(&stored, "body_cut", &stored.mesh);
    assert_eq!(read.name, "body_cut");
    assert_eq!(read.mesh, stored.mesh);
    assert_eq!(read.group_names, stored.group_names);
    assert_eq!(read.materials, stored.materials);
    assert_eq!(read.int_properties, stored.int_properties);
}

fn blends(folder: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            blends(&path, out);
        } else if path.extension().is_some_and(|extension| extension == "blend") {
            out.push(path);
        }
    }
}

#[test]
#[ignore = "needs the mesh assets of an export, in MESH_FILES"]
fn the_meshes_of_an_export_read_back_as_they_were_written() {
    let mut files = Vec::new();
    blends(Path::new(&std::env::var_os("MESH_FILES").expect("MESH_FILES=<folder>")), &mut files);
    let mut meshes = 0;
    for path in &files {
        let blend = BlendFile::parse(&std::fs::read(path).unwrap()).unwrap();
        for block in blend.ids(b"ME").filter(|block| starbreaker_blend::reader::i32_at(block.data, 432) > 0) {
            let stored = StoredMesh::read(&blend, block.id_name()).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            let read = copy(&stored, &stored.name, &stored.mesh);
            assert_eq!(read.mesh, stored.mesh, "{} {}", path.display(), stored.name);
            assert_eq!((&read.materials, &read.int_properties), (&stored.materials, &stored.int_properties));
            meshes += 1;
        }
    }
    assert!(meshes > 0);
    println!("SAME {meshes} meshes in {} files", files.len());
}
