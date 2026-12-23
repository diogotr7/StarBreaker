//! Vehicle XML parsing, landing gear queries, and invisible-port extraction.
//!
//! `is_hull_gear` recognises authored collision-only landing controllers.
//! `query_vehicle_length` gives the longest side of the authored bounding box.
//! `load_invisible_ports` reads the
//! vehicle XML override to find ports that should be hidden in the scene.
//! `load_vehicle_xml_parts` parses the vehicle XML into a flat list of `VehicleXmlPart`
//! structs, each describing a named geometry attachment with transform and flags.

use starbreaker_datacore::database::Database;
use starbreaker_datacore::types::Record;
use starbreaker_p4k::MappedP4k;

use super::datacore_path_to_p4k;


/// Recognise an authored collision-only CGA used to drive hull gear.
pub(crate) fn is_hull_gear(p4k: &MappedP4k, path: &str) -> bool {
    let archive_path = datacore_path_to_p4k(path);
    if !archive_path.to_ascii_lowercase().ends_with(".cga")
        || p4k.entry_case_insensitive(&format!("{archive_path}m")).is_some()
    {
        return false;
    }
    let (nmc, materials) = super::entity_export::load_nmc_and_material(p4k, path, "");
    // Require readable metadata and a material set authored entirely as
    // NoDraw. An absent render stream alone is a broken external assembly.
    nmc.is_some_and(|nmc| !nmc.nodes.is_empty())
        && materials.is_some_and(|set| {
            !set.materials.is_empty() && set.materials.iter().all(|material| material.is_nodraw)
        })
}

/// The longest side of the vehicle in metres, from its authored
/// `maxBoundingBoxSize`. `None` when the record is no vehicle or the box is
/// unset (all zero).
pub(crate) fn query_vehicle_length(db: &Database, record: &Record) -> Option<f32> {
    ["x", "y", "z"]
        .iter()
        .filter_map(|axis| {
            let path = format!("Components[VehicleComponentParams].maxBoundingBoxSize.{axis}");
            let compiled = db.compile_path::<f32>(record.struct_id(), &path).ok()?;
            db.query_single::<f32>(&compiled, record).ok().flatten()
        })
        .reduce(f32::max)
        .filter(|&length| length > 0.0)
}

/// Resolve and parse the .mtl material file for a mesh.
// ── Vehicle XML invisible-port extraction ────────────────────────────────────

/// Load the vehicle implementation XML(s) and return the set of port names
/// whose `<ItemPort>` has `flags` containing "invisible".
///
/// Returns an empty set for non-vehicle entities (no `VehicleComponentParams`).
pub fn load_invisible_ports(
    db: &Database,
    p4k: &MappedP4k,
    record: &Record,
) -> std::collections::HashSet<String> {
    let mut invisible = std::collections::HashSet::new();

    super::vehicle_xml::visit_vehicle_xml(db, p4k, record, |xml, modification| {
        if modification {
            collect_invisible_ports_from_xml_override(xml, xml.root(), &mut invisible);
        } else {
            collect_invisible_ports_from_xml(xml, xml.root(), &mut invisible);
        }
    });

    if !invisible.is_empty() {
        log::info!("Vehicle XML: {} invisible ports", invisible.len());
        for p in &invisible {
            log::debug!("  invisible port: {p}");
        }
    }

    invisible
}

/// Walk a vehicle XML recursively collecting port names with `invisible` in flags.
fn collect_invisible_ports_from_xml(
    xml: &starbreaker_cryxml::CryXml,
    node: &starbreaker_cryxml::CryXmlNode,
    invisible: &mut std::collections::HashSet<String>,
) {
    let tag = xml.node_tag(node);

    if tag == "Part" {
        let part_name = xml
            .node_attributes(node)
            .find(|(k, _)| *k == "name")
            .map(|(_, v)| v)
            .unwrap_or("");

        // Check if this Part has an <ItemPort> child with invisible flags.
        for child in xml.node_children(node) {
            if xml.node_tag(child) == "ItemPort" {
                let flags = xml
                    .node_attributes(child)
                    .find(|(k, _)| *k == "flags")
                    .map(|(_, v)| v)
                    .unwrap_or("");
                if flags.split_whitespace().any(|f| f == "invisible") && !part_name.is_empty() {
                    invisible.insert(part_name.to_string());
                }
            }
        }
    }

    // Recurse into children.
    for child in xml.node_children(node) {
        collect_invisible_ports_from_xml(xml, child, invisible);
    }
}

