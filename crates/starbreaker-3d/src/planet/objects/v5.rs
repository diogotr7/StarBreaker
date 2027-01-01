//! The rocks, trees and plants of a tech v5 body, where the game has them: [`ObjectRulesV5::place`].
//!
//! The rule has no presets as that of an older body. Each species has a climate that it likes, and each rock a ground.
//! `rows` reads them, `points` has the places and the random numbers, `site` the ground and the climate of a place, `choice`
//! picks what stands there, `stand` turns it, and `cover` says what lies on it. The large objects shade the plants on the finer
//! levels below them, and take the place of others, so a base cell of 122 m is worked out level by level. The game takes many points
//! away, which costs nothing to know, so the ground is read only at the points that stay and at those above them
//! ([`ObjectRulesV5::find`]).
//!
//! The rule was read from the shaders `PlanetScattering` and `Planet_SpawnPointPopulator` and compared with the objects of two frames of
//! the game on Nyx I, one by one (WOR-4841): `tests` has a part of them. Not in it are animals, the rocks and plants that
//! carry something to mine or to harvest, and areas that keep objects away. The game also skips the species of a mask
//! (`arrAvailableSpecies`): those that cannot grow near the place. The climate gives them no chance there, so the objects are the
//! same without it.
//!
//! Far away the game paints the plants and the rocks on the ground: `far_cover`, with the plants of `far_plants`.

mod choice;
mod cover;
mod far_cover;
mod far_plants;
mod points;
mod rows;
mod site;
mod stand;
#[cfg(test)]
mod tests;

use glam::{DVec2, DVec3, Quat};
use rayon::prelude::*;
use serde::Deserialize;
use starbreaker_p4k::MappedP4k;

use self::choice::{Picked, Plants, Seat};
use self::cover::Surfaces;
pub(in crate::planet) use self::far_cover::{FarCover, Painted, season_of_latitude};
pub(super) use self::points::Cell;
use self::points::{DEPTHS, Lattice, Point, cell_size, cells_near, chance};
use self::rows::{Names, Rows};
use self::stand::Place;
use super::surface;
use crate::Error;
use crate::planet::images::read_dds;
use crate::planet::{Area, GroundV5, ObjectKind, ObjectModel, ObjectValues, PlacedObject, Planet, SoilLook, planet_error, planet_text};

/// The numbers of the seeds map go in steps of this many of its 256 values.
const SEED_STEP: u8 = 64;
/// Levels under a base cell with ground cover: `fGrdcMinSize` and `fGrdcMaxSize`, set by the program.
const COVER_DEPTHS: std::ops::RangeInclusive<u32> = 6..=8;
/// Where soil covers rock only objects stand that need less free space than this, in metres.
const SPACE_OVER_ROCK: f64 = 6.0;
/// How much the light changes from point to point (`fShadeDitherAmount`), and how much of it comes from the sun and so
/// depends on the slope (`SunDirectionInfluence`). They are defaults of the console, in no file.
const SHADE_DITHER: f64 = 0.1;
const SUN_PART: f64 = 0.4;

/// The rule and the data for the objects of a tech v5 body.
#[derive(Debug)]
pub struct ObjectRulesV5 {
    pub(super) radius: f64,
    has_areas: bool,
    has_objects: bool,
    pub(super) has_cover: bool,
    has_snow: bool,
    rows: Rows,
    surfaces: Surfaces,
    /// Each model of `rows` under each cover.
    models: Vec<ObjectModel>,
    /// For each level the plants whose size fits its free space: the large ones, and those of the ground cover.
    plants_at: Vec<[Vec<usize>; 2]>,
    /// Degrees Celsius and millimetres in a year at the ends of the climate map.
    temperature: [f64; 2],
    rain: [f64; 2],
    /// Metres.
    most_soil: f64,
    /// The part of it from which on a rock can sink.
    exposed_soil: f64,
    /// How much the soil of the tiles changes the climate, and the middle layer the water and the soil.
    tile_temperature: f64,
    tile_water: f64,
    middle_water: f64,
    middle_soil: f64,
    /// The number of the seeds in each texel of the map of the kinds of ground.
    seeds: Vec<u8>,
}

