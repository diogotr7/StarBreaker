//! Tests of the skin media (`skin_media`): which meshes one host renders, and what the add-on
//! and Blender read of it. `starbreaker-nodes/tests/skin_medium.rs` has the node group itself.

use serde_json::{json, Value};
use starbreaker_blend::action::ID_ADT_OFFSET;
use starbreaker_blend::dna::layout;
use starbreaker_blend::reader::{cstr, i16_at, ptr_at, Block, BlendFile};

use super::package_files::PackageFiles;
use super::tests_foreign_meshes::square;
use super::tests_rig::bones;
use super::tests_scene_materials::{file, instance, package_files, record, slot, GRAPH};
use super::tests_scene_state::passes;
use super::*;

const GROUP: &str = "StarBreaker Skin Medium body";
/// Every `OB_HIDE_*` ray bit.
const NO_RAYS: i16 = 0x1f8;
const HIDDEN: i16 = 0x5;

/// A mesh on the skeleton: name, vertices, slot.
type Mesh<'a> = (&'a str, usize, (&'a str, u32));

/// The body scatters, and so do the head and the teeth; the bra is a plain surface.
const MESHES: [Mesh; 4] = [("teeth", 10, ("teeth", 3)), ("body", 200, ("torso", 1)), ("head", 90, ("head", 2)), ("bra", 300, ("cloth", 4))];

/// A scene with these meshes on one armature, after `change` of the instances. `material`: a
/// change of the record of this number.
fn scene(material: Option<(usize, &str, Value)>, change: impl Fn(&mut LinkedMeshInstance)) -> Vec<u8> {
    let mut records = vec![record("torso", 1), record("head", 2), record("teeth", 3), record("cloth", 4)];
    for skin in &mut records[..3] {
        skin["shader_family"] = json!("HumanSkin_V2");
        skin["shader_graph"]["variant_key"] = json!("skin");
    }
    if let Some((index, field, value)) = material {
        records[index][field] = value;
    }
    let mut files = package_files(GRAPH, records);
    let mut graph: Value = serde_json::from_slice(&files[3].bytes).unwrap();
    graph["variant_key"] = json!("skin");
    graph["outputs"]["lighting_type"] = json!("skin");
    files.push(ExportedFile {
        relative_path: "Data/ShaderGraphs/skin.json".into(), bytes: graph.to_string().into(), kind: ExportedFileKind::PackageManifest,
    });

    files.extend(MESHES.map(|(name, ..)| file(&format!("Data/{name}.blend"), mesh_to_blend(name, &square(0.0, 1.0, 0.0), &None, None, None, &[], &[]).unwrap())));

    let instances = MESHES.map(|(name, _, (material, id))| {
        let mut mesh = LinkedMeshInstance {
            name: name.into(), source_object_name: name.into(), mesh_name: name.into(), mesh_asset: format!("Data/{name}.blend"),
            ..instance(vec![slot(material, id)])
        };
        change(&mut mesh);
        mesh
    });
    let key = |name: &str| format!("data/{name}.blend");
    let rig = SceneRig {
        root_bones: &bones(),
        bones_by_asset: &HashMap::new(),
        skin_joints: &MESHES.iter().map(|(name, ..)| (key(name), vec!["root".to_string()])).collect(),
        vertex_counts: &MESHES.iter().map(|(name, vertices, _)| ((key(name), name.to_string()), *vertices)).collect(),
        clips: &[],
    };
    create_scene_blend_package_with_instances_and_decal_offsets(
        "Seat", "Seat", &instances, &[], &HashMap::new(), &HashSet::new(), &HashSet::new(), LARGE_HULL_DECAL_LIFT, Some(&rig),
        Some(&PackageFiles::new(&files, None, None, None)),
    )
    .unwrap()
}

fn object<'a>(blend: &'a BlendFile, name: &str) -> Block<'a> {
    blend.ids(b"OB").find(|block| block.id_name() == name).unwrap_or_else(|| panic!("no object {name}"))
}

/// The names of the modifiers of the object, in stack order.
fn modifiers(blend: &BlendFile, name: &str) -> Vec<String> {
    let at = layout("ModifierData").offset("name");
    blend.list(object(blend, name).data, layout("Object").offset("modifiers")).iter().map(|m| cstr(m.data, at, 64).to_string()).collect()
}

fn rays(blend: &BlendFile, name: &str) -> i16 {
    i16_at(object(blend, name).data, 1082)
}