/// Walk a modification XML, overriding the base invisible set.
/// If a port in the modification has `invisible`, add it. If it doesn't, remove it.
fn collect_invisible_ports_from_xml_override(
    xml: &starbreaker_cryxml::CryXml,
    node: &starbreaker_cryxml::CryXmlNode,
    invisible: &mut std::collections::HashSet<String>,
) {
    let tag = xml.node_tag(node);

    if tag == "Part" {
        let part_name = xml
            .node_attributes(node)
            .find(|(k, _)| *k == "name")
            .map(|(_, v)| v)
            .unwrap_or("");

        for child in xml.node_children(node) {
            if xml.node_tag(child) == "ItemPort" {
                let flags = xml
                    .node_attributes(child)
                    .find(|(k, _)| *k == "flags")
                    .map(|(_, v)| v)
                    .unwrap_or("");
                if !part_name.is_empty() {
                    if flags.split_whitespace().any(|f| f == "invisible") {
                        invisible.insert(part_name.to_string());
                    } else {
                        // Modification overrides base: port is NOT invisible.
                        invisible.remove(part_name);
                    }
                }
            }
        }
    }

    for child in xml.node_children(node) {
        collect_invisible_ports_from_xml_override(xml, child, invisible);
    }
}

// ── Vehicle XML Tread / Wheel part extraction ─────────────────────────────────

/// A geometry part extracted from a vehicle definition XML (treads, wheels).
/// These are ground-vehicle parts not represented in the DataCore loadout tree.
pub(crate) struct VehicleXmlPart {
    /// Part name (used as attachment point / bone name).
    pub name: String,
    /// Geometry file path (relative, DataCore-style).
    pub geometry_path: String,
    /// Material path from XML (may be empty).
    pub material_path: String,
    /// Optional XML sub-part geometry name (e.g. SubPartWheel geometryname="tyre").
    /// When present, this identifies which authored sub-part should align with
    /// the attachment helper.
    pub geometry_name: Option<String>,
    /// Child part names (for treads: the wheel part names attached to this tread).
    pub children: Vec<String>,
}

/// Extract Tread and SubPartWheel parts from a vehicle definition XML.
/// Returns a flat list of parts with parent-child relationships encoded in `children`.
pub fn load_vehicle_xml_parts(
    db: &Database,
    p4k: &MappedP4k,
    record: &Record,
) -> Vec<VehicleXmlPart> {
    let veh_def = db
        .compile_path::<String>(
            record.struct_id(),
            "Components[VehicleComponentParams].vehicleDefinition",
        )
        .ok()
        .and_then(|c| db.query_single::<String>(&c, record).ok().flatten());

    let veh_def = match veh_def {
        Some(ref s) if !s.is_empty() => s,
        _ => return Vec::new(),
    };

    let base_p4k = datacore_path_to_p4k(veh_def);
    let data = match p4k
        .entry_case_insensitive(&base_p4k)
        .and_then(|e| p4k.read(e).ok())
    {
        Some(d) => d,
        None => return Vec::new(),
    };

    let xml = match starbreaker_cryxml::from_bytes(&data) {
        Ok(x) => x,
        Err(_) => return Vec::new(),
    };

    let mut parts = Vec::new();
    collect_vehicle_parts(&xml, xml.root(), &mut parts);

    if !parts.is_empty() {
        log::info!("Vehicle XML: {} tread/wheel parts", parts.len());
        for p in &parts {
            log::debug!("  vehicle part: {} -> {} (children: {:?})", p.name, p.geometry_path, p.children);
        }
    }

    parts
}

