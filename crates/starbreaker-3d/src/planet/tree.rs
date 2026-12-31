//! The star systems of the game data as a tree: [`planet_tree`].
//!
//! The system file nests its containers: the star holds the planets and a planet holds its moons.
//! Each of them has `starMapRecord`, the GUID of its `StarMapObject`. That record gives the kind
//! (`navIcon`) and the name. Stations and gas clouds are in the same nesting and have a record too,
//! but of another kind, so they are not in the tree.
//!
//! The nesting is the orbit, not the kind: a body that the game calls a planet can go around
//! another planet. A body that no system file places has no such link, and nothing else in the game
//! data leads from its container to a record. It is directly under its system, with its id as name.

use std::collections::{BTreeMap, HashMap};

use starbreaker_common::CigGuid;
use starbreaker_datacore::database::Database;
use starbreaker_datacore::types::Record;
use starbreaker_p4k::MappedP4k;

use super::{Planet, all_planets, containers, in_system_directory, planet_error, stem};
use crate::Error;
use crate::character::catalogue::{localization, localized};
use crate::skybox::system_name;
use crate::socpak::{ChildSocpakRef, normalize_socpak_filter_key, read_child_socpak_refs};

/// One star system.
#[derive(Debug)]
pub struct StarSystem {
    /// The directory that holds its containers, such as `stanton`.
    pub id: String,
    /// The star, and every body that no system file places.
    pub bodies: Vec<Body>,
}

/// A star, planet or moon, with the bodies that go around it, sorted by id.
#[derive(Debug)]
pub struct Body {
    /// Name of the container without its extension, such as `stanton2b`.
    pub id: String,
    /// English name. The name of the star map record when that has no text, the id when there is no record.
    pub name: String,
    /// The zone of the body in the game: the `entityName` that the system file gives it. `None` when no system file places it.
    pub zone: Option<String>,
    /// `None` when the body has no star map record.
    pub kind: Option<BodyKind>,
    /// Whether a system file places it. The package of a body needs the place and the star, so a
    /// body that has none cannot be exported ([`Body::export_block`]).
    pub placed: bool,
    /// The planet data, or the reason it does not read. `None` for a star.
    pub planet: Option<Result<Planet, Error>>,
    pub children: Vec<Body>,
}

impl Body {
    /// Why the body cannot be exported, or `None` when it can.
    pub fn export_block(&self) -> Option<String> {
        match &self.planet {
            Some(Err(error)) => Some(error.to_string()),
            _ if !self.placed => Some("no system file places it, so it has no sun".to_owned()),
            _ => None,
        }
    }
}

/// `navIcon` of a star map record, for the kinds that are bodies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyKind {
    Star,
    Planet,
    Moon,
}

impl BodyKind {
    fn of(nav_icon: &str) -> Option<Self> {
        match nav_icon {
            "Star" => Some(Self::Star),
            "Planet" => Some(Self::Planet),
            "Moon" => Some(Self::Moon),
            _ => None,
        }
    }
}

impl std::fmt::Display for BodyKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Star => "star",
            Self::Planet => "planet",
            Self::Moon => "moon",
        })
    }
}

/// Every star system that has a body, sorted by id. A container that does not read is a body with
/// the error, also when it is a system file: then the bodies that it holds have no place.
pub fn planet_tree(p4k: &MappedP4k, db: &Database) -> Result<Vec<StarSystem>, Error> {
    let mut walk = Walk {
        db,
        localization: localization(p4k),
        planets: all_planets(p4k)
            .into_iter()
            .map(|entry| (normalize_socpak_filter_key(&entry.container), (entry.container, entry.planet)))
            .collect(),
    };
    // Keyed by the path of the directory, so the order is that of the ids.
    let mut systems: BTreeMap<String, StarSystem> = BTreeMap::new();
    for entry in containers(p4k).filter(|entry| in_system_directory(&entry.name)) {
        // The tree gets the error of this container below.
        if matches!(walk.planets.get(&normalize_socpak_filter_key(&entry.name)), Some((_, Err(_)))) {
            continue;
        }
        let bodies = walk.bodies(read_child_socpak_refs(p4k, &entry.name)?)?;
        if !bodies.is_empty() {
            system(&mut systems, &entry.name)?.bodies.extend(bodies);
        }
    }
    for (container, planet) in std::mem::take(&mut walk.planets).into_values() {
        let id = stem(&container).to_owned();
        let body = Body { name: id.clone(), id, zone: None, kind: None, placed: false, planet: Some(planet), children: Vec::new() };
        system(&mut systems, &container)?.bodies.push(body);
    }
    let mut systems: Vec<StarSystem> = systems.into_values().collect();
    for system in &mut systems {
        sort(&mut system.bodies);
    }
    Ok(systems)
}

