//! The trees, rocks and large plants of a tech v4 body, where the game has them: [`ObjectRules::place`], and
//! [`ObjectRules::count`] for how many there are. The grass and the small stones are a layer of their own:
//! `ground_cover`.
//!
//! Every place is fixed by the data of the body. `cells` has the points where an object can stand, `chance` the seed
//! of a point, `choice` picks the group of models that stands there, and `spawn` puts each model of the group around the
//! point. `presets` reads the groups, and `areas` has the boxes that keep objects away. The heights and the climate
//! come from [`Ground`]. `surface` has what lies on the objects there, and in what colour.
//!
//! The rule was read from the program and compared with the objects of a game frame on microTech, one by one (WOR-4746):
//! `tests/planet_objects.rs` has some of them. That place has no coast, no area that keeps objects away, no ice and no
//! model that leans, so those parts are only as the program says.
//!
//! `plan` says which of them a package gets, and stops when they are too many: [`plan_objects`]. `outward` counts them.
//!
//! What is not here: the presets along rivers with their cliffs and banks, which need the rivers in the ground; decals,
//! animals and what players can harvest. The objects of a tech v5 body follow other files and have a rule of their own:
//! [`ObjectRulesV5`]. `body` has the rule of either kind.

mod areas;
mod body;
mod cells;
mod chance;
mod choice;
mod ground_cover;
mod outward;
mod plan;
mod presets;
mod spawn;
mod surface;
#[cfg(test)]
mod tests;
mod v5;

use std::collections::HashMap;
use std::hash::Hash;

use glam::DVec3;
use rayon::prelude::*;
use serde::Deserialize;
use starbreaker_p4k::MappedP4k;

use self::areas::{AreaSource, KeepOut};
use self::cells::{CELL, Cell, TablePoint, cells_near, point_table};
use self::chance::point_seed;
use self::choice::{GroundKind, Site};
use self::ground_cover::Grid;
pub use self::plan::{OBJECTS_NOTE, ObjectChoice, ObjectCount, ObjectPlan, plan_objects};
pub use self::v5::{ObjectRulesV5, ScatteredObject};
pub(super) use self::v5::{FarCover, Painted, season_of_latitude};
use self::presets::Presets;
pub(crate) use self::presets::kind as kind_of_model;
use self::spawn::Stand;
use self::surface::SurfaceGroups;
use super::far_colors::NO_PRESET;
use super::ground::check_v4;
use super::{Area, Ground, ObjectKind, ObjectModel, ObjectValues, PlacedObject, PlacedObjects, Planet, planet_error, planet_text};
use crate::Error;

/// Metres between the points that give the normal of the ground.
const NORMAL_STEP: f64 = 2.0;
/// Entries on one side of the tables that the climate reads.
const TABLE_SIDE: usize = 128;
/// The ground is under the ice if it is not this much higher, in metres.
const ICE_EDGE: f64 = 0.1;

/// The rule and the data for the objects of a body.
#[derive(Debug)]
pub struct ObjectRules {
    radius: f64,
    /// `bSpawnObjects`.
    has_objects: bool,
    sea: Option<Sea>,
    /// `OceanRadius`, which a body with no sea has too: metres over the radius of the body.
    sea_level: f32,
    coast: Coast,
    /// The preset and the kind of ground for each entry of the climate, as places in `presets` and `ground_kinds`.
    entries: Vec<(usize, Option<usize>)>,
    ground_kinds: Vec<GroundKind>,
    presets: Presets,
    keep_out: Vec<KeepOut>,
    points: Vec<TablePoint>,
    /// `None`: the body has no ground cover.
    cover_grid: Option<Grid>,
    surfaces: SurfaceGroups,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Sea {
    /// Over the radius of the body.
    height: f32,
    frozen: bool,
}

/// Where the preset of the coast adds its groups: from `highest` up to `blend`, in metres over the radius of the body.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Coast {
    lowest: f32,
    highest: f32,
    blend: f32,
}

#[derive(Deserialize)]
struct Source {
    data: Data,
}

