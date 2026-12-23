//! A character definition (`.cdf`) with several parts moves into bone space as
//! one mesh: `load_geometry_parts` on a synthetic archive (WOR-3412).
use super::*;
use crate::decomposed::texture_container_tests::fixture::archive_with_extra;
use crate::decomposed_physics::tests::ivo;
use crate::ivo::skin::stream_type::{IVOINDICES, IVOVERTSUVS};
use starbreaker_chunks::known_types::ivo::{COMPILED_BONES_IVO320, IVO_SKIN2};

/// Where each bone sits in the model; all bones are unrotated.
const BONES: [(&str, i32, [f32; 3]); 3] =
    [("root", -1, [0.0; 3]), ("cage", 0, [0.0, 0.0, 2.0]), ("foot", 0, [1.0, 0.0, 0.5])];
const TRIANGLE: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];

fn floats(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// A `.chr` with [`BONES`] (`CompiledBones` v900).
fn skeleton() -> Vec<u8> {
    let mut chunk = (BONES.len() as u32).to_le_bytes().to_vec();
    for (_, parent, [x, y, z]) in BONES {
        chunk.extend([0; 8]);
        chunk.extend(parent.to_le_bytes());
        // The parent is the root at the origin: relative = world.
        for _ in 0..2 {
            chunk.extend(floats(&[0.0, 0.0, 0.0, 1.0, x, y, z]));
        }
    }
    for (name, ..) in BONES {
        chunk.extend(name.bytes().chain([0]));
    }
    ivo(&[(COMPILED_BONES_IVO320, chunk)])
}

/// A `.skinm` with [`TRIANGLE`] drawn at `bone`, in model space as the game stores it.
fn part_on(bone: usize) -> Vec<u8> {
    let mut chunk = vec![0u8; 4 + 76 + 88 + 48];
    for (offset, count) in [(8, 3u32), (12, 3), (16, 1)] {
        chunk[offset..offset + 4].copy_from_slice(&count.to_le_bytes()); // vertices, indices, submeshes
    }
    chunk[170..172].copy_from_slice(&(bone as u16).to_le_bytes()); // node_parent_index
    chunk[176..180].copy_from_slice(&3u32.to_le_bytes()); // num_indices
    chunk[188..192].copy_from_slice(&3u32.to_le_bytes()); // num_vertices
    chunk.extend(IVOVERTSUVS.to_le_bytes());
    chunk.extend(20u32.to_le_bytes());
    for corner in TRIANGLE {
        chunk.extend(floats(&std::array::from_fn::<f32, 3, _>(|i| corner[i] + BONES[bone].2[i])));
        chunk.extend([0; 8]); // colour, UV
    }
    chunk.extend([0; 4]); // streams start on 8 bytes
    chunk.extend(IVOINDICES.to_le_bytes());
    chunk.extend(2u32.to_le_bytes());
    chunk.extend([0u16, 1, 2, 0].iter().flat_map(|i| i.to_le_bytes()));
    ivo(&[(IVO_SKIN2, chunk)])
}

/// The ATLS power suits: the first part (the cage) hangs on one bone that is
/// not the root, which alone is enough for a bone hierarchy. The later parts
/// must move into the space of their bones too, or the bones push them away.
#[test]
fn every_part_of_a_character_definition_moves_into_bone_space() {
    let cdf = r#"<CharacterDefinition><Model File="Test/suit.chr"/><AttachmentList>
        <Attachment Type="CA_SKIN" AName="cage" Binding="Test/cage.skin"/>
        <Attachment Type="CA_SKIN" AName="foot" Binding="Test/foot.skin"/>
        </AttachmentList></CharacterDefinition>"#;
    let archive = archive_with_extra(vec![
        (r"Data\Test\suit.cdf", crate::test_xml::encode(cdf)),
        (r"Data\Test\suit.chr", skeleton()),
        (r"Data\Test\cage.skinm", part_on(1)),
        (r"Data\Test\foot.skinm", part_on(2)),
    ]);
    let opts = ExportOptions {
        material_mode: MaterialMode::None,
        lod_level: 0,
        apply_default_animation_pose: false,
        ..Default::default()
    };

    let (mesh, _, _, nmc, ..) =
        load_geometry_parts(&archive.p4k, "Test/suit.cdf", "", &opts, &mut PngCache::new(), false).unwrap();

    assert_eq!(nmc.expect("the bones are the node hierarchy").nodes.len(), BONES.len());
    let nodes: Vec<u16> = mesh.submeshes.iter().map(|s| s.node_parent_index).collect();
    assert_eq!(nodes, [1, 2]);
    assert_eq!(mesh.positions, [TRIANGLE, TRIANGLE].concat(), "each part in the space of its own bone");
}
