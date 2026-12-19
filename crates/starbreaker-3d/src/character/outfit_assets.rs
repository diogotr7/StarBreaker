//! What the add-on needs to dress a character that is already in an open
//! scene (step C3, WOR-1444), added to the `root_entity.character.outfit`
//! block (`docs/decomposed-export-contract.md`, "Character pieces"):
//!
//! - [`added_bones`]: the rest of each bone the worn parts add to the
//!   character's skeleton (cloth, strap and port bones), as the `.blend`
//!   writer makes them (`pipeline::blend_assembly::rig::bone_rests`): a swap
//!   writes no new `scene.blend`, so the add-on adds these bones itself.
//! - [`link_assets`]: each outfit object's `mesh_asset`, `material_sidecar`
//!   and `palette_id`, from the package's `children[]` entry of that object;
//!   for a rigid item and each part of its `loadout`, also its scene placement
//!   (parent object, helper node, local transform).
//! - [`piece_mesh_asset`]: the `mesh_asset` a `character build` gives a worn
//!   piece, before it is exported (the armour catalogue records it, so the
//!   add-on can tell which pieces are not in the export root yet).

use std::collections::HashSet;

use serde_json::{Value, json};
use starbreaker_p4k::MappedP4k;

use crate::pipeline::blend_assembly::rig::bone_rests;
use crate::skeleton::Bone;

/// The `mesh_asset` (export-root path) that a `character build` writes for
/// a worn piece of geometry `geometry` (the DataCore path the outfit takes:
/// [`super::loadout::worn_geometry`] or, `rigid`,
/// [`super::rigid::rigid_geometry`]). The package names the mesh by the
/// same steps: a garment at its shared piece path
/// ([`super::outfit::piece_geometry_path`]), a rigid item at its first
/// geometry file; then the decomposed writer's name at the build's level and
/// format ([`super::build::build_options`]). The case of a folder can differ
/// from the written file: the writer keeps the case of the first file it
/// stores in a folder (`decomposed::OutputFiles`), so compare paths in any
/// case. `None`: a rigid geometry that does not resolve (the build skips its
/// mesh too).
pub(crate) fn piece_mesh_asset(p4k: &MappedP4k, geometry: &str, rigid: bool) -> Option<String> {
    let opts = super::build::build_options(0);
    let path = if rigid {
        let resolved = crate::pipeline::entity_export::resolve_geometry_files(p4k, geometry).ok()?;
        resolved.parts.into_iter().next()?.path
    } else {
        super::outfit::piece_geometry_path(geometry)
    };
    Some(crate::decomposed::mesh_asset_relative_path(p4k, &path, "", opts.lod_level, opts.format))
}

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

/// The fields of a `children[]` entry that place it in the scene: the object
/// it hangs on, the helper node of that object, and its transform there.
const PLACEMENT: [&str; 4] = ["parent_entity_name", "parent_node_name", "local_transform_sc", "source_transform_basis"];

/// Copy `mesh_asset`, `material_sidecar` and `palette_id` (the entry's tint
/// palette in the package's `palettes.json`) of each `children[]` entry of
/// `scene` (a package `scene.json`) onto the outfit object of the same name
/// (`body`, `pieces[]`, `rigid[]`, and each part of a rigid item's
/// `loadout`). A rigid item and a loadout part also get the child's
/// placement ([`PLACEMENT`]): a swap writes no `scene.json`, so the add-on
/// places them from the result. The scene parent can differ from a loadout
/// part's `parent` (the child loader moves the parts of a node with no
/// geometry onto its parent). A part with no child (a node the loader skips)
/// gets nothing.
pub(crate) fn link_assets(scene: &mut Value) {
    let children = scene["children"].as_array().cloned().unwrap_or_default();
    let link = |object: &mut Value, placed: bool| {
        let Some(child) = children.iter().find(|c| c["entity_name"] == object["object"]) else { return };
        for key in ["mesh_asset", "material_sidecar", "palette_id"] {
            object[key] = child[key].clone();
        }
        for key in PLACEMENT.iter().filter(|_| placed) {
            object[*key] = child[*key].clone();
        }
    };
    let outfit = &mut scene["root_entity"]["character"]["outfit"];
    if let Some(body) = outfit.get_mut("body").filter(|b| b.is_object()) {
        link(body, false);
    }
    outfit.get_mut("pieces").and_then(Value::as_array_mut).into_iter().flatten().for_each(|p| link(p, false));
    for rigid in outfit.get_mut("rigid").and_then(Value::as_array_mut).into_iter().flatten() {
        link(rigid, true);
        rigid.get_mut("loadout").and_then(Value::as_array_mut).into_iter().flatten().for_each(|p| link(p, true));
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
                {"entity_name": "arms", "mesh_asset": "Data/a.blend", "material_sidecar": "Data/a.materials.json",
                 "palette_id": "palette/arms"},
                {"entity_name": "other", "mesh_asset": "Data/o.blend", "material_sidecar": "Data/o.materials.json"},
            ],
            "root_entity": {"character": {"outfit": {"body": null, "pieces": [{"object": "arms"}], "rigid": []}}},
        });
        link_assets(&mut scene);
        let piece = &scene["root_entity"]["character"]["outfit"]["pieces"][0];
        assert_eq!(piece["mesh_asset"], "Data/a.blend");
        assert_eq!(piece["material_sidecar"], "Data/a.materials.json");
        assert_eq!(piece["palette_id"], "palette/arms");
    }

    #[test]
    fn a_carried_item_and_its_loadout_parts_get_their_scene_placement() {
        let m = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.1, 0.2, 0.3, 1.0]];
        let mut scene = json!({
            "children": [
                {"entity_name": "rifle@back", "mesh_asset": "Data/r.blend", "material_sidecar": "Data/r.materials.json",
                 "parent_entity_name": "pack", "parent_node_name": "wep_attach", "local_transform_sc": m,
                 "source_transform_basis": "gltf_y_up"},
                // The sight's parent node has no geometry: the scene puts it on the grandparent.
                {"entity_name": "sight@back", "mesh_asset": "Data/s.blend", "material_sidecar": "Data/s.materials.json",
                 "parent_entity_name": "rifle@back", "parent_node_name": "optics_attach", "local_transform_sc": m,
                 "source_transform_basis": "gltf_y_up"},
            ],
            "root_entity": {"character": {"outfit": {"body": null, "pieces": [], "rigid": [
                {"object": "rifle@back", "loadout": [
                    {"object": "rail@back", "parent": "rifle@back"},
                    {"object": "sight@back", "parent": "rail@back"},
                    {"object": "shield@back", "parent": "rifle@back"},
                ]},
            ]}}},
        });
        link_assets(&mut scene);
        let rifle = &scene["root_entity"]["character"]["outfit"]["rigid"][0];
        assert_eq!(rifle["parent_entity_name"], "pack");
        assert_eq!(rifle["parent_node_name"], "wep_attach");
        assert_eq!(rifle["local_transform_sc"], json!(m));
        let parts = rifle["loadout"].as_array().unwrap();
        // No package child (no geometry, or a skipped node): no asset and no placement.
        assert!(parts[0].get("mesh_asset").is_none());
        assert!(parts[0].get("parent_entity_name").is_none());
        assert_eq!(parts[1]["mesh_asset"], "Data/s.blend");
        assert_eq!(parts[1]["parent"], "rail@back", "the loadout parent stays");
        assert_eq!(parts[1]["parent_entity_name"], "rifle@back", "the scene parent is added");
        assert_eq!(parts[1]["parent_node_name"], "optics_attach");
        assert!(parts[2].get("mesh_asset").is_none());
    }
}
