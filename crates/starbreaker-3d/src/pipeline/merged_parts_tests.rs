//! A character definition (`.cdf`) with several parts moves into bone space as
//! one mesh: `load_geometry_parts` on a synthetic archive (WOR-3412). A later
//! part keeps the offsets of its own nodes (WOR-3492). Each part wears its
//! material (WOR-3491).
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
pub(crate) fn skeleton() -> Vec<u8> {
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
pub(crate) fn part_on(bone: usize) -> Vec<u8> {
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
        load_geometry_parts(&archive.p4k, "Test/suit.cdf", "", &Default::default(), &opts, &mut PngCache::new(), false).unwrap();

    assert_eq!(nmc.expect("the bones are the node hierarchy").nodes.len(), BONES.len());
    let nodes: Vec<u16> = mesh.submeshes.iter().map(|s| s.node_parent_index).collect();
    assert_eq!(nodes, [1, 2]);
    assert_eq!(mesh.positions, [TRIANGLE, TRIANGLE].concat(), "each part in the space of its own bone");
}

/// An `NMC_FULL` chunk: a mesh node at `offset` under a root helper node at `root`.
fn offset_node(offset: [f32; 3], root: [f32; 3]) -> Vec<u8> {
    let names = b"mesh\0helper\0";
    let mut chunk: Vec<u8> =
        [0, 2, 1, 0, 0, names.len() as i32, 0, 0].iter().flat_map(|v: &i32| v.to_le_bytes()).collect();
    for ([x, y, z], parent, kind) in [(offset, 1u16, 0u16), (root, u16::MAX, 3)] {
        let mut node = [0u8; 208];
        node[80..128].copy_from_slice(&floats(&[1.0, 0.0, 0.0, x, 0.0, 1.0, 0.0, y, 0.0, 0.0, 1.0, z]));
        node[148..150].copy_from_slice(&parent.to_le_bytes());
        node[150..152].copy_from_slice(&kind.to_le_bytes());
        chunk.extend(node);
    }
    chunk.extend([0; 32]);
    chunk.extend(names);
    chunk
}

/// An engine nozzle: a skin, plus a housing `.cga` on the root bone. The mesh
/// of the housing sits on a node with its own offset, which must survive the merge.
#[test]
fn a_merged_part_keeps_the_offset_of_its_own_node() {
    let cdf = r#"<CharacterDefinition><Model File="Test/engine.chr"/><AttachmentList>
        <Attachment Type="CA_SKIN" AName="nozzle" Binding="Test/nozzle.skin"/>
        <Attachment Type="CA_BONE" AName="housing" Binding="Test/housing.cga" BoneName="root"
            RelRotation="1,0,0,0" RelPosition="0,0,0"/>
        </AttachmentList></CharacterDefinition>"#;
    let nodes = offset_node([0.0, 2.0, 0.0], [0.0, 0.0, 3.0]);
    let archive = archive_with_extra(vec![
        (r"Data\Test\engine.cdf", crate::test_xml::encode(cdf)),
        (r"Data\Test\engine.chr", skeleton()),
        (r"Data\Test\nozzle.skinm", part_on(0)),
        (r"Data\Test\housing.cga", ivo(&[(crate::nmc::NMC_FULL, nodes)])),
        (r"Data\Test\housing.cgam", part_on(0)),
    ]);
    let opts = ExportOptions {
        material_mode: MaterialMode::None,
        lod_level: 0,
        apply_default_animation_pose: false,
        ..Default::default()
    };

    let (mesh, ..) =
        load_geometry_parts(&archive.p4k, "Test/engine.cdf", "", &Default::default(), &opts, &mut PngCache::new(), false).unwrap();

    let housing = TRIANGLE.map(|[x, y, z]| [x, y + 2.0, z + 3.0]);
    assert_eq!(mesh.positions, [TRIANGLE, housing].concat());
}

/// An entity repaints the attachments it lists in `MaterialAttachments`; the
/// others keep the material the character definition authors.
#[test]
fn listed_attachments_wear_the_material_of_the_entity() {
    let cdf = r#"<CharacterDefinition><Model File="Test/suit.chr"/><AttachmentList>
        <Attachment Type="CA_SKIN" AName="cage" Binding="Test/cage.skin" Material="Test/base"/>
        <Attachment Type="CA_SKIN" AName="foot" Binding="Test/foot.skin" Material="Test/base"/>
        <Attachment Type="CA_SKIN" AName="emblem" Binding="Test/foot.skin" Material="Test/base"/>
        </AttachmentList></CharacterDefinition>"#;
    let material = |name: &str| {
        crate::test_xml::encode(&format!(
            r#"<Material MtlFlags="256"><SubMaterials><Material Name="{name}" Shader="Illum"/></SubMaterials></Material>"#
        ))
    };
    let archive = archive_with_extra(vec![
        (r"Data\Test\suit.cdf", crate::test_xml::encode(cdf)),
        (r"Data\Test\suit.chr", skeleton()),
        (r"Data\Test\cage.skinm", part_on(1)),
        (r"Data\Test\foot.skinm", part_on(2)),
        (r"Data\Test\base.mtl", material("base")),
        (r"Data\Test\painted.mtl", material("painted")),
    ]);
    let opts = ExportOptions {
        material_mode: MaterialMode::Colors,
        lod_level: 0,
        apply_default_animation_pose: false,
        ..Default::default()
    };
    let worn = |attachments: &str| -> Vec<String> {
        let attachments = MaterialAttachments { worn: attachments.into(), paints: Vec::new() };
        let (mesh, materials, ..) = load_geometry_parts(
            &archive.p4k, "Test/suit.cdf", "Test/painted.mtl", &attachments, &opts, &mut PngCache::new(), false,
        )
        .unwrap();
        let materials = materials.expect("a material set").materials;
        mesh.submeshes.iter().map(|s| materials[s.material_id as usize].name.clone()).collect()
    };

    assert_eq!(worn("Cage, foot"), ["painted", "painted", "base"]);
    assert_eq!(worn(""), ["base", "base", "base"]);
}