/// A rock or a plant at its place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScatteredObject {
    pub kind: ObjectKind,
    /// It is of the ground cover: grass, small stones and other small plants.
    pub cover: bool,
    /// Its place in [`ObjectRulesV5::models`].
    pub model: u32,
    /// Metres from the centre of the body, in the axes of the body.
    pub position: DVec3,
    /// From the axes of the model to those of the body.
    pub rotation: Quat,
    /// A factor on the size of the model.
    pub size: f32,
    /// 0 to 1. `None`: a rock.
    pub health: Option<f32>,
    /// How far the season of the place is from that of the calendar, in years.
    pub season: f32,
    /// The height of the ground at its point, in metres over the radius of the body.
    pub ground_height: f32,
    /// Its own number, 0 to 255. It moves the season of a plant.
    pub number: f32,
    /// What its material takes from the ground.
    pub look: SoilLook,
}

impl From<ScatteredObject> for PlacedObject {
    fn from(object: ScatteredObject) -> Self {
        let ScatteredObject { kind, cover: _, model, position, rotation, size, health, season, ground_height, number, look } = object;
        Self { kind, model, position, rotation, size, values: ObjectValues::V5 { health, season, ground_height, number, look } }
    }
}

/// A row of the plants or of the rocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asset {
    Plant(usize),
    Rock(usize),
}

/// A point of a base cell on the ground.
struct Seen {
    point: Point,
    /// Its direction, the number of an object there, and the same place on the side of the cube in metres.
    up: DVec3,
    number: f64,
    at: DVec2,
    /// Its object stays.
    stays: bool,
    /// It stays, or a point below it does.
    needed: bool,
}

/// An object that was found, before it stands: that takes more time, and who only counts does not need it.
pub(super) struct Found<'a> {
    rules: &'a ObjectRulesV5,
    ground: &'a GroundV5,
    seat: &'a Seat<'a>,
    cell: Cell,
    row: Row,
    pub cover: bool,
    /// The direction of its place from the centre of the body.
    pub up: DVec3,
    /// The number of an object there, 0 to 255.
    number: f64,
    /// Its point has a rock: this object or the other one.
    has_rock: bool,
}

#[derive(Clone, Copy)]
enum Row {
    Plant(Picked),
    Rock(usize),
}

impl Found<'_> {
    pub(super) fn kind(&self) -> ObjectKind {
        let rows = &self.rules.rows;
        match self.row {
            Row::Plant(plant) => rows.plants[plant.row].models[plant.model].figure.kind,
            Row::Rock(row) => rows.rocks[row].figure.kind,
        }
    }

    pub(super) fn stand(&self) -> ScatteredObject {
        let Self { rules, ground, seat, cell, row, cover, up, number, has_rock } = *self;
        let height = if cover { ground.height(up.to_array(), 0.0) } else { seat.site.ground.stand };
        // The tint is that of the point: a plant at the point of a rock has it too. White is none.
        let tint = if has_rock { ground.rock_tint(&seat.site.ground, seat.point.random_part()) } else { [u8::MAX; 3] };
        let place = Place { cell, up, number, tint, height };
        match row {
            Row::Plant(plant) => rules.stand_plant(ground, seat, plant, cover, place),
            Row::Rock(row) => rules.stand_rock(ground, seat, &rules.rows.rocks[row], cover, place),
        }
    }
}

/// What stands at a point, for the four points below it.
#[derive(Debug, Clone, Copy, Default)]
struct Spot {
    large: Option<Asset>,
    cover: Option<Asset>,
    /// The light that comes through, 0 to 1.
    light: Option<f64>,
}

#[derive(Deserialize)]
struct Source {
    data: Data,
}

#[derive(Deserialize)]
struct Data {
    #[serde(rename = "General")]
    general: General,
    areas: Vec<serde::de::IgnoredAny>,
    #[serde(rename = "biomeAccumulationParams")]
    surfaces: surface::Source,
}

#[derive(Deserialize)]
struct General {
    #[serde(flatten)]
    names: Names,
    #[serde(rename = "uniqueSeedSetGUIDs")]
    seeds: Vec<serde::de::IgnoredAny>,
    #[serde(rename = "vAnnualRainfallRange")]
    rain: [f64; 2],
    #[serde(rename = "fMaxSoilDepth")]
    most_soil: f64,
    #[serde(rename = "bDisableGroundCover")]
    no_ground_cover: bool,
    #[serde(rename = "tSphere")]
    sphere: Sphere,
}