fn is_driven(blend: &BlendFile, name: &str) -> bool {
    ptr_at(object(blend, name).data, ID_ADT_OFFSET) != 0
}

#[test]
fn the_largest_skin_mesh_renders_the_skin_of_its_skeleton() {
    let bytes = scene(None, |_| {});
    let blend = BlendFile::parse(&bytes).unwrap();
    assert_eq!(modifiers(&blend, "body").last().unwrap(), "StarBreaker Skin Medium");
    let stack = blend.list(object(&blend, "body").data, layout("Object").offset("modifiers"));
    let group = blend.block(ptr_at(stack.last().unwrap().data, layout("NodesModifierData").offset("node_group"))).unwrap();
    assert_eq!(group.id_name(), GROUP);
    let objects: Vec<_> = blend
        .blocks()
        .filter(|block| block.sdna == layout("bNodeSocketValueObject").sdna_index && block.data.len() == layout("bNodeSocketValueObject").size)
        .map(|block| blend.block(ptr_at(block.data, 0)).unwrap().id_name().to_string())
        .collect();
    assert_eq!(objects, ["head", "teeth"], "by name");

    for name in ["head", "teeth"] {
        assert!(!modifiers(&blend, name).contains(&"StarBreaker Skin Medium".to_string()));
        assert_eq!((rays(&blend, name), is_driven(&blend, name)), (NO_RAYS, true), "{name}");
    }
    for name in ["body", "bra"] {
        assert_eq!((rays(&blend, name), is_driven(&blend, name)), (0, false), "{name}");
    }
    assert!(blend.blocks().any(|block| block.data == b"visible_volume_scatter\0"));
    assert_eq!(blend.blocks().filter(|block| block.data == b"body\0").count(), 2, "each source names its host");
    assert_eq!(passes(&bytes)["skin_media"], 1);
}

/// The passes over all objects (relief hosts, projected decals, raised sheets, lamps) need the place of each one.
#[test]
fn the_drivers_of_a_source_do_not_hide_its_place() {
    let bytes = scene(None, |_| {});
    let blend = BlendFile::parse(&bytes).unwrap();
    assert!(is_driven(&blend, "head"));
    let passes = passes(&bytes);
    for pass in ["pom_foreign_hosts", "projected_decals", "raised_sheets", "area_lights"] {
        assert_eq!(passes[pass], 1, "{pass}");
    }
}

fn has_medium(blend: &BlendFile) -> bool {
    blend.ids(b"NT").any(|group| group.id_name() == GROUP)
}

/// The add-on knows only then which meshes scatter, or it makes a material of the medium.
#[test]
fn a_skeleton_whose_medium_needs_a_material_of_the_add_on_has_none() {
    for change in [(3, "missing_data", json!({"cause": "retired"})), (1, "record_key", json!(""))] {
        let bytes = scene(Some(change), |_| {});
        let blend = BlendFile::parse(&bytes).unwrap();
        assert!(!has_medium(&blend));
        assert!(!is_driven(&blend, "teeth"));
        assert_eq!(passes(&bytes).get("skin_media"), None);
    }
}

/// The graph says that the bra does not scatter, whoever makes its material.
#[test]
fn a_plain_material_of_the_add_on_is_no_reason_to_leave_the_medium() {
    let bytes = scene(Some((3, "record_key", json!(""))), |_| {});
    let blend = BlendFile::parse(&bytes).unwrap();
    assert!(!blend.ids(b"MA").any(|material| material.id_name() == "seat:cloth"), "the add-on makes it");
    assert!(has_medium(&blend));
    assert_eq!(passes(&bytes)["skin_media"], 1);
}

#[test]
fn a_hidden_host_lets_its_sources_render() {
    let hide = |hidden: &'static str| move |mesh: &mut LinkedMeshInstance| mesh.hidden = mesh.name == hidden;
    let bytes = scene(None, hide("body"));
    let blend = BlendFile::parse(&bytes).unwrap();
    assert_eq!((rays(&blend, "body"), rays(&blend, "head"), rays(&blend, "teeth")), (HIDDEN, 0, 0));
    let bytes = scene(None, hide("head"));
    let blend = BlendFile::parse(&bytes).unwrap();
    assert_eq!((rays(&blend, "body"), rays(&blend, "head"), rays(&blend, "teeth")), (0, HIDDEN | NO_RAYS, NO_RAYS));
}
