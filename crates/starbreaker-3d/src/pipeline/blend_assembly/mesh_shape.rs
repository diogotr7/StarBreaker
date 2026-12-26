//! The digest by which the add-on knows a mesh that the user edited: [`mesh_shape`].
//!
//! The port of `_shape` in the add-on's `runtime/source_mesh.py`: change both together. A mesh of
//! the exporter whose digest is another one is an edited mesh, and a paint change does not replace it.

use sha1::{Digest, Sha1};
use starbreaker_blend::blender_bmesh::Layer;
use starbreaker_blend::relief_hosts::Mesh;

/// The attribute with the normals of the corners.
const CUSTOM_NORMAL: &str = "custom_normal";

/// The points, the corners and the slot of each face, each UV map in its order, the sharp faces and edges, the
/// stored normals, and each colour attribute by its name.
pub(super) fn mesh_shape(mesh: &Mesh) -> String {
    let arrays = &mesh.arrays;
    let faces = arrays.face_offsets.windows(2);
    let mut digest = Sha1::new();
    // An array that the file does not have is all zero. Many small updates are slow.
    fn bytes<const N: usize>(values: impl Iterator<Item = [u8; N]>) -> Vec<u8> {
        values.flatten().collect()
    }
    let or_zero = |values: Vec<u8>, len: usize| if values.is_empty() { vec![0; len] } else { values };
    digest.update(bytes(arrays.positions.iter().flatten().map(|value| value.to_le_bytes())));
    digest.update(bytes(arrays.corner_verts.iter().map(|vertex| vertex.to_le_bytes())));
    digest.update(bytes(faces.clone().map(|face| (face[1] - face[0]).to_le_bytes())));
    digest.update(or_zero(bytes(arrays.material_index.iter().map(|slot| slot.to_le_bytes())), 4 * faces.len()));
    for layer in &arrays.corner_layers {
        if let Layer::Float2(values) = layer {
            digest.update(bytes(values.iter().flatten().map(|value| value.to_le_bytes())));
        }
    }
    digest.update(or_zero(arrays.sharp_face.iter().map(|sharp| u8::from(*sharp)).collect(), faces.len()));
    digest.update(or_zero(arrays.sharp_edge.iter().map(|sharp| u8::from(*sharp)).collect(), arrays.edges.len()));
    if let Some(Layer::Short2(normals)) = mesh.corner_layer(CUSTOM_NORMAL) {
        digest.update(bytes(normals.iter().flatten().map(|value| i32::from(*value).to_le_bytes())));
    }
    let mut layers: Vec<_> = mesh.corner_names.iter().zip(&arrays.corner_layers).chain(mesh.vert_names.iter().zip(&arrays.vert_layers)).collect();
    layers.sort_by_key(|(name, _)| *name);
    for (name, layer) in layers {
        let colours = match layer {
            Layer::ByteColor(values) => values.iter().flatten().copied().collect(),
            Layer::FloatColor(values) => bytes(values.iter().flatten().map(|value| value.to_le_bytes())),
            _ => continue,
        };
        digest.update(name);
        digest.update(colours);
    }
    digest.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use starbreaker_blend::blender_bmesh::MeshArrays;

    use super::*;

    /// The values that Python's `hashlib` gives for the same arrays.
    #[test]
    fn a_shape_is_the_one_of_the_add_on() {
        let mut mesh = Mesh {
            arrays: MeshArrays {
                positions: vec![[0.0, -0.0, 1.5], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 1.0, 0.0]],
                edges: vec![[0, 1], [1, 2], [2, 0], [1, 3], [3, 2]],
                corner_verts: vec![0, 1, 2, 1, 3, 2],
                face_offsets: vec![0, 3, 6],
                corner_layers: vec![Layer::Float2(vec![[0.25, 0.75]; 6]), Layer::ByteColor(vec![[1; 4]; 6]), Layer::Float2(vec![[0.5, 1.0]; 6])],
                ..Default::default()
            },
            corner_names: ["UVMap", "Color", "UVMap.001"].map(str::to_string).to_vec(),
            ..Default::default()
        };
        assert_eq!(mesh_shape(&mesh), "1f0c3e71743cadc49bf3f79cfbee0a1ba3a4b449", "all faces in slot 0 and nothing sharp: the file has no such arrays");

        mesh.arrays.material_index = vec![0, 2];
        mesh.arrays.sharp_face = vec![false, true];
        mesh.arrays.sharp_edge = vec![false, false, true, false, false];
        mesh.arrays.corner_layers.push(Layer::Short2(vec![[7, -9]; 6]));
        mesh.corner_names.push("custom_normal".to_string());
        mesh.arrays.vert_layers.push(Layer::FloatColor(vec![[0.5, 0.25, 1.0, 1.0]; 4]));
        mesh.vert_names.push("Glow".to_string());
        assert_eq!(mesh_shape(&mesh), "091382a6d1bc9e0e552c4e7d7faa8e02dbf4aa6e");
    }
}
