//! The UI that the game draws into the screens of an object: [`ObjectUis::of`].
//!
//! The port of `_ui_binding_for_object` and `_object_can_show_ui` in the add-on's
//! `importer/orchestration.py`. [`MaterialUi::new`] says what of it changes the look of one
//! record, and is a part of the key of a finished material. [`is_pilot_view_only`] says which
//! objects Game match hides, and [`is_off`] which screens the game shows only after a start.
//! [`has_mark_of_same_mesh`] says when only the add-on can tell.

use std::collections::HashSet;

use serde_json::{Map, Value};

use super::material_template::template;
use super::LinkedMeshInstance;
use crate::shader_graph::missing_data::UI_SIDECAR_FIELD;

/// The mark of an object that Game match hides from the render (`PROP_UI_PILOT_VIEW_ONLY` in the
/// add-on).
pub(super) const PILOT_VIEW_PROPERTY: &str = "starbreaker_ui_pilot_view_only";
/// The mark of an object whose screen is off until the ship starts (`PROP_UI_DEFAULT_STATE_IS_OFF`).
pub(super) const OFF_PROPERTY: &str = "starbreaker_ui_default_state_is_off";
/// `PILOT_VIEW_OWNER_TAGS` in the add-on's `constants.py`: the engine shows a UI with this owner
/// tag only from the pilot's seat.
const PILOT_VIEW_OWNER_TAG: &str = "Vehicle";

/// The UI of one object.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum ObjectUi<'a> {
    /// No UI draws into the object.
    None,
    /// A UI does. The image is its picture, relative to the export root, if the export has one.
    Own(Option<&'a str>),
    /// Only a child of the scene with the same mesh has a UI. The add-on looks for the one that
    /// belongs to this object in the scene (`_manifest_ui_bindings_for_object`).
    OfSameMesh,
}

/// The objects whose UI can belong to another object with the same mesh. An interior placement is
/// none of them (`_manifest_ui_binding_records`): the game gives each its own UI or no UI.
pub(super) struct ObjectUis<'a> {
    /// The mesh and the sidecar of each.
    with_ui: HashSet<(&'a str, &'a str)>,
}

impl<'a> ObjectUis<'a> {
    pub(super) fn new(instances: &'a [LinkedMeshInstance]) -> Self {
        Self::with(instances, |_| true)
    }

    /// Only the children with a binding that `is_wanted`.
    fn with(instances: &'a [LinkedMeshInstance], is_wanted: fn(&Value) -> bool) -> Self {
        let with_ui = instances.iter().filter(|instance| !instance.is_interior && instance.ui_bindings.iter().any(is_wanted));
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

/// The picture of the binding that belongs to the object.
fn picture(instance: &LinkedMeshInstance) -> Option<&str> {
    filled(binding(instance)?, "generated_image_path")
}

pub(super) fn has_pilot_view_owner<'t>(mut tags: impl Iterator<Item = &'t str>) -> bool {
    tags.any(|tag| tag == PILOT_VIEW_OWNER_TAG)
}

/// The UI of the object shows only from the pilot's seat. The add-on marks an object with
/// [`ObjectUi::OfSameMesh`], and it gives an object with no sidecar no mark.
pub(super) fn is_pilot_view_only(instance: &LinkedMeshInstance) -> bool {
    instance.material_sidecar.is_some() && binding(instance).is_some_and(is_of_pilot)
}

fn is_of_pilot(binding: &Value) -> bool {
    let tags = binding.get("owner_visibility_tags").and_then(Value::as_array);
    has_pilot_view_owner(tags.into_iter().flatten().filter_map(Value::as_str))
}

/// The UI of the object is off in the state of the export. The same limits as for [`is_pilot_view_only`].
pub(super) fn is_off(instance: &LinkedMeshInstance) -> bool {
    instance.material_sidecar.is_some() && binding(instance).is_some_and(is_binding_off)
}

fn is_binding_off(binding: &Value) -> bool {
    binding.get("default_state_is_off") == Some(&Value::Bool(true))
}

/// An object with no UI of its own can get one of the two marks from the UI of a child with the same mesh
/// ([`ObjectUi::OfSameMesh`]). Only the add-on finds that UI, so it must visit the objects.
pub(super) fn has_mark_of_same_mesh(instances: &[LinkedMeshInstance]) -> bool {
    let marked = ObjectUis::with(instances, |binding| is_of_pilot(binding) || is_binding_off(binding));
    instances.iter().any(|instance| instance.material_sidecar.is_some() && marked.of(instance) == ObjectUi::OfSameMesh)
}

fn filled<'a>(binding: &'a Value, field: &str) -> Option<&'a str> {
    binding.get(field).and_then(Value::as_str).filter(|text| !text.is_empty())
}