/// Recursively walk vehicle XML collecting Tread and SubPartWheel parts.
fn collect_vehicle_parts(
    xml: &starbreaker_cryxml::CryXml,
    node: &starbreaker_cryxml::CryXmlNode,
    parts: &mut Vec<VehicleXmlPart>,
) {
    let tag = xml.node_tag(node);

    if tag == "Part" {
        let attrs: std::collections::HashMap<&str, &str> = xml.node_attributes(node).collect();
        let part_class = attrs.get("class").copied().unwrap_or("");
        let part_name = attrs.get("name").copied().unwrap_or("");

        if part_class == "Tread" {
            // Look for <Tread> child element
            for child in xml.node_children(node) {
                if xml.node_tag(child) != "Tread" {
                    continue;
                }
                let tread_attrs: std::collections::HashMap<&str, &str> =
                    xml.node_attributes(child).collect();
                let filename = tread_attrs.get("filename").copied().unwrap_or("");
                let material = tread_attrs.get("materialName").copied().unwrap_or("");

                // Collect wheel part names from <Wheels><Wheel partName="..."/></Wheels>
                let mut wheel_names = Vec::new();
                for tread_child in xml.node_children(child) {
                    if xml.node_tag(tread_child) == "Wheels" {
                        for wheel in xml.node_children(tread_child) {
                            if xml.node_tag(wheel) == "Wheel" {
                                if let Some((_, pn)) =
                                    xml.node_attributes(wheel).find(|(k, _)| *k == "partName")
                                {
                                    wheel_names.push(pn.to_string());
                                }
                            }
                        }
                    }
                }

                if !filename.is_empty() && !part_name.is_empty() {
                    parts.push(VehicleXmlPart {
                        name: part_name.to_string(),
                        geometry_path: filename.to_string(),
                        material_path: material.to_string(),
                        geometry_name: None,
                        children: wheel_names,
                    });
                }
            }
        } else if part_class == "SubPartWheel" {
            // Look for <SubPart> child element
            for child in xml.node_children(node) {
                if xml.node_tag(child) != "SubPart" {
                    continue;
                }
                if let Some((_, filename)) =
                    xml.node_attributes(child).find(|(k, _)| *k == "filename")
                {
                    if !filename.is_empty() && !part_name.is_empty() {
                        let geometry_name = xml
                            .node_attributes(child)
                            .find(|(k, _)| *k == "geometryname")
                            .map(|(_, value)| value.to_string())
                            .filter(|value| !value.is_empty());
                        parts.push(VehicleXmlPart {
                            name: part_name.to_string(),
                            geometry_path: filename.to_string(),
                            material_path: String::new(),
                            geometry_name,
                            children: Vec::new(),
                        });
                    }
                }
            }
        }
    }

    for child in xml.node_children(node) {
        collect_vehicle_parts(xml, child, parts);
    }
}

#[cfg(test)]
mod tests {
    use super::is_hull_gear;
    use crate::decomposed::texture_container_tests::fixture::archive_with_extra;
    use crate::decomposed_physics::tests::ivo;
    use starbreaker_chunks::known_types::ivo::MTL_NAME_IVO320;

    const GEAR: &str = "Objects/Test/gear.cga";
    const ALL_NODRAW: [&str; 2] = ["NoDraw", "NoDraw"];

    fn material_name_chunk() -> (u32, Vec<u8>) {
        let mut name = b"gear".to_vec();
        name.resize(128, 0);
        (MTL_NAME_IVO320, name)
    }

    /// An `NMC_Full` chunk with one root node.
    fn node_chunk() -> (u32, Vec<u8>) {
        let name = b"gear\0";
        let mut chunk = Vec::new();
        for v in [0i32, 1, 1, 0, 0, name.len() as i32, 0, 0] {
            chunk.extend(v.to_le_bytes());
        }
        let mut node = [0u8; 208];
        node[148..150].copy_from_slice(&u16::MAX.to_le_bytes());
        chunk.extend(node);
        chunk.extend([0u8; 32]);
        chunk.extend(name);
        (crate::nmc::NMC_FULL, chunk)
    }

    fn classify(metadata: Vec<u8>, shaders: [&str; 2], render_stream: bool) -> bool {
        let [a, b] = shaders;
        let materials = crate::test_xml::encode(&format!(
            r#"<Material><SubMaterials><Material Name="a" Shader="{a}"/><Material Name="b" Shader="{b}"/></SubMaterials></Material>"#
        ));
        let mut entries = vec![
            (r"Data\Objects\Test\gear.cga", metadata),
            (r"Data\Objects\Test\gear.mtl", materials),
        ];
        if render_stream {
            entries.push((r"Data\Objects\Test\gear.cgam", vec![0; 4]));
        }
        is_hull_gear(&archive_with_extra(entries).p4k, GEAR)
    }

    fn readable() -> Vec<u8> {
        ivo(&[material_name_chunk(), node_chunk()])
    }

    #[test]
    fn collision_only_cga_is_hull_gear() {
        assert!(classify(readable(), ALL_NODRAW, false));
    }

    #[test]
    fn one_visible_material_is_not_hull_gear() {
        assert!(!classify(readable(), ["NoDraw", "Illum"], false));
    }

    #[test]
    fn unreadable_metadata_is_not_hull_gear() {
        assert!(!classify(vec![0; 64], ALL_NODRAW, false));
        // The materials resolve here, so only the missing node table rejects it.
        assert!(!classify(ivo(&[material_name_chunk()]), ALL_NODRAW, false));
    }

    #[test]
    fn a_render_stream_is_not_hull_gear() {
        assert!(!classify(readable(), ALL_NODRAW, true));
    }
}
