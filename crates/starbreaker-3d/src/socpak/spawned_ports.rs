//! Item ports of an object container that a `.soc` entity is attached to.
//!
//! The container descriptor (`<container>.xml`) lists one `ItemPort` for each
//! tile-attached entity of the container's `.soc` files. The entity names its
//! port in `<TileAttachmentParams ItemPortName="…"/>`, and it carries the pose,
//! geometry and class; the port row repeats only its class name and position.
//!
//! - [`entity_item_port`] reads the port one entity names.
//! - [`entity_item_ports`] collects them for a whole entity document.

use std::collections::HashSet;

use starbreaker_cryxml::{CryXml, CryXmlNode};

/// `TileAttachmentParams@ItemPortName` of `entity`: the full port name.
pub(super) fn entity_item_port<'a>(xml: &CryXml<'a>, entity: &CryXmlNode) -> Option<&'a str> {
    xml.node_children(entity)
        .find(|node| xml.node_tag(node) == "TileAttachmentParams")
        .and_then(|node| xml.node_attributes(node).find(|(key, _)| *key == "ItemPortName"))
        .map(|(_, value)| value)
        .filter(|name| !name.is_empty())
}

/// The ports named by every `Entity` node of a `.soc` entity document.
pub(super) fn entity_item_ports(xml: &CryXml) -> HashSet<String> {
    let mut ports = HashSet::new();
    let mut stack = vec![xml.root()];
    while let Some(node) = stack.pop() {
        if xml.node_tag(node) == "Entity"
            && let Some(port) = entity_item_port(xml, node)
        {
            ports.insert(port.to_owned());
        }
        stack.extend(xml.node_children(node));
    }
    ports
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use std::collections::HashSet;

    // Names and numbers are synthetic.
    const DESCRIPTOR: &str = r#"<ObjectContainer><TileXmlEntry><TileItemPortEntries>
        <ItemPort name="Port1_Screen_A[layer]" interactionOffset="1,12,3" rotation="1,0,0,0" resourceLinkToParent="0"/>
        <ItemPort name="Port2_Screen_B[layer]" interactionOffset="4,15,6" rotation="1,0,0,0" resourceLinkToParent="0"/>
        <ItemPort name="Port3_Door_C[layer]" interactionOffset="7,18,9" rotation="1,0,0,0" resourceLinkToParent="1"/>
    </TileItemPortEntries></TileXmlEntry></ObjectContainer>"#;

    fn port_classes(spawned: &HashSet<String>) -> Vec<String> {
        extract_item_port_meshes_from_container_xml(
            DESCRIPTOR.as_bytes(),
            glam::Mat4::IDENTITY.to_cols_array_2d(),
            None,
            spawned,
        )
        .into_iter()
        .filter_map(|mesh| mesh.entity_class_name)
        .collect()
    }

    #[test]
    fn a_port_with_a_soc_entity_is_not_placed_again() {
        let soc = crate::test_xml::encode(
            r#"<Entities>
                <Entity Name="a"><TileAttachmentParams ItemPortName="Port1_Screen_A[layer]"/></Entity>
                <Entity Name="b"><TileAttachmentParams ItemPortName=""/></Entity>
            </Entities>"#,
        );
        let spawned = super::entity_item_ports(&starbreaker_cryxml::from_bytes(&soc).unwrap());
        assert_eq!(spawned, HashSet::from(["Port1_Screen_A[layer]".to_string()]));
        assert_eq!(port_classes(&HashSet::new()), ["Screen_A", "Screen_B", "Door_C"]);
        assert_eq!(port_classes(&spawned), ["Screen_B", "Door_C"]);
    }
}
