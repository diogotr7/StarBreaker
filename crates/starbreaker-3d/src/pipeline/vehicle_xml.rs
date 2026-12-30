//! Shared tolerant vehicle XML loading: visit base and modification definitions.
//! Each source is visited with the inline changes of the active modification applied.
//! Missing or malformed optional sources are diagnosed without blocking export.
use std::collections::HashMap;
use starbreaker_cryxml::{CryXml, CryXmlNode};
use starbreaker_datacore::loadout::{
    EntityIndex, LoadoutTree, resolve_loadout_with_vehicle_port_flags,
};
use starbreaker_datacore::{Database, types::Record};
use starbreaker_p4k::MappedP4k;

/// Resolve an entity loadout with the parent vehicle's XML port flags.
/// Nested attachments can use the assembly selector with their DataCore flags.
/// A geometry variant with no file in the archive does not replace the default mesh.
pub fn resolve_archive_loadout(
    db: &Database,
    p4k: &MappedP4k,
    idx: &EntityIndex,
    record: &Record,
) -> LoadoutTree {
    let mut vehicle_flags = HashMap::new();
    resolve_loadout_with_vehicle_port_flags(idx, record, |parent, port, datacore_flags| {
        let flags = vehicle_flags.entry(parent.id).or_insert_with(|| {
            let mut flags = HashMap::new();
            visit_vehicle_xml(db, p4k, parent, |xml, _| {
                collect_port_flags(xml, xml.root(), &mut flags);
            })
            .then_some(flags)
        });
        match flags {
            Some(flags) => (true, flags.get(port).cloned()),
            None => (false, datacore_flags.map(str::to_owned)),
        }
    }, &|geometry| {
        // The same two files the mesh loader looks for: the asset or its companion.
        let path = super::datacore_path_to_p4k(geometry);
        p4k.entry_case_insensitive(&path).is_some()
            || p4k.entry_case_insensitive(&format!("{path}m")).is_some()
    })
}

fn collect_port_flags(xml: &CryXml, node: &CryXmlNode, flags: &mut HashMap<String, String>) {
    if xml.node_tag(node) == "Part"
        && let Some((_, name)) = xml.node_attributes(node).find(|(key, _)| *key == "name")
        && let Some(item_port) = xml.node_children(node).find(|child| xml.node_tag(child) == "ItemPort")
        && let Some((_, value)) = xml.node_attributes(item_port).find(|(key, _)| *key == "flags")
    {
        flags.insert(name.to_ascii_lowercase(), value.to_owned());
    }
    for child in xml.node_children(node) {
        collect_port_flags(xml, child, flags);
    }
}

/// The ports under `node` that take a paint item: lower-case port name -> its authored
/// `requiredTags`. A later XML replaces the port of an earlier one.
pub(super) fn collect_paint_ports(xml: &CryXml, node: &CryXmlNode, ports: &mut HashMap<String, String>) {
    let attribute = |node, name: &str| xml.node_attributes(node).find(|(key, _)| *key == name).map(|(_, value)| value);
    if xml.node_tag(node) == "Part"
        && let Some(name) = attribute(node, "name")
        && let Some(port) = xml.node_children(node).find(|child| xml.node_tag(child) == "ItemPort")
        && xml
            .node_children(port)
            .filter(|child| xml.node_tag(child) == "Types")
            .flat_map(|types| xml.node_children(types))
            .any(|accepted| attribute(accepted, "type") == Some("Paints"))
    {
        ports.insert(name.to_ascii_lowercase(), attribute(port, "requiredTags").unwrap_or("").to_owned());
    }
    for child in xml.node_children(node) {
        collect_paint_ports(xml, child, ports);
    }
}

/// Visit base then modification XML. Missing optional vehicle data must not
/// prevent geometry or light export; each failed source is diagnosed separately.
/// Returns true when the record declares a vehicle definition.
pub(super) fn visit_vehicle_xml(
    db: &Database,
    p4k: &MappedP4k,
    record: &Record,
    mut visit: impl FnMut(&CryXml, bool),
) -> bool {
    let query = |field: &str| {
        let path = match db.compile_path::<String>(
            record.struct_id(),
            &format!("Components[VehicleComponentParams].{field}"),
        ) {
            Ok(path) => path,
            Err(error) => {
                log::warn!("Vehicle XML query {field}: {error}");
                return None;
            }
        };
        match db.query_single::<String>(&path, record) {
            Ok(value) => value,
            Err(error) => {
                log::warn!("Vehicle XML query {field}: {error}");
                None
            }
        }
    };
    let Some(base) = query("vehicleDefinition") else {
        return false;
    };
    if base.is_empty() {
        return true;
    }
    let mut paths = vec![base.clone()];
    let modification = query("modification").filter(|value| !value.is_empty());
    if let Some(modification) = &modification {
        let normalized = base.replace('\\', "/");
        if let Some((dir, filename)) = normalized.rsplit_once('/') {
            let stem = filename.rsplit_once('.').map_or(filename, |(stem, _)| stem);
            paths.push(format!("{dir}/Modifications/{stem}_{modification}.xml"));
        }
    }
    let mut changes = InlineChanges::new();
    for (index, path) in paths.iter().enumerate() {
        let path = super::datacore_path_to_p4k(path);
        visit_xml_source(
            &path,
            || {
                p4k.entry_case_insensitive(&path)
                    .ok_or_else(|| "archive entry missing".to_owned())
                    .and_then(|entry| p4k.read(entry).map_err(|e| e.to_string()))
            },
            |xml| {
                if index == 0
                    && let Some(modification) = &modification
                {
                    changes = inline_changes(xml, modification);
                }
                visit_changed(xml, &changes, |xml| visit(xml, index != 0));
            },
        );
    }
    true
}