#[derive(Deserialize)]
struct Sphere {
    #[serde(rename = "bSpawnObjects")]
    has_objects: bool,
    #[serde(rename = "fLargeTileSoilWaterAvailabilityEffectScale")]
    tile_water: f64,
    #[serde(rename = "fMediumLayerWaterAvailabilityEffectScale")]
    middle_water: f64,
    #[serde(rename = "fMediumLayerSoilOffsetScale")]
    middle_soil: f64,
}

impl ObjectRulesV5 {
    pub fn load(p4k: &MappedP4k, planet: &Planet) -> Result<Self, Error> {
        let rules = Self::read(p4k, planet)?;
        if rules.has_areas {
            return Err(planet_error(&planet.container, "it has areas that keep objects away, which are not supported on a body of planet tech v5"));
        }
        Ok(rules)
    }

    /// The same also for a body with areas that keep objects away, which the rule does not know.
    fn read(p4k: &MappedP4k, planet: &Planet) -> Result<Self, Error> {
        let lacks = |reason: &str| planet_error(&planet.container, reason);
        let settings = planet.ground.v5.as_ref().ok_or_else(|| lacks("its ground is not of planet tech v5"))?;
        let (file, json) = planet_text(p4k, &planet.container)?.ok_or_else(|| lacks("holds no planet data"))?;
        let Data { general, areas, surfaces } = serde_json::from_slice::<Source>(&json).map_err(|error| planet_error(&file, error))?.data;
        if general.seeds.is_empty() {
            return Err(lacks("uniqueSeedSetGUIDs names nothing"));
        }

        let types = read_dds(p4k, &settings.maps.types)?.decode_rgba(0).map_err(|error| planet_error(&settings.maps.types, error))?;
        let radius = f64::from(planet.radius);
        // The side of a square of the finest level.
        let unit = cell_size(radius) / f64::from(1_u32 << *DEPTHS.end());
        let rows = Rows::load(p4k, &file, &general.names, unit)?;
        let surfaces = Surfaces::load(p4k, &file, surfaces, settings, &rows.models)?;
        Ok(Self {
            plants_at: DEPTHS.map(|depth| rows.plants_with_space(2.0 * cell_size(radius) / f64::from(1_u32 << depth))).collect(),
            radius,
            has_areas: !areas.is_empty(),
            has_objects: general.sphere.has_objects,
            has_cover: !general.no_ground_cover,
            has_snow: settings.snow_group.is_some(),
            models: surfaces.models(&rows.models),
            rows,
            surfaces,
            temperature: settings.temperature_range.map(f64::from),
            rain: general.rain,
            most_soil: general.most_soil,
            exposed_soil: settings.exposed_soil[1].into(),
            tile_temperature: settings.sphere.tile_temperature.into(),
            tile_water: general.sphere.tile_water,
            middle_water: general.sphere.middle_water,
            middle_soil: general.sphere.middle_soil,
            seeds: types.as_chunks::<4>().0.iter().map(|[_, _, seed, _]| seed / SEED_STEP % general.seeds.len() as u8).collect(),
        })
    }

    /// The models of the objects. One under another cover is another model.
    pub fn models(&self) -> &[ObjectModel] {
        &self.models
    }

    /// The objects that stand in `area`, in the same order each time. `ground` is that of the same body.
    pub fn place(&self, ground: &GroundV5, area: &Area) -> Vec<ScatteredObject> {
        self.cells(area).into_par_iter()
            .flat_map_iter(|cell| {
                let mut objects = Vec::new();
                self.find(ground, cell, true, &mut |found| {
                    if area.contains(found.up, 0.0) {
                        objects.push(found.stand());
                    }
                });
                objects
            })
            .collect()
    }

    /// The base cells that can have an object in `area`.
    pub(super) fn cells(&self, area: &Area) -> Vec<Cell> {
        if self.has_objects { cells_near(self.radius, area.centre().into(), area.corner()) } else { Vec::new() }
    }

    /// Gives the objects of a base cell to `add`, from the largest free space to the smallest. Without `cover` the ground cover is left
    /// out. That is for a count only: where a large object stands does not depend on it, but the tint of a plant does.
    pub(super) fn find(&self, ground: &GroundV5, cell: Cell, cover: bool, add: &mut dyn FnMut(Found)) {
        let centre = cell.patch_centre(self.radius);
        let lattice = Lattice::new(centre, self.radius, ground.soil_height(centre));
        let mut parents: Vec<(Spot, Seen)> = Vec::new();
        for (depth, points) in DEPTHS.zip(self.points(cell, &lattice)) {
            parents = points.into_iter()
                .map(|seen| {
                    let parent = parents.get(seen.point.square as usize / 4);
                    (if seen.needed { self.find_at(ground, cell, &lattice, depth, &seen, parent, cover, add) } else { Spot::default() }, seen)
                })
                .collect();
        }
    }

