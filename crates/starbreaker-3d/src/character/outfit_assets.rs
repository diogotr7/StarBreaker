//! What the add-on needs to dress a character that is already in an open
//! scene (step C3, WOR-1444), added to the `root_entity.character.outfit`
//! block (`docs/decomposed-export-contract.md`, "Character pieces"):
//!
//! - [`added_bones`]: the rest of each bone the worn parts add to the
//!   character's skeleton (cloth, strap and port bones), as the `.blend`
//!   writer makes them (`pipeline::blend_assembly::rig::bone_rests`): a swap
//!   writes no new `scene.blend`, so the add-on adds these bones itself.
//! - [`link_assets`]: each outfit object's `mesh_asset` and
//!   `material_sidecar`, from the package's `children[]` entry of that object.

use std::collections::HashSet;

use serde_json::{Value, json};

use crate::pipeline::blend_assembly::rig::bone_rests;
use crate::skeleton::Bone;

/// The bones of `all` whose names `base` lacks, in `all`'s order (parents
/// first): `{name, parent, head, rotation, length}` in armature space
/// (metres, the space the meshes are written in). `rotation` is three
/// columns, Blender's layout: the bone points along the second. `parent` is
/// a bone name (`null` for a root).
pub(crate) fn added_bones(all: &[Bone], base: &[Bone]) -> Value {
    let known: HashSet<&str> = base.iter().map(|b| b.name.as_str()).collect();
    let rests = bone_rests(all);
    let added: Vec<Value> = rests
        .iter()
        .filter(|r| !known.contains(r.name.as_str()))
        .map(|r| {
            json!({
                "name": r.name,
                "parent": r.parent.map(|p| rests[p].name.clone()),
                "head": r.head,
                "rotation": r.rotation,
                "length": r.length,
            })
        })
        .collect();
    Value::Array(added)
}

/// Copy `mesh_asset` and `material_sidecar` of each `children[]` entry of
/// `scene` (a package `scene.json`) onto the outfit object of the same name
/// (`body`, `pieces[]`, `rigid[]`).
pub(crate) fn link_assets(scene: &mut Value) {
    let children = scene["children"].as_array().cloned().unwrap_or_default();
    let link = |object: &mut Value| {
        let Some(child) = children.iter().find(|c| c["entity_name"] == object["object"]) else { return };
        for key in ["mesh_asset", "material_sidecar"] {
            object[key] = child[key].clone();
        }
    };
    let outfit = &mut scene["root_entity"]["character"]["outfit"];
    if let Some(body) = outfit.get_mut("body").filter(|b| b.is_object()) {
        link(body);
    }
    for kind in ["pieces", "rigid"] {
        outfit.get_mut(kind).and_then(Value::as_array_mut).into_iter().flatten().for_each(link);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bone(name: &str, parent: Option<u16>, z: f32) -> Bone {
        Bone {
            name: name.into(),
            parent_index: parent,
            object_node_index: None,
            local_position: [0.0; 3],
            local_rotation: [1.0, 0.0, 0.0, 0.0],
            world_position: [0.0, 0.0, z],
            world_rotation: [1.0, 0.0, 0.0, 0.0],
            bind_world_position: [0.0, 0.0, z],
            bind_world_rotation: [1.0, 0.0, 0.0, 0.0],
        }
    }

    #[test]
    fn added_bones_are_the_ones_the_base_lacks_with_their_parent_name() {
        let base = vec![bone("Hips", None, 1.0), bone("Spine", Some(0), 1.2)];
        let mut all = base.clone();
        all.push(bone("strap", Some(1), 1.3));
        all.push(bone("strap_end", Some(2), 1.4));
        let added = added_bones(&all, &base);
        let names: Vec<(&str, Option<&str>)> =
            added.as_array().unwrap().iter().map(|b| (b["name"].as_str().unwrap(), b["parent"].as_str())).collect();
        assert_eq!(names, [("strap", Some("Spine")), ("strap_end", Some("strap"))]);
        assert_eq!(added[0]["head"], json!([0.0, 0.0, 1.3f32]));
        assert!(added[0]["length"].as_f64().unwrap() > 0.0);
    }

    #[test]
    fn assets_come_from_the_child_of_the_same_name() {
        let mut scene = json!({
            "children": [
                {"entity_name": "arms", "mesh_asset": "Data/a.blend", "material_sidecar": "Data/a.materials.json"},
                {"entity_name": "other", "mesh_asset": "Data/o.blend", "material_sidecar": "Data/o.materials.json"},
            ],
            "root_entity": {"character": {"outfit": {"body": null, "pieces": [{"object": "arms"}], "rigid": []}}},
        });
        link_assets(&mut scene);
        let piece = &scene["root_entity"]["character"]["outfit"]["pieces"][0];
        assert_eq!(piece["mesh_asset"], "Data/a.blend");
        assert_eq!(piece["material_sidecar"], "Data/a.materials.json");
    }
}
