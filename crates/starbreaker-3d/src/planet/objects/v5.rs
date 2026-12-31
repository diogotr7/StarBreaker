//! The rocks, trees and plants of a tech v5 body, where the game has them: [`ObjectRulesV5::place`].
//!
//! The rule has no presets as that of an older body. Each species has a climate that it likes, and each rock a ground.
//! `rows` reads them, `points` has the places and the random numbers, `site` the ground and the climate of a place, `choice`
//! picks what stands there, `stand` turns it, and `cover` says what lies on it. The large objects shade the plants on the finer levels below them, and take the
//! place of others, so a base cell of 122 m is worked out level by level.
//!
//! The rule was read from the shaders `PlanetScattering` and `Planet_SpawnPointPopulator` and compared with the objects of two frames of
//! the game on Nyx I, one by one (WOR-4841): `tests` has a part of them. Not in it are animals, the rocks and plants that
//! carry something to mine or to harvest, and areas that keep objects away. The game also skips the species of a mask
//! (`arrAvailableSpecies`): those that cannot grow near the place. The climate gives them no chance there, so the objects are the
//! same without it.

mod choice;
mod cover;
mod points;
mod rows;
mod site;
mod stand;
#[cfg(test)]
mod tests;

use glam::{DVec3, Quat};
use rayon::prelude::*;
use serde::Deserialize;
use starbreaker_p4k::MappedP4k;

use self::choice::Seat;
use self::cover::Surfaces;
pub(super) use self::points::Cell;
use self::points::{DEPTHS, Lattice, cell_size, cells_near, chance};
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
    radius: f64,
    has_objects: bool,
    pub(super) has_cover: bool,
    has_snow: bool,
    rows: Rows,
    surfaces: Surfaces,
    /// Each model of `rows` under each cover.
    models: Vec<ObjectModel>,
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
        let lacks = |reason: &str| planet_error(&planet.container, reason);
        let settings = planet.ground.v5.as_ref().ok_or_else(|| lacks("its ground is not of planet tech v5"))?;
        let (file, json) = planet_text(p4k, &planet.container)?.ok_or_else(|| lacks("holds no planet data"))?;
        let Data { general, areas, surfaces } = serde_json::from_slice::<Source>(&json).map_err(|error| planet_error(&file, error))?.data;
        if !areas.is_empty() {
            return Err(lacks("it has areas that keep objects away, which are not supported on a body of planet tech v5"));
        }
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
            radius,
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
                self.fill(ground, cell, &mut |object| {
                    if area.contains(object.position.normalize(), 0.0) {
                        objects.push(object);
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

    /// Gives the objects of a base cell to `add`, from the largest free space to the smallest.
    pub(super) fn fill(&self, ground: &GroundV5, cell: Cell, add: &mut dyn FnMut(ScatteredObject)) {
        let centre = cell.patch_centre(self.radius);
        let lattice = Lattice::new(centre, self.radius, ground.soil_height(centre));
        let mut parents: Vec<(Spot, points::Point)> = Vec::new();
        for depth in DEPTHS {
            parents = cell.points(self.radius, depth)
                .map(|point| (self.fill_point(ground, cell, &lattice, depth, &point, parents.get(point.square as usize / 4), add), point))
                .collect();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn fill_point(
        &self, ground: &GroundV5, cell: Cell, lattice: &Lattice, depth: u32, point: &points::Point, parent: Option<&(Spot, points::Point)>, add: &mut dyn FnMut(ScatteredObject),
    ) -> Spot {
        let on_lattice = |at: glam::DVec2| lattice.snap(super::cells::on_face(self.radius, cell.side, at.to_array()));
        let (up, number) = on_lattice(point.large);
        let at = cell.on_side(self.radius, up);
        let site = self.site(ground, cell, depth, up, at);
        if site.ground.bare_rock || (site.ground.covered_rock && 2.0 * point.size >= SPACE_OVER_ROCK) {
            return Spot::default();
        }
        let blocked = parent.is_some_and(|(spot, parent)| {
            let from = parent.large - point.corner;
            spot.large.is_some() && from.min_element() >= 0.0 && from.max_element() < point.size
        });
        let parent = parent.map_or(Spot::default(), |(spot, _)| *spot);
        let shade = (1.0 - parent.light.unwrap_or(1.0) - SHADE_DITHER * chance(point.random.wrapping_add(112))).clamp(0.0, 1.0);
        let light = 100.0 * (1.0 - shade) * (1.0 + (site.aspect - 1.0) * SUN_PART);
        let seat = Seat { site: &site, point, depth, parent, blocked };

        let has_cover = self.has_cover && COVER_DEPTHS.contains(&depth);
        let rock = self.pick_rock(&seat, false);
        let cover_rock = has_cover.then(|| self.pick_rock(&seat, true)).flatten();
        let cover_plant = if has_cover && !blocked && cover_rock.is_none() { self.pick_plants(&seat, true, light, true).chosen } else { None };
        let plants = self.pick_plants(&seat, false, light, !blocked && rock.is_none());

        if cell.keeps(self.radius, point, depth, at) {
            // The tint is that of the point: a plant at the point of a rock has it too. White is none.
            let tint = if rock.is_some() || cover_rock.is_some() { ground.rock_tint(&site.ground, point.random_part()) } else { [u8::MAX; 3] };
            let large = Place { cell, up, number, tint, height: site.ground.stand };
            if let Some(row) = rock {
                add(self.stand_rock(ground, &seat, &self.rows.rocks[row], false, large));
            } else if let Some(plant) = plants.chosen {
                add(self.stand_plant(ground, &seat, plant, false, large));
            }
            if cover_rock.is_some() || cover_plant.is_some() {
                let (up, number) = on_lattice(point.cover);
                let small = Place { cell, up, number, tint, height: ground.height(up.to_array(), 0.0) };
                if let Some(row) = cover_rock {
                    add(self.stand_rock(ground, &seat, &self.rows.rocks[row], true, small));
                } else if let Some(plant) = cover_plant {
                    add(self.stand_plant(ground, &seat, plant, true, small));
                }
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