    /// The points of a base cell, level by level.
    fn points(&self, cell: Cell, lattice: &Lattice) -> Vec<Vec<Seen>> {
        let mut levels: Vec<Vec<Seen>> = DEPTHS
            .map(|depth| {
                cell.points(self.radius, depth)
                    .map(|point| {
                        let (up, number) = self.on_lattice(cell, lattice, point.large);
                        let at = cell.on_side(self.radius, up);
                        let stays = cell.keeps(self.radius, &point, depth, at);
                        Seen { point, up, number, at, stays, needed: stays }
                    })
                    .collect()
            })
            .collect();
        for level in (1..levels.len()).rev() {
            let (above, below) = levels.split_at_mut(level);
            for (parent, four) in above[level - 1].iter_mut().zip(below[0].as_chunks::<4>().0) {
                parent.needed |= four.iter().any(|seen| seen.needed);
            }
        }
        levels
    }

    fn on_lattice(&self, cell: Cell, lattice: &Lattice, at: DVec2) -> (DVec3, f64) {
        lattice.snap(super::cells::on_face(self.radius, cell.side, at.to_array()))
    }

    #[allow(clippy::too_many_arguments)]
    fn find_at(
        &self, ground: &GroundV5, cell: Cell, lattice: &Lattice, depth: u32, seen: &Seen, parent: Option<&(Spot, Seen)>, cover: bool, add: &mut dyn FnMut(Found),
    ) -> Spot {
        let Seen { point, up, number, at, .. } = seen;
        let site = self.site(ground, cell, depth, *up, *at);
        if site.ground.bare_rock || (site.ground.covered_rock && 2.0 * point.size >= SPACE_OVER_ROCK) {
            return Spot::default();
        }
        let blocked = parent.is_some_and(|(spot, parent)| {
            let from = parent.point.large - point.corner;
            spot.large.is_some() && from.min_element() >= 0.0 && from.max_element() < point.size
        });
        let parent = parent.map_or(Spot::default(), |(spot, _)| *spot);
        let shade = (1.0 - parent.light.unwrap_or(1.0) - SHADE_DITHER * chance(point.random.wrapping_add(112))).clamp(0.0, 1.0);
        let light = 100.0 * (1.0 - shade) * (1.0 + (site.aspect - 1.0) * SUN_PART);
        let seat = Seat { site: &site, point, depth, parent, blocked };

        let has_cover = cover && self.has_cover && COVER_DEPTHS.contains(&depth);
        let rock = self.pick_rock(&seat, false);
        let cover_rock = has_cover.then(|| self.pick_rock(&seat, true)).flatten();
        let cover_plant = if has_cover && !blocked && cover_rock.is_none() { self.pick_plants(&seat, true, light, true).chosen } else { None };
        let free = !blocked && rock.is_none();
        // No point is below the finest level, so there the shade of plants that cannot stand is for nobody.
        let plants = if free || depth < *DEPTHS.end() { self.pick_plants(&seat, false, light, free) } else { Plants::default() };

        if seen.stays {
            let has_rock = rock.is_some() || cover_rock.is_some();
            let found = |row, cover, (up, number)| Found { rules: self, ground, seat: &seat, cell, row, cover, up, number, has_rock };
            if let Some(row) = rock.map(Row::Rock).or(plants.chosen.map(Row::Plant)) {
                add(found(row, false, (*up, *number)));
            }
            if let Some(row) = cover_rock.map(Row::Rock).or(cover_plant.map(Row::Plant)) {
                add(found(row, true, self.on_lattice(cell, lattice, point.cover)));
            }
        }
        // What the game takes away for the corners of the cube still shades and blocks.
        Spot {
            large: rock.map(Asset::Rock).or(plants.chosen.map(|plant| Asset::Plant(plant.row))),
            cover: cover_rock.map(Asset::Rock).or(cover_plant.map(|plant| Asset::Plant(plant.row))),
            light: Some(plants.light.unwrap_or(1.0) * (1.0 - shade)),
        }
    }
}