/// Node `id` -> the attributes a modification sets on it, in authored order.
type InlineChanges = HashMap<String, Vec<(String, String)>>;

/// The changes that `modification` makes inside the base XML itself:
/// `<Modifications><Modification name><Elems><Elem idRef name value/>`.
fn inline_changes(xml: &CryXml, modification: &str) -> InlineChanges {
    let attribute = |node, name: &str| {
        xml.node_attributes(node).find(|(key, _)| *key == name).map(|(_, value)| value)
    };
    let mut changes = InlineChanges::new();
    let elems = xml
        .node_children(xml.root())
        .filter(|node| xml.node_tag(node) == "Modifications")
        .flat_map(|node| xml.node_children(node))
        .filter(|node| {
            xml.node_tag(node) == "Modification"
                && attribute(node, "name").is_some_and(|name| name.eq_ignore_ascii_case(modification))
        })
        .flat_map(|node| xml.node_children(node))
        .filter(|node| xml.node_tag(node) == "Elems")
        .flat_map(|node| xml.node_children(node));
    for elem in elems.filter(|node| xml.node_tag(node) == "Elem") {
        if let (Some(id), Some(name), Some(value)) =
            (attribute(elem, "idRef"), attribute(elem, "name"), attribute(elem, "value"))
        {
            changes.entry(id.to_owned()).or_default().push((name.to_owned(), value.to_owned()));
        }
    }
    changes
}

/// Visit `xml` with `changes` set on the nodes whose `id` they name.
fn visit_changed(xml: &CryXml, changes: &InlineChanges, visit: impl FnOnce(&CryXml)) {
    if changes.is_empty() {
        return visit(xml);
    }
    let changed = xml.with_attributes(|node| {
        xml.node_attributes(node)
            .find(|(key, _)| *key == "id")
            .and_then(|(_, id)| changes.get(id))
            .map(|set| set.iter().map(|(name, value)| (name.as_str(), value.as_str())).collect())
            .unwrap_or_default()
    });
    let visited = changed.and_then(|bytes| {
        visit(&starbreaker_cryxml::from_bytes(&bytes)?);
        Ok(())
    });
    if let Err(error) = visited {
        log::warn!("Vehicle XML: inline modification: {error}");
    }
}

fn visit_xml_source(
    path: &str,
    read: impl FnOnce() -> Result<Vec<u8>, String>,
    visit: impl FnOnce(&CryXml),
) {
    let result = read().and_then(|bytes| {
        let xml = starbreaker_cryxml::from_bytes(&bytes).map_err(|e| e.to_string())?;
        visit(&xml);
        Ok(())
    });
    if let Err(error) = result {
        log::warn!("Vehicle XML {path}: {error}; continuing without this source");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn port_flags_merge_base_and_modification_by_port_name() {
        let mut flags = HashMap::new();
        for source in [
            r#"<Vehicle><Parts><Part name="Engine"><ItemPort flags="right"/></Part>
                  <Part name="Control"><ItemPort flags="left"/></Part></Parts></Vehicle>"#,
            r#"<Vehicle><Parts><Part name="ENGINE"><ItemPort flags=""/></Part>
                  <Part name="Control"><ItemPort minSize="1"/></Part></Parts></Vehicle>"#,
        ] {
            let bytes = crate::test_xml::encode(source);
            let xml = starbreaker_cryxml::from_bytes(&bytes).unwrap();
            collect_port_flags(&xml, xml.root(), &mut flags);
        }
        assert_eq!(flags, HashMap::from([
            ("engine".into(), String::new()),
            ("control".into(), "left".into()),
        ]));
    }

    #[test]
    fn missing_or_invalid_base_does_not_prevent_valid_modification() {
        let mut visited = 0;
        for source in [
            Err("missing".into()),
            Ok(vec![0]),
            Ok(crate::test_xml::encode("<Vehicle/>")),
        ] {
            visit_xml_source("synthetic.xml", || source, |_| visited += 1);
        }
        assert_eq!(visited, 1);
    }

    #[test]
    fn inline_modification_lines_change_only_the_active_version() {
        let bytes = crate::test_xml::encode(
            r#"<Vehicle><Parts>
                <Part name="Turret" skipPart="1" id="part"><ItemPort flags="invisible" id="port"/></Part>
                <Part name="Other"><ItemPort flags="invisible"/></Part>
              </Parts>
              <Modifications>
                <Modification name="Armed" patchFile=""><Elems>
                  <Elem idRef="port" name="flags" value="uneditable"/>
                  <Elem idRef="port" name="portTags" value="Armed_Mount"/>
                </Elems></Modification>
                <Modification name="Plain"><Elems>
                  <Elem idRef="port" name="flags" value="left"/>
                </Elems></Modification>
              </Modifications></Vehicle>"#,
        );
        let xml = starbreaker_cryxml::from_bytes(&bytes).unwrap();
        let flags = |modification| {
            let mut flags = HashMap::new();
            visit_changed(&xml, &inline_changes(&xml, modification), |xml| {
                collect_port_flags(xml, xml.root(), &mut flags);
                assert_eq!(xml.to_string().contains(r#"portTags="Armed_Mount""#), modification == "Armed");
            });
            assert_eq!(flags["other"], "invisible");
            flags["turret"].clone()
        };
        assert_eq!(flags("Armed"), "uneditable");
        assert_eq!(flags("Plain"), "left");
        assert_eq!(flags("Unknown"), "invisible");
    }
}