#[derive(Deserialize)]
struct Data {
    #[serde(rename = "General")]
    general: General,
    #[serde(rename = "brushIDLUT")]
    ground_kinds: Vec<Vec<usize>>,
    areas: Vec<AreaSource>,
    #[serde(rename = "oceanParams")]
    ocean: OceanSource,
    /// The surface group of each entry of the climate, with a layer of the ground.
    #[serde(rename = "groundTexIDLUT")]
    surface_table: Vec<Vec<u8>>,
    #[serde(rename = "biomeAccumulationParams")]
    surfaces: surface::Source,
}

#[derive(Deserialize)]
struct OceanSource {
    #[serde(rename = "Geometry")]
    geometry: OceanGeometry,
}

#[derive(Deserialize)]
struct OceanGeometry {
    #[serde(rename = "OceanRadius")]
    level: f32,
}

#[derive(Deserialize)]
struct General {
    #[serde(rename = "tSphere")]
    sphere: Sphere,
    #[serde(rename = "bUseVertexDerivedSpawnPointDensity")]
    points_of_the_mesh: bool,
    #[serde(rename = "bDisableGroundCover")]
    no_ground_cover: bool,
    brushes: Vec<BrushSource>,
    #[serde(rename = "coastDressing")]
    coast: Dressing,
    #[serde(rename = "coastOPRElevationMin")]
    coast_lowest: f32,
    #[serde(rename = "coastOPRElevationMax")]
    coast_highest: f32,
    #[serde(rename = "coastOPRElevationBlendMax")]
    coast_blend: f32,
}

#[derive(Deserialize)]
struct Sphere {
    #[serde(rename = "bSpawnObjects")]
    has_objects: bool,
    #[serde(rename = "iTessDepth")]
    depth: u8,
}

#[derive(Deserialize)]
struct BrushSource {
    #[serde(rename = "surfaceBrush")]
    surface: SurfaceBrush,
    #[serde(rename = "coastDressing")]
    coast: Dressing,
}

#[derive(Deserialize)]
struct SurfaceBrush {
    #[serde(rename = "blendedObjectPresets")]
    lists: Vec<PresetList>,
}

#[derive(Deserialize)]
struct PresetList {
    #[serde(rename = "weightedObjectPresets")]
    presets: Vec<WeightedPreset>,
}

#[derive(Deserialize)]
struct WeightedPreset {
    #[serde(rename = "probability")]
    weight: u32,
    /// -1 in a list that is not in use.
    #[serde(rename = "objectPresetIndex")]
    preset: i64,
}

impl PresetList {
    /// The weights and the places of the presets. A list that is not in use keeps its place, because the seed counts the
    /// lists, but it has no presets: its first one is that of no point.
    fn presets(&self) -> Result<Vec<(u32, usize)>, String> {
        if self.presets.first().is_some_and(|first| first.preset < 0) {
            return Ok(Vec::new());
        }
        self.presets.iter()
            .map(|preset| usize::try_from(preset.preset).map(|place| (preset.weight, place)).map_err(|_| format!("a list of presets has {} after its first", preset.preset)))
            .collect()
    }
}

/// Its index counts from 1, so the GUID is the safer name.
#[derive(Deserialize)]
struct Dressing {
    guid: String,
}