/// The system of the directory that holds `container`.
fn system<'a>(systems: &'a mut BTreeMap<String, StarSystem>, container: &str) -> Result<&'a mut StarSystem, Error> {
    let id = system_name(container)?;
    let key = normalize_socpak_filter_key(container.rsplit_once(['/', '\\']).map_or(container, |(directory, _)| directory));
    Ok(systems.entry(key).or_insert_with(|| StarSystem { id, bodies: Vec::new() }))
}

fn sort(bodies: &mut [Body]) {
    bodies.sort_by_cached_key(|body| body.id.to_ascii_lowercase());
    for body in bodies {
        sort(&mut body.children);
    }
}

struct Walk<'a> {
    db: &'a Database<'a>,
    localization: HashMap<String, String>,
    /// The bodies that no container has placed yet, with their P4k path.
    planets: HashMap<String, (String, Result<Planet, Error>)>,
}

impl Walk<'_> {
    /// The bodies in `children`. What is in a container that is not a body moves up.
    fn bodies(&mut self, children: Vec<ChildSocpakRef>) -> Result<Vec<Body>, Error> {
        let mut found = Vec::new();
        for child in children {
            let record = self.record(&child)?;
            let planet = self.planets.remove(&normalize_socpak_filter_key(&child.socpak_path)).map(|(_, planet)| planet);
            let children = self.bodies(child.inline_children)?;
            if planet.is_none() && record.is_none() {
                found.extend(children);
                continue;
            }
            let id = stem(&child.socpak_path).to_owned();
            let (name, kind) = record.map_or_else(|| (id.clone(), None), |(name, kind)| (name, Some(kind)));
            found.push(Body { id, name, zone: Some(child.entity_name), kind, placed: true, planet, children });
        }
        Ok(found)
    }

    /// Name and kind from the star map record of `child`, or `None` when it has no record of a body.
    fn record(&self, child: &ChildSocpakRef) -> Result<Option<(String, BodyKind)>, Error> {
        let Some(guid) = child.star_map_record.as_deref() else {
            return Ok(None);
        };
        let lacks = |reason: String| planet_error(&child.socpak_path, format!("starMapRecord {guid}: {reason}"));
        let id: CigGuid = guid.parse().map_err(|error| lacks(format!("{error}")))?;
        let Some(record) = self.db.record_by_id(&id) else {
            return Ok(None);
        };
        let text = |field: &str| {
            let path = self.db.compile_path::<String>(record.struct_id(), field)?;
            self.db.query_single::<String>(&path, record)
        };
        let Some(kind) = text("navIcon").map_err(|error| lacks(error.to_string()))?.as_deref().and_then(BodyKind::of) else {
            return Ok(None);
        };
        let key = text("name").map_err(|error| lacks(error.to_string()))?;
        Ok(Some((name_of(self.db, &self.localization, record, key), kind)))
    }
}

/// The English text of `key`, the name of a star map record. The name of the record itself when there is no text.
pub(super) fn name_of(db: &Database, localization: &HashMap<String, String>, record: &Record, key: Option<String>) -> String {
    key.and_then(|key| localized(&key, localization)).unwrap_or_else(|| {
        let name = db.resolve_string2(record.name_offset);
        name.rsplit_once('.').map_or(name, |(_, name)| name).to_owned()
    })
}
