//! Reads made-up star systems from a small archive and a small DataCore file. No game data.

use serde_json::Value;
use starbreaker_chunks::known_types::crch;
use starbreaker_common::CigGuid;
use starbreaker_datacore::database::Database;
use starbreaker_datacore::dcb_builder::DcbBuilder;
use starbreaker_datacore::enums::DataType;
use starbreaker_datacore::types::{DataMapping, EnumDefinition, PropertyDefinition, Record, StringId2, StructDefinition};
use zerocopy::IntoBytes;

use super::tests::{Archive, SURFACE, ale, archive, body_json, zip};
use super::*;

pub(super) fn guid(number: u8) -> CigGuid {
    CigGuid::from_bytes([number; 16])
}

/// `StarMapObject` records: GUID number, record name, name key, `navIcon`.
pub(super) fn star_map(records: &[(u8, &str, &str, &str)]) -> Vec<u8> {
    let mut dcb = DcbBuilder::new();
    let file_name_offset = dcb.add_string1("star_map.xml");
    let name_offset = dcb.add_string2("StarMapObject");
    dcb.struct_defs.push(StructDefinition { name_offset, parent_type_index: -1, attribute_count: 2, first_attribute_index: 0, struct_size: 8 });
    let name_offset = dcb.add_string2("NavPointIconEnum");
    dcb.enum_defs.push(EnumDefinition { name_offset, value_count: 0, first_value_index: 0 });
    for (field, data_type) in [("name", DataType::Locale), ("navIcon", DataType::EnumChoice)] {
        let name_offset = dcb.add_string2(field);
        dcb.property_defs.push(PropertyDefinition { name_offset, struct_index: 0, data_type: data_type as u16, conversion_type: 0, _padding: 0 });
    }
    dcb.data_mappings.push(DataMapping { struct_count: records.len() as u32, struct_index: 0 });
    for (index, (number, record, key, icon)) in records.iter().enumerate() {
        for text in [key, icon] {
            let text = dcb.add_string1(text);
            dcb.instance_data.extend(text.as_bytes());
        }
        let name_offset = dcb.add_string2(&format!("StarMapObject.{record}"));
        dcb.records.push(Record {
            name_offset,
            file_name_offset,
            tag_offset: StringId2(-1),
            struct_index: 0,
            id: guid(*number),
            instance_index: index as u16,
            struct_size: 8,
        });
    }
    dcb.build()
}