impl ObjectRules {
    pub fn load(p4k: &MappedP4k, planet: &Planet) -> Result<Self, Error> {
        check_v4(planet)?;
        let lacks = |reason: String| planet_error(&planet.container, reason);
        let (file, json) = planet_text(p4k, &planet.container)?.ok_or_else(|| lacks("holds no planet data".into()))?;
        let Data { general, ground_kinds, areas, ocean, surface_table, surfaces } = serde_json::from_slice::<Source>(&json).map_err(|error| planet_error(&file, error))?.data;
        if general.points_of_the_mesh {
            return Err(lacks("its objects stand on the points of its mesh, which is not supported".into()));
        }

        let guids = &planet.object_presets.guids;
        let preset = |dressing: &Dressing| {
            (dressing.guid != NO_PRESET)
                .then(|| guids.iter().position(|guid| guid.eq_ignore_ascii_case(&dressing.guid)).ok_or_else(|| lacks(format!("the preset {} of a coast is not in uniqueObjectPresetsGUIDs", dressing.guid))))
                .transpose()
        };
        let of_body = preset(&general.coast)?;
        let kinds = general.brushes.iter()
            .map(|brush| {
                let lists = brush.surface.lists.iter().map(PresetList::presets).collect::<Result<_, String>>().map_err(lacks)?;
                Ok(GroundKind { lists, coast: preset(&brush.coast)?.or(of_body) })
            })
            .collect::<Result<Vec<GroundKind>, Error>>()?;
        if let Some((_, place)) = kinds.iter().flat_map(|kind| kind.lists.iter().flatten()).find(|(_, place)| *place >= guids.len()) {
            return Err(lacks(format!("a list of presets has {place}, but there are {} object presets", guids.len())));
        }

        Ok(Self {
            radius: planet.radius.into(),
            has_objects: general.sphere.has_objects,
            sea: planet.ocean.as_ref().map(|ocean| Sea { height: planet.ocean_offset, frozen: ocean.frozen }),
            sea_level: ocean.geometry.level,
            coast: Coast { lowest: general.coast_lowest, highest: general.coast_highest, blend: general.coast_blend },
            entries: entries(&planet.object_presets.table, &ground_kinds, guids.len(), kinds.len()).map_err(lacks)?,
            ground_kinds: kinds,
            presets: presets::load(p4k, planet)?,
            keep_out: areas.iter().filter_map(KeepOut::new).collect(),
            points: point_table(),
            cover_grid: if general.no_ground_cover { None } else { Grid::new(planet.radius.into(), general.sphere.depth) },
            surfaces: SurfaceGroups::load(p4k, &file, surfaces, &surface_table)?,
        })
    }

    /// The objects that stand in `area`, in the same order each time. `ground` is that of the same body.
    pub fn place(&self, ground: &Ground, area: &Area) -> PlacedObjects {
        self.collect(ground, self.cells(area), |cell, add| self.fill(ground, area, cell, add))
    }

    /// How many objects of each kind [`Self::place`] gives. It does all of the work but keeps no object.
    pub fn count(&self, ground: &Ground, area: &Area) -> HashMap<ObjectKind, u64> {
        tally(self.cells(area), |cell, add| self.fill(ground, area, cell, &mut |object| add(object.kind)))
    }

    /// The objects that `fill` gives for each part of the ground.
    fn collect<T: Send + Sync>(&self, ground: &Ground, parts: Vec<T>, fill: impl Fn(&T, &mut dyn FnMut(PlacedObject)) + Sync) -> PlacedObjects {
        let mut objects = gather(parts, fill);
        // Only the models that stand somewhere, in the order of the first object of each. One under another cover is another
        // model.
        let (mut models, mut numbers, mut looks) = (Vec::new(), HashMap::new(), HashMap::new());
        for object in &mut objects {
            let ObjectValues::V4 { climate, .. } = object.values else { unreachable!("this rule places the objects of a v4 body") };
            let (_, cover) = *looks.entry(climate).or_insert_with(|| self.surfaces.look(ground, climate));
            object.model = *numbers.entry((object.model, cover)).or_insert_with(|| {
                models.push(ObjectModel { cover: cover.map(str::to_owned), ..self.presets.models[object.model as usize].clone() });
                models.len() as u32 - 1
            });
        }
        PlacedObjects { models, objects, soils: looks.into_iter().map(|(climate, (look, _))| (climate, look)).collect() }
    }

    fn cells(&self, area: &Area) -> Vec<Cell> {
        if !self.has_objects {
            return Vec::new();
        }
        cells_near(self.radius, area.centre().into(), area.corner() + (CELL + self.presets.reach()) / self.radius)
    }

    /// Gives the objects of `cell` that stand in `area` to `add`.
    fn fill(&self, ground: &Ground, area: &Area, cell: &Cell, add: &mut dyn FnMut(PlacedObject)) {
        let reach = self.presets.reach();
        let centre_distance = self.radius + ground.object_height(cell.up);
        let keep_out: Vec<&KeepOut> = self.keep_out.iter()
            .filter(|area| area.centre.distance(cell.up * centre_distance) <= 2.0 * CELL + reach + area.reach())
            .collect();
        for (point, id) in cell.points(&self.points, centre_distance) {
            let up = point.normalize();
            if !area.contains(up, reach) {
                continue;
            }
            let height = ground.object_height(up);
            if !cell.holds(up * (self.radius + height) - cell.up * centre_distance) {
                continue;
            }
            let seed = point_seed(cell.place, ground.object_tile_texel(up), id);
            self.fill_point(ground, up, height, seed, &keep_out, |object| {
                if area.contains(object.position.normalize(), 0.0) {
                    add(object);
                }
            });
        }
    }

