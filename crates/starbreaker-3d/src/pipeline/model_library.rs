//! A package with each model of a list one time: [`export_models`]. A scene that places the models many times links
//! them from its `scene.blend`, as [`ModelLibrary`] says.
//!
//! The package is that of a socpak with one container for each model, so the models get the meshes, modifiers and
//! materials of every other static object.

use std::collections::HashMap;

use glam::Mat4;
use starbreaker_blend::dna::layout;
use starbreaker_blend::reader::{BlendFile, ptr_at};
use starbreaker_datacore::database::Database;
use starbreaker_p4k::MappedP4k;

use super::blend_assembly::interior_parent_empty_name;
use super::{
    DecomposedExport, ExportOptions, InteriorCgfEntry, InteriorContainerData, LoadedInteriors, check_socpak_decomposed_options,
    ensure_supported_export_options, placements_input, write_decomposed_export_blend,
};
use crate::Error;
use crate::decomposed::package_scene_path;
use crate::planet::ObjectModel;
use crate::types::{InteriorPlacement, PlacementIdentity};

/// `OB_MESH`.
const MESH_OBJECT: u8 = 1;

/// The file with the models.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelLibrary {
    /// Export-root-relative path of the `.blend`.
    pub blend: String,
    /// For each model the names of its mesh objects in the file. A model stands at the origin, in its own axes and in metres.
    pub models: Vec<Vec<String>>,
}

/// The package `name` with the `models`. It fails when a model gives no mesh.
pub fn export_models(
    db: &Database, p4k: &MappedP4k, name: &str, models: &[ObjectModel], opts: &ExportOptions,
) -> Result<(DecomposedExport, ModelLibrary), Error> {
    check_socpak_decomposed_options(opts)?;
    ensure_supported_export_options(opts)?;
    let export = write_decomposed_export_blend(db, p4k, placements_input(name, Vec::new(), containers(models)), opts, None, None, None, None)?;
    let scene = package_scene_path(name, opts);
    let blend = scene.strip_suffix(".json").map(|path| format!("{path}.blend")).expect("the scene record is a JSON file");
    let file = export.files.iter().find(|file| file.relative_path == blend).ok_or_else(|| Error::Other(format!("the export of {name} has no {blend}")))?;
    let models = objects_of(&file.bytes, models)?;
    Ok((export, ModelLibrary { blend, models }))
}

/// One container at the origin for each model.
fn containers(models: &[ObjectModel]) -> LoadedInteriors {
    let origin = Mat4::IDENTITY.to_cols_array_2d();
    let container = |(index, model): (usize, &ObjectModel)| InteriorContainerData {
        name: stem(model).to_owned(),
        parent_entity_name: None,
        parent_node_name: None,
        container_transform: origin,
        placements: vec![InteriorPlacement {
            mesh_index: index, transform: origin, palette: None, ui_bindings: Vec::new(), identity: PlacementIdentity::default(),
        }],
        lights: Vec::new(),
        environment_probes: Vec::new(),
        fog_volumes: Vec::new(),
        room_volumes: Vec::new(),
        projectors: Vec::new(),
        projector_refusals: Vec::new(),
        palette: None,
        proximity_sensors: Vec::new(),
    };
    let entry = |model: &ObjectModel| InteriorCgfEntry {
        animation_controller: None, cgf_path: model.geometry.clone(), material_path: model.material.clone(), name: stem(model).to_owned(),
    };
    LoadedInteriors { unique_cgfs: models.iter().map(entry).collect(), containers: models.iter().enumerate().map(container).collect() }
}

/// The file name of the geometry with no folder and no extension.
fn stem(model: &ObjectModel) -> &str {
    let file = model.geometry.rsplit(['/', '\\']).next().unwrap_or(&model.geometry);
    file.rsplit_once('.').map_or(file, |(stem, _)| stem)
}

/// The mesh objects below the container of each model in the `blend`.
fn objects_of(blend: &[u8], models: &[ObjectModel]) -> Result<Vec<Vec<String>>, Error> {
    let file = BlendFile::parse(blend).map_err(|error| Error::Other(format!("the file of the models: {error}")))?;
    let (kind, parent) = (layout("Object").offset("type"), layout("Object").offset("parent"));
    let names: Vec<String> = models.iter().enumerate().map(|(index, model)| interior_parent_empty_name(stem(model), None, Some(index))).collect();
    let numbers: HashMap<&str, usize> = names.iter().enumerate().map(|(index, name)| (&**name, index)).collect();
    let mut found = vec![Vec::new(); models.len()];
    for object in file.ids(b"OB").filter(|object| object.data[kind] == MESH_OBJECT) {
        let above = std::iter::successors(Some(object), |object| file.block(ptr_at(object.data, parent)));
        // A chain of parents has no loop in a file that Blender can evaluate. The limit stops at a broken one.
        if let Some(model) = above.take(file.ids(b"OB").count()).find_map(|object| numbers.get(object.id_name())) {
            found[*model].push(object.id_name().to_owned());
        }
    }
    if let Some(empty) = found.iter().position(Vec::is_empty) {
        return Err(Error::Other(format!("the model {} gives no mesh", models[empty].geometry)));
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use starbreaker_blend::{BLEND_MAGIC, PtrAlloc};
    use starbreaker_nodes::{SceneObject, Shows};

    fn model(geometry: &str) -> ObjectModel {
        ObjectModel { geometry: geometry.into(), material: None }
    }

    #[test]
    fn a_model_has_the_mesh_objects_below_its_container() {
        let (mut ptrs, mut out) = (PtrAlloc::new(0x1000), BLEND_MAGIC.to_vec());
        let mut object = |name: &str, shows: Shows, parent: u64| {
            SceneObject {
                name, shows, parent, location: [0.0; 3], rotation: [0.0; 3], scale: [1.0; 3], turns_with: 0, hidden_from: 0, wire: false,
                properties: Vec::new(),
            }
            .write(&mut ptrs, &mut out)
        };
        let mesh = Shows::Mesh { ptr: 0x10, slots: &[] };
        // The same file name in two folders: the number of the container tells them apart.
        let [first, second] = ["interior_rock_000", "interior_rock_001"].map(|name| object(name, Shows::Axes, 0));
        let anchor = object("anchor", Shows::Axes, second);
        object("rock", mesh, first);
        object("rock_001", mesh, anchor);
        object("rock_part", mesh, anchor);
        object("other", mesh, 0);
        let models = [model("Objects/a/rock.cgf"), model("Objects\\b\\rock.cgf")];
        assert_eq!(objects_of(&out, &models).unwrap(), [vec!["rock"], vec!["rock_001", "rock_part"]]);

        let error = objects_of(&out, &[model("rock.cgf"), model("rock.cgf"), model("tree.cgf")]).unwrap_err().to_string();
        assert!(error.contains("tree.cgf"), "{error}");
    }
}
