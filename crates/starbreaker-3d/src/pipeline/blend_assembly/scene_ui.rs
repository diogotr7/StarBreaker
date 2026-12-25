//! The UI that the game draws into the screens of an object: [`ObjectUis::of`].
//!
//! The port of `_ui_binding_for_object` and `_object_can_show_ui` in the add-on's
//! `importer/orchestration.py`. [`MaterialUi::new`] says what of it changes the look of one
//! record, and is a part of the key of a finished material.

use std::collections::HashSet;

use serde_json::{Map, Value};

use super::material_template::template;
use super::LinkedMeshInstance;
use crate::shader_graph::missing_data::UI_SIDECAR_FIELD;

/// The UI of one object.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum ObjectUi<'a> {
    /// No UI draws into the object.
    None,
    /// A UI does. The image is its picture, relative to the export root, if the export has one.
    Own(Option<&'a str>),
    /// Only another object with the same mesh has a UI. The add-on looks for the one that
    /// belongs to this object in the scene (`_manifest_ui_bindings_for_object`).
    OfSameMesh,
}

/// The objects of the scene that have a UI.
pub(super) struct ObjectUis<'a> {
    /// The mesh and the sidecar of each.
    with_ui: HashSet<(&'a str, &'a str)>,
}

impl<'a> ObjectUis<'a> {
    pub(super) fn new(instances: &'a [LinkedMeshInstance]) -> Self {
        let with_ui = instances.iter().filter(|instance| !instance.ui_bindings.is_empty());
        Self { with_ui: with_ui.map(|instance| (&*instance.mesh_asset, sidecar(instance))).collect() }
    }

    pub(super) fn of(&self, instance: &'a LinkedMeshInstance) -> ObjectUi<'a> {
        if !instance.ui_bindings.is_empty() {
            return ObjectUi::Own(picture(instance));
        }
        let same_mesh = [sidecar(instance), ""].into_iter().any(|sidecar| self.with_ui.contains(&(&*instance.mesh_asset, sidecar)));
        if same_mesh { ObjectUi::OfSameMesh } else { ObjectUi::None }
    }
}

fn sidecar(instance: &LinkedMeshInstance) -> &str {
    instance.material_sidecar.as_deref().unwrap_or_default()
}

/// The picture of the binding that belongs to the object: the one for a helper with the name
/// of the object, its parent or an ancestor, else the first one for no helper, else the only one.
fn picture(instance: &LinkedMeshInstance) -> Option<&str> {
    let is_source = |helper: &str| {
        helper == instance.source_object_name
            || instance.source_parent_name.as_deref() == Some(helper)
            || instance.source_ancestors.iter().any(|ancestor| ancestor.name == helper)
    };
    let (mut for_no_helper, mut for_helpers) = (None, Vec::new());
    for binding in &instance.ui_bindings {
        let text = |field: &str| binding.get(field).and_then(Value::as_str).filter(|text| !text.is_empty());
        let Some(image) = text("generated_image_path") else { continue };
        match text("helper_name") {
            Some(helper) if is_source(helper) => return Some(image),
            Some(_) => for_helpers.push(image),
            None => for_no_helper = for_no_helper.or(Some(image)),
        }
    }
    for_no_helper.or(if let [only] = for_helpers[..] { Some(only) } else { None })
}

/// What the UI of an object changes in the material of one record. All fields are empty for a
/// record that looks the same on each object.
#[derive(Debug, Default, Clone, PartialEq, Eq, Hash)]
pub(super) struct MaterialUi {
    /// The picture on a screen, relative to the export root.
    pub picture: Option<String>,
    /// The game sets a value of this screen at run time, so the export does not have it.
    pub has_missing_data: bool,
    /// The add-on must find the UI ([`ObjectUi::OfSameMesh`]).
    pub is_of_same_mesh: bool,
}

impl MaterialUi {
    pub(super) fn new(record: &Map<String, Value>, ui: ObjectUi) -> Self {
        let is_screen = template(record).is_ok_and(|template| template.is_some_and(|template| template.is_screen));
        let has_missing_data = missing_with_ui(record).is_some();
        match ui {
            ObjectUi::None => Self::default(),
            ObjectUi::Own(picture) => {
                Self { picture: picture.filter(|_| is_screen).map(str::to_string), has_missing_data, is_of_same_mesh: false }
            }
            ObjectUi::OfSameMesh => Self { is_of_same_mesh: is_screen || has_missing_data, ..Self::default() },
        }
    }
}

/// The missing data that the record has only on an object with a UI.
pub(super) fn missing_with_ui(record: &Map<String, Value>) -> Option<&Value> {
    record.get("shader_graph")?.get(UI_SIDECAR_FIELD).filter(|missing| missing.is_object())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::tests_custom_normals::scene_instance;
    use super::*;

    fn with_ui(bindings: &[(Option<&str>, &str)]) -> LinkedMeshInstance {
        let binding = |(helper, image): &(Option<&str>, &str)| json!({"helper_name": helper, "generated_image_path": image});
        LinkedMeshInstance { ui_bindings: bindings.iter().map(binding).collect(), source_parent_name: Some("Screen_L".into()), ..scene_instance() }
    }

    /// The cases of `_ui_binding_for_object`.
    #[test]
    fn an_object_shows_the_picture_of_its_own_helper() {
        for (bindings, wanted) in [
            (vec![(None, "a"), (Some("Screen_L"), "b")], Some("b")),
            (vec![(Some("Screen_R"), "a"), (None, "b"), (None, "c")], Some("b")),
            (vec![(Some("$slot_screen"), "a")], Some("a")),
            (vec![(Some("Screen_R"), "a"), (Some("Screen_M"), "b")], None),
            (vec![(None, "")], None),
        ] {
            assert_eq!(picture(&with_ui(&bindings)), wanted, "{bindings:?}");
        }
    }

    #[test]
    fn an_object_with_the_mesh_of_a_ui_object_is_left_to_the_add_on() {
        let other_sidecar = LinkedMeshInstance { material_sidecar: Some("other".into()), ..scene_instance() };
        let instances = [with_ui(&[(None, "a")]), scene_instance(), other_sidecar.clone()];
        let uis = ObjectUis::new(&instances);
        assert_eq!(uis.of(&instances[0]), ObjectUi::Own(Some("a")));
        assert_eq!(uis.of(&instances[1]), ObjectUi::OfSameMesh);
        // A UI object with no sidecar counts for each sidecar.
        assert_eq!(uis.of(&instances[2]), ObjectUi::OfSameMesh);
        let own_sidecar = LinkedMeshInstance { material_sidecar: Some("own".into()), ..with_ui(&[(None, "a")]) };
        assert_eq!(ObjectUis::new(&[own_sidecar]).of(&other_sidecar), ObjectUi::None);
    }
}
