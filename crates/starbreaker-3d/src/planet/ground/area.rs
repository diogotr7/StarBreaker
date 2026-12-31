//! A square of ground as a grid of points ([`Area`]), and what it costs in Blender ([`area_cost`]).

use std::f64::consts::PI;

use glam::DVec3;
use rayon::prelude::*;
use serde::Serialize;
use starbreaker_p4k::MappedP4k;

use super::mapping::Mapping;
use super::tiles::tile_files;
use crate::Error;
use crate::planet::{Planet, planet_error};

/// Bytes, measured in Blender 5.3.1 with height meshes of 1, 4 and 16 million points, each saved, opened and rendered
/// once with Cycles (WOR-4741): 1.2, 2.1 and 5.4 GB of memory, and files of 29, 116 and 479 MB.
const BLENDER_MEMORY: f64 = 0.92e9;
const MEMORY_PER_POINT: f64 = 280.0;
const FILE_PER_POINT: f64 = 30.0;

/// A square area of a body with a grid of points on it.
#[derive(Debug, Clone, PartialEq)]
pub struct Area {
    radius: f64,
    centre: DVec3,
    east: DVec3,
    north: DVec3,
    width: f64,
    /// Steps from one side to the other.
    steps: u32,
}

/// What an [`Area`] costs.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct AreaCost {
    pub points: u64,
    /// Metres between two points.
    pub step: f64,
    /// Metres between two texels of the ground tiles at the centre: a smaller step shows nothing new.
    pub finest_step: f64,
    /// Bytes of main memory that Blender needs to open and render the ground.
    pub memory: u64,
    /// Bytes of the Blender file.
    pub file: u64,
}

impl Area {
    /// `centre` is a direction from the centre of the body, in its own axes. `width` is along the ground, in metres.
    /// The points are at most `step` metres apart.
    pub fn new(planet: &Planet, centre: [f64; 3], width: f64, step: f64) -> Result<Self, Error> {
        let fail = |reason: String| planet_error(&planet.container, reason);
        let radius = f64::from(planet.radius);
        let centre = DVec3::from(centre).try_normalize().ok_or_else(|| fail(format!("{centre:?} is not a direction")))?;
        // A quarter of the way around the body is one side of a cube around it. A wider grid folds.
        let widest = PI / 2.0 * radius;
        if !(width > 0.0 && width <= widest) {
            return Err(fail(format!("an area of {width} m does not fit: the width is more than 0 and at most {widest:.0} m")));
        }
        let steps = (width / step).ceil();
        if !(step > 0.0 && steps < f64::from(u32::MAX)) {
            return Err(fail(format!("a step of {step} m does not fit an area of {width} m")));
        }
        // At a pole, east is as at the longitude 0.
        let (sine, cosine) = centre.y.atan2(centre.x).sin_cos();
        let east = DVec3::new(-sine, cosine, 0.0);
        Ok(Self { radius, centre, east, north: centre.cross(east), width, steps: steps as u32 })
    }

    /// Points on one side of the grid.
    pub fn side(&self) -> u32 {
        self.steps + 1
    }

    pub fn points(&self) -> u64 {
        u64::from(self.side()).pow(2)
    }

    /// Metres between two points, at the centre.
    pub fn step(&self) -> f64 {
        self.width / f64::from(self.steps)
    }

    /// The direction of a point from the centre of the body. The points go row by row: the columns go east and the
    /// rows go north.
    pub fn direction(&self, column: u32, row: u32) -> [f64; 3] {
        self.up(column, row).to_array()
    }

    fn up(&self, column: u32, row: u32) -> DVec3 {
        let along = |index: u32| (((f64::from(index) / f64::from(self.steps)) - 0.5) * self.width / self.radius).tan();
        (self.centre + self.east * along(column) + self.north * along(row)).normalize()
    }

    /// `answer` for each point.
    pub(super) fn collect<T: Send>(&self, answer: impl Fn(DVec3) -> T + Sync) -> Vec<T> {
        (0..self.side()).into_par_iter()
            .flat_map_iter(|row| { let answer = &answer; (0..self.side()).map(move |column| answer(self.up(column, row))) })
            .collect()
    }
}

/// What the area of [`Area::new`] costs. It reads no image, so it is quick enough to follow a slider.
pub fn area_cost(p4k: &MappedP4k, planet: &Planet, centre: [f64; 3], width: f64, step: f64) -> Result<AreaCost, Error> {
    let mapping = Mapping::of(planet)?;
    let area = Area::new(planet, centre, width, step)?;
    let sizes = tile_files(p4k, planet)?.iter().map(|tile| tile.height_size(p4k)).collect::<Result<Vec<u32>, Error>>()?;
    let rows = sizes.into_iter().max().ok_or_else(|| planet_error(&planet.container, "uniqueEcoSystemsGUIDs names no ground tile"))?;
    let points = area.points();
    Ok(AreaCost {
        points,
        step: area.step(),
        finest_step: mapping.texel(area.centre, rows as usize),
        memory: (BLENDER_MEMORY + MEMORY_PER_POINT * points as f64) as u64,
        file: (FILE_PER_POINT * points as f64) as u64,
    })
}