/// The binding with a picture that belongs to the object: the one for a helper with the name
/// of the object, its parent or an ancestor, else the first one for no helper, else the only one.
fn binding(instance: &LinkedMeshInstance) -> Option<&Value> {
    let is_source = |helper: &str| {
        helper == instance.source_object_name
            || instance.source_parent_name.as_deref() == Some(helper)
            || instance.source_ancestors.iter().any(|ancestor| ancestor.name == helper)
    };
    let (mut for_no_helper, mut for_helpers) = (None, Vec::new());
    for binding in &instance.ui_bindings {
        if filled(binding, "generated_image_path").is_none() {
            continue;
        }
        match filled(binding, "helper_name") {
            Some(helper) if is_source(helper) => return Some(binding),
            Some(_) => for_helpers.push(binding),
            None => for_no_helper = for_no_helper.or(Some(binding)),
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
        let is_screen = template(record).is_some_and(|template| template.is_screen);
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
    fn only_the_ui_of_the_pilot_is_marked() {
        let own = |tags: Value| {
            let hud = json!({"helper_name": "Screen_L", "generated_image_path": "a", "owner_visibility_tags": tags});
            let other = json!({"helper_name": "Screen_R", "generated_image_path": "b", "owner_visibility_tags": ["Vehicle"]});
            LinkedMeshInstance { ui_bindings: vec![other, hud], material_sidecar: Some("own".into()), ..with_ui(&[]) }
        };
        assert!(is_pilot_view_only(&own(json!(["Seat", "Vehicle"]))));
        assert!(!is_pilot_view_only(&own(json!(["Seat"]))), "the UI of another helper is not of this object");
        assert!(!is_pilot_view_only(&own(Value::Null)));
        assert!(!is_pilot_view_only(&LinkedMeshInstance { material_sidecar: None, ..own(json!(["Vehicle"])) }));
    }

    #[test]
    fn a_screen_that_is_off_is_marked() {
        let own = |is_off: Value| {
            let hud = json!({"helper_name": "Screen_L", "generated_image_path": "a", "default_state_is_off": is_off});
            let other = json!({"helper_name": "Screen_R", "generated_image_path": "b", "default_state_is_off": true});
            LinkedMeshInstance { ui_bindings: vec![other, hud], material_sidecar: Some("own".into()), ..with_ui(&[]) }
        };
        assert!(is_off(&own(json!(true))));
        assert!(!is_off(&own(json!(false))), "the UI of another helper is not of this object");
        assert!(!is_off(&own(Value::Null)));
        assert!(!is_off(&LinkedMeshInstance { material_sidecar: None, ..own(json!(true)) }));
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

    /// `_manifest_ui_binding_records` reads only the children of the scene.
    #[test]
    fn the_ui_of_an_interior_placement_belongs_to_no_other_object() {
        let placed = |bindings: &[(Option<&str>, &str)]| {
            let mut instance = LinkedMeshInstance { is_interior: true, material_sidecar: Some("own".into()), ..with_ui(bindings) };
            instance.ui_bindings.iter_mut().for_each(|binding| binding["default_state_is_off"] = json!(true));
            instance
        };
        for (first, second) in [("a", "a"), ("a", "b")] {
            let instances = [placed(&[(None, first)]), placed(&[(None, second)]), placed(&[])];
            let uis = ObjectUis::new(&instances);
            assert_eq!(uis.of(&instances[1]), ObjectUi::Own(Some(second)));
            assert_eq!(uis.of(&instances[2]), ObjectUi::None, "{first} {second}");
            assert!(!has_mark_of_same_mesh(&instances), "{first} {second}");
        }
        let child = LinkedMeshInstance { is_interior: false, ..placed(&[(None, "a")]) };
        assert!(has_mark_of_same_mesh(&[child, placed(&[])]), "a placement can have the UI of a child");
    }
}
