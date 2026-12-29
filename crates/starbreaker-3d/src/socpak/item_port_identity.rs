//! Match static local descriptor ports to already-authored interior entities.
//! A descriptor's interactionOffset describes the interaction point, not a
//! second geometry placement when the .soc already contains that exact entity.
use std::collections::HashMap;

use crate::types::InteriorMesh;

/// Remove the descriptor's numbered Port prefix and setup qualifier, but
/// preserve any instance suffix (unlike class-name normalization).
pub(super) fn instance_name(port_name: &str) -> Option<&str> {
    let candidate = if let Some(rest) = port_name.strip_prefix("Port") {
        let digit_count = rest.chars().take_while(|ch| ch.is_ascii_digit()).count();
        if digit_count > 0 && rest.get(digit_count..digit_count + 1) == Some("_") {
            &rest[digit_count + 1..]
        } else {
            port_name
        }
    } else {
        port_name
    };
    let name = candidate.split('[').next()?.trim();
    (!name.is_empty()).then_some(name)
}

/// Skip a synthetic local static Noattach placement only when the container
/// uniquely contains an identified .soc entity with exactly that instance and
/// class. A same-class sibling, linked parent port, attachable or ambiguous
/// record is not proof of duplication and retains its existing behavior.
pub(super) fn is_authored_static_reference(
    attrs: &HashMap<&str, &str>,
    authored: &[InteriorMesh],
) -> bool {
    if attrs.get("type").copied() != Some("Noattach")
        || attrs.get("flags").copied() != Some("static")
        || attrs.get("resourceLinkToParent").copied() != Some("0")
    {
        return false;
    }
    let Some(port_name) = attrs.get("name").copied() else {
        return false;
    };
    let Some(instance) = instance_name(port_name) else {
        return false;
    };
    let Some(class) = super::normalize_item_port_entity_name(port_name) else {
        return false;
    };
    let mut matches = authored.iter().filter(|mesh| {
        mesh.entity.entity_id.is_some()
            && mesh.entity_class_guid.is_some()
            && mesh.entity.authored_name.as_deref().is_some_and(|name| name == instance)
            && mesh.entity.authored_class.as_deref().is_some_and(|name| name == class)
    });
    matches.next().is_some() && matches.next().is_none()
}
