//! The places on the ground of a body that have a name in the star map: [`named_places`].
//!
//! `<body>.xml` in the container of the body lists what stands on it and what flies around it. A station in orbit is
//! farther from the centre than the highest ground that the maps of the body can make, and no place on the ground is.

use glam::DVec3;
use serde::Serialize;
use starbreaker_common::CigGuid;
use starbreaker_datacore::database::Database;
use starbreaker_p4k::MappedP4k;

use super::ground::highest_ground;
use super::tree::name_of;
use super::{Planet, planet_error};
use crate::Error;
use crate::character::catalogue::localization;
use crate::socpak::read_child_socpak_refs;

/// A place that the star map shows.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NamedPlace {
    /// English name. The name of the star map record when that has no text.
    pub name: String,
    /// `entityName` of the place in the container.
    pub entity: String,
    /// Metres from the centre of the body, in its own axes. As a direction it is the centre of an [`super::Area`].
    pub position: [f64; 3],
}

/// The named places on the ground of `planet`, sorted by name.
pub fn named_places(p4k: &MappedP4k, db: &Database, planet: &Planet) -> Result<Vec<NamedPlace>, Error> {
    let highest = highest_ground(planet)?;
    let localization = localization(p4k);
    let mut places = Vec::new();
    for child in read_child_socpak_refs(p4k, &planet.container)? {
        let Some(guid) = child.star_map_record.as_deref() else { continue };
        let lacks = |reason: String| planet_error(&planet.container, format!("{}: {reason}", child.entity_name));
        let id: CigGuid = guid.parse().map_err(|error| lacks(format!("starMapRecord {guid}: {error}")))?;
        // A record that is gone has no name.
        let Some(record) = db.record_by_id(&id) else { continue };
        let distance = DVec3::from(child.position).length();
        if distance == 0.0 {
            return Err(lacks("it has a star map record and no position".into()));
        }
        if distance > highest {
            continue;
        }
        let key = db.compile_path::<String>(record.struct_id(), "name")
            .and_then(|path| db.query_single::<String>(&path, record))
            .map_err(|error| lacks(format!("starMapRecord {guid}: {error}")))?;
        places.push(NamedPlace { name: name_of(db, &localization, record, key), entity: child.entity_name, position: child.position });
    }
    places.sort_by(|a, b| (&a.name, &a.entity).cmp(&(&b.name, &b.entity)));
    Ok(places)
}

#[cfg(test)]
mod tests {
    use starbreaker_chunks::known_types::crch;

    use super::*;
    use crate::planet::find_planet;
    use crate::planet::tests::{SURFACE, ale, archive, body_json, zip};
    use crate::planet::tree_tests::{guid, star_map};

    /// The places of the made-up body, whose ground is at most 295000 + 2048 + 1000 m from the centre.
    fn places(children: &str) -> Result<Vec<NamedPlace>, Error> {
        let xml = format!("<ObjectContainer><ChildObjectContainers>{children}</ChildObjectContainers></ObjectContainer>");
        let planet = ale(&[(crch::PLANET, body_json().to_string().as_bytes())]);
        let archive = archive(&[
            (r"Data\System\Test\moon1.socpak", zip(&[("moon1.ale", planet), ("moon1.xml", xml.into_bytes())])),
            (r"Data\Localization\english\global.ini", b"Two=Second Base\n".to_vec()),
            (r"Data\Textures\Moon\surface.mtl", crate::test_xml::encode(SURFACE)),
            (r"Data\Textures\Moon\odd_splat_name.dds", vec![0]),
            (r"Data\Textures\Moon\s.dds", vec![0]),
            (r"Data\Textures\Moon\h.dds", vec![0]),
        ]);
        let dcb = star_map(&[(1, "Outpost", "@None", "Outpost"), (2, "Base", "@Two", "Outpost")]);
        named_places(&archive.p4k, &Database::from_bytes(&dcb).unwrap(), &find_planet(&archive.p4k, "moon1").unwrap())
    }

    fn child(entity: &str, record: Option<u8>, position: &str) -> String {
        let record = record.map_or_else(String::new, |number| format!(r#" starMapRecord="{}""#, guid(number)));
        format!(r#"<Child external="1" name="a.socpak" entityName="{entity}"{record} {position}/>"#)
    }

    #[test]
    fn a_named_place_is_on_the_ground_and_in_the_star_map() {
        let found = places(&[
            // An f32 would give 295000.13.
            child("base", Some(2), r#"pos="0,-295000.123,0""#),
            child("outpost", Some(1), r#"pos="0,0,298047""#),
            child("station", Some(1), r#"pos="0,0,298049""#),
            child("wreck", None, r#"pos="295000,0,0""#),
            child("gone", Some(9), r#"pos="295000,0,0""#),
        ].concat()).unwrap();
        let place = |name: &str, entity: &str, position| NamedPlace { name: name.into(), entity: entity.into(), position };
        assert_eq!(found, [place("Outpost", "outpost", [0.0, 0.0, 298_047.0]), place("Second Base", "base", [0.0, -295_000.123, 0.0])]);
    }

    #[test]
    fn a_named_place_without_a_position_is_an_error() {
        let error = places(&child("base", Some(2), "")).unwrap_err().to_string();
        assert!(error.contains("base: it has a star map record and no position"), "{error}");
    }
}