/// A `<Child>` of the system file. Its path has the other case and the other slashes of the P4k.
fn child(id: &str, record: Option<u8>, children: &str) -> String {
    let record = record.map_or_else(String::new, |number| format!(r#" starMapRecord="{}""#, guid(number)));
    format!(r#"<Child external="1" name="data/system/a/{id}.socpak"{record}><ChildObjectContainers>{children}</ChildObjectContainers></Child>"#)
}

fn planet(id: &str, json: &Value) -> (String, Vec<u8>) {
    let file = format!("{}.ale", id.rsplit('\\').next().unwrap());
    (format!(r"Data\System\{id}.socpak"), zip(&[(&file, ale(&[(crch::PLANET, json.to_string().as_bytes())]))]))
}

/// The system file of `A` holds `children`. `planets` are the containers with planet data.
fn game(children: &str, planets: &[(String, Vec<u8>)]) -> Archive {
    let system = format!("<ObjectContainer><ChildObjectContainers>{children}</ChildObjectContainers></ObjectContainer>");
    let mut files = vec![
        (r"Data\System\A\asystem.socpak", zip(&[("asystem.xml", system.into_bytes())])),
        (r"Data\Localization\english\global.ini", b"Red=Big Red\nTwo=The Second \n".to_vec()),
        (r"Data\Textures\Moon\surface.mtl", crate::test_xml::encode(SURFACE)),
        (r"Data\Textures\Moon\odd_splat_name.dds", vec![0]),
        (r"Data\Textures\Moon\s.dds", vec![0]),
        (r"Data\Textures\Moon\h.dds", vec![0]),
    ];
    files.extend(planets.iter().map(|(path, data)| (path.as_str(), data.clone())));
    archive(&files)
}

fn tree(game: &Archive, dcb: &[u8]) -> Vec<StarSystem> {
    planet_tree(&game.p4k, &Database::from_bytes(dcb).unwrap()).unwrap()
}

/// `id|name|kind`, in brackets what goes around it. `!` is a body with no place.
fn text(bodies: &[Body]) -> String {
    let one = |body: &Body| {
        let kind = body.kind.map_or_else(|| "-".to_owned(), |kind| kind.to_string());
        let placed = if body.placed { "" } else { "!" };
        let children = if body.children.is_empty() { String::new() } else { format!("[{}]", text(&body.children)) };
        format!("{placed}{}|{}|{kind}{children}", body.id, body.name)
    };
    bodies.iter().map(one).collect::<Vec<_>>().join(" ")
}

#[test]
fn the_nesting_is_the_tree_and_the_record_gives_the_kind_and_the_name() {
    let dcb = star_map(&[
        (1, "Sun", "@Red", "Star"),
        (2, "Second", "@TWO", "Planet"),
        // No text in global.ini, and a key that the engine reserves for "no text".
        (3, "Third", "@Three", "Planet"),
        (4, "Moon", "@LOC_UNINITIALIZED", "Moon"),
        (5, "Station", "@Red", "Station"),
    ]);
    // The third body is a planet that goes around the second one, and the moon is in a container
    // that is not a body.
    let gate = child("gate", Some(5), &child("a2x", Some(4), ""));
    let children = child("star", Some(1), &(child("a2", Some(2), &(child("a3", Some(3), "") + &gate)) + &child("cloud", None, "")));
    let planets = [planet(r"A\a2", &body_json()), planet(r"A\a2x", &body_json()), planet(r"A\a3", &body_json())];
    let systems = tree(&game(&children, &planets), &dcb);
    let [system] = systems.as_slice() else { panic!("one system: {systems:?}") };
    assert_eq!(system.id, "A");
    assert_eq!(text(&system.bodies), "star|Big Red|star[a2|The Second|planet[a2x|Moon|moon a3|Third|planet]]");
    assert!(system.bodies[0].planet.is_none());
    assert_eq!(system.bodies[0].children[0].planet.as_ref().unwrap().as_ref().unwrap().radius, 295_000.0);
}

#[test]
fn a_body_that_no_system_file_places_is_under_its_directory() {
    // A record with the name of the body is not a link.
    let dcb = star_map(&[(1, "Sun", "@Red", "Star"), (2, "b3", "@Two", "Planet")]);
    let planets = [planet(r"B\b3", &body_json()), planet(r"A\a9", &body_json())];
    let systems = tree(&game(&child("star", Some(1), ""), &planets), &dcb);
    let found: Vec<(&str, String)> = systems.iter().map(|system| (system.id.as_str(), text(&system.bodies))).collect();
    assert_eq!(found, [("A", "!a9|a9|- star|Big Red|star".to_owned()), ("B", "!b3|b3|-".to_owned())]);
    let blocked: Vec<bool> = systems[0].bodies.iter().map(|body| body.export_block().is_some()).collect();
    assert_eq!(blocked, [true, false], "only the star can be exported");
}

/// The GUID can name a record that is gone; the container is still a body.
#[test]
fn a_placed_body_without_a_record_keeps_its_place() {
    let dcb = star_map(&[(1, "Sun", "@Red", "Star")]);
    let children = child("star", Some(1), &(child("a1", Some(9), "") + &child("a2", None, "")));
    let systems = tree(&game(&children, &[planet(r"A\a1", &body_json()), planet(r"A\a2", &body_json())]), &dcb);
    assert_eq!(text(&systems[0].bodies), "star|Big Red|star[a1|a1|- a2|a2|-]");
}

#[test]
fn a_broken_body_keeps_its_place_and_its_error() {
    let mut broken = body_json();
    broken["data"].as_object_mut().unwrap().remove("atmoParams");
    let dcb = star_map(&[(1, "Sun", "@Red", "Star"), (2, "Second", "@Two", "Planet")]);
    let garbage = (r"Data\System\A\garbage.socpak".to_owned(), b"not a zip".to_vec());
    let children = child("star", Some(1), &child("a2", Some(2), ""));
    let systems = tree(&game(&children, &[planet(r"A\a2", &broken), garbage]), &dcb);
    assert_eq!(text(&systems[0].bodies), "!garbage|garbage|- star|Big Red|star[a2|The Second|planet]");
    let error = |body: &Body| body.planet.as_ref().unwrap().as_ref().unwrap_err().to_string();
    assert!(error(&systems[0].bodies[0]).contains("garbage.socpak"));
    assert!(error(&systems[0].bodies[1].children[0]).contains("atmoParams"));
    assert_eq!(systems[0].bodies[1].children[0].export_block(), Some(error(&systems[0].bodies[1].children[0])));
}

#[test]
fn a_record_guid_that_is_not_one_names_the_container() {
    let children = child("star", Some(1), "").replace(&guid(1).to_string(), "x");
    let game = game(&children, &[]);
    let error = planet_tree(&game.p4k, &Database::from_bytes(&star_map(&[])).unwrap()).unwrap_err().to_string();
    assert!(error.starts_with("data/system/a/star.socpak: starMapRecord x: "), "{error}");
}