    fn fill_point(&self, ground: &Ground, up: DVec3, height: f64, seed: u32, keep_out: &[&KeepOut], add: impl FnMut(PlacedObject)) {
        let soil = ground.object_soil(up);
        let normal = ground.object_normal(up, height, NORMAL_STEP);
        let slope = 1.0 - normal.dot(up);
        let [column, row] = soil.entry;
        // An entry with no kind of ground has the first preset on the first kind.
        let (preset, kind) = match self.entries[row * TABLE_SIDE + column] {
            (preset, Some(kind)) => (preset, kind),
            (_, None) => (0, 0),
        };
        let coast = self.coast_preset(kind, ground.object_elevation(up));
        let ice = self.sea.filter(|sea| sea.frozen).map(|sea| f64::from(sea.height)).filter(|ice| ice + ICE_EDGE >= height);
        let height = ice.unwrap_or(height);

        let site = Site { seed, ground: kind, preset, coast, height: height as f32, mask: soil.mask };
        let Some((group, group_seed)) = self.choose(&site, |offset| ground.object_bedrock(slope, offset, &soil)) else { return };
        let stand = Stand {
            up, distance: self.radius + height, normal, slope, mask: soil.mask, climate: soil.climate, on_ice: ice.is_some(), seed, group_seed,
            place_climate: soil.place_climate, keep_out,
        };
        self.spawn(&stand, group, |up| ground.object_height(up), add);
    }

    /// The preset that the coast adds at this height, which is not yet a step of the sum with the radius. Lower, only the
    /// ground cover has the preset of the coast.
    fn coast_preset(&self, kind: usize, height: f32) -> Option<usize> {
        let Coast { lowest, highest, blend } = self.coast;
        (self.sea.is_some() && height > lowest && height > highest && height < blend).then(|| self.ground_kinds[kind].coast)?
    }
}

/// The objects that `fill` gives for each part of the ground, in the order of the parts.
fn gather<T: Send + Sync>(parts: Vec<T>, fill: impl Fn(&T, &mut dyn FnMut(PlacedObject)) + Sync) -> Vec<PlacedObject> {
    parts.par_iter()
        .flat_map_iter(|part| {
            let mut objects = Vec::new();
            fill(part, &mut |object| objects.push(object));
            objects
        })
        .collect()
}

/// How often `fill` gives each key.
fn tally<T: Send + Sync, K: Eq + Hash + Send>(parts: Vec<T>, fill: impl Fn(&T, &mut dyn FnMut(K)) + Sync) -> HashMap<K, u64> {
    parts.par_iter()
        .fold(HashMap::new, |mut counts, part| {
            fill(part, &mut |key| *counts.entry(key).or_default() += 1);
            counts
        })
        .reduce(HashMap::new, |mut all, counts| {
            for (key, count) in counts {
                *all.entry(key).or_default() += count;
            }
            all
        })
}

/// The preset and the kind of ground of each entry of the climate, row by row. The kind is `None` if the body does not
/// have it.
fn entries(presets: &[Vec<u8>], kinds: &[Vec<usize>], preset_count: usize, kind_count: usize) -> Result<Vec<(usize, Option<usize>)>, String> {
    let lengths = [presets.iter().map(Vec::len).collect::<Vec<_>>(), kinds.iter().map(Vec::len).collect()];
    if lengths.iter().any(|lengths| *lengths != [TABLE_SIDE; TABLE_SIDE]) {
        return Err(format!("objectPresetLUT and brushIDLUT are not {TABLE_SIDE} x {TABLE_SIDE}"));
    }
    if kind_count == 0 {
        return Err("it has no kinds of ground".into());
    }
    presets.iter().flatten().zip(kinds.iter().flatten())
        .map(|(preset, kind)| match usize::from(*preset) {
            preset if preset < preset_count => Ok((preset, Some(*kind).filter(|kind| *kind < kind_count))),
            preset => Err(format!("objectPresetLUT has {preset}, but there are {preset_count} object presets")),
        })
        .collect()
}
