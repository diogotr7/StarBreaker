//! A square of ground as a grid of points ([`Area`]), and what it costs in Blender ([`plan_area`]).

use glam::{DMat3, DVec3};
use rayon::prelude::*;
use serde::Serialize;
use starbreaker_p4k::MappedP4k;

use super::mapping::Mapping;
use super::rings::{FULL_RELIEF, ring_points};
use super::tiles::tile_files;
use crate::Error;
use crate::planet::{Planet, planet_error};

/// The most steps from one side of an area to the other: 16 million points. With the rings, Blender needs about 8.5 GB
/// for them. A choice, not game data.
const MAX_STEPS: u32 = 4000;
/// Bytes, measured in Blender 5.3.1, each scene opened and rendered once with Cycles. The package of a body with no area
/// needed 1.33 GB for Daymar and 1.43 for microTech. With an area: 3.55 GB for 6.3 million points of Daymar, 3.85 and 8.52 for
/// 6.6 and 19.6 million of microTech.
const BLENDER_MEMORY: f64 = 1.4e9;
const MEMORY_PER_POINT: f64 = 370.0;
/// The files of three areas of microTech: 43 to 44 bytes for each point, with the heights for a sea and the layers of the ground textures. Without these
/// layers it is 33 to 37. The images of the textures are not in it: 30 to 63 MB for these areas.
const FILE_PER_POINT: f64 = 44.0;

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

/// What an [`Area`] costs, with the rings around it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AreaCost {
    /// Points of the mesh: of the area and of the rings.
    pub points: u64,
    /// Metres between two points.
    pub step: f64,
    /// Metres between two texels of the finest height image of the ground at the centre: a smaller step shows nothing new.
    pub finest_step: f64,
    /// Bytes of main memory that Blender needs to open and render the ground.
    pub memory: u64,
    /// Bytes of the Blender file.
    pub file: u64,
    /// Why the area cannot be exported: it is over the limit.
    pub blocked: Option<String>,
}

impl Area {
    /// `centre` is a direction from the centre of the body, in its own axes. `width` is along the ground, in metres.
    /// The points are at most `step` metres apart.
    pub fn new(planet: &Planet, centre: [f64; 3], width: f64, step: f64) -> Result<Self, Error> {
        Self::around(planet.radius.into(), centre.into(), width, step).map_err(|reason| planet_error(&planet.container, reason))
    }

    /// The widest area that a body can have, in metres.
    pub fn widest(planet: &Planet) -> f64 {
        widest(planet.radius.into())
    }

    /// [`Self::new`] on a body of `radius`.
    pub(in crate::planet) fn around(radius: f64, centre: DVec3, width: f64, step: f64) -> Result<Self, String> {
        let centre = centre.try_normalize().ok_or_else(|| format!("{centre} is not a direction"))?;
        let widest = widest(radius);
        if !(width > 0.0 && width <= widest) {
            return Err(format!("an area {} km wide does not fit: the width is more than 0 and at most {:.0} km", width / 1000.0, widest / 1000.0));
        }
        // A step that came from the width by a division fits it, also when the last digit is off.
        let steps = (width / step - 1e-6).ceil().max(1.0);
        if !(step > 0.0 && steps < f64::from(u32::MAX)) {
            return Err(format!("a detail of {step} m does not fit an area {} km wide", width / 1000.0));
        }
        // At a pole, east is as at the longitude 0.
        let (sine, cosine) = centre.y.atan2(centre.x).sin_cos();
        let east = DVec3::new(-sine, cosine, 0.0);
        Ok(Self { radius, centre, east, north: centre.cross(east), width, steps: steps as u32 })
    }

    /// The direction of the centre from the centre of the body, in its own axes.
    pub fn centre(&self) -> [f64; 3] {
        self.centre.to_array()
    }

    /// Latitude and longitude of the centre in degrees. The longitude is `atan2(y, x)` in the axes of the body.
    pub fn place(&self) -> [f64; 2] {
        [self.centre.z.clamp(-1.0, 1.0).asin(), self.centre.y.atan2(self.centre.x)].map(f64::to_degrees)
    }

    /// From one side to the other along the ground, in metres.
    pub fn width(&self) -> f64 {
        self.width
    }

    /// East, north and up at the centre, as columns, in the axes of the body.
    pub(in crate::planet) fn axes(&self) -> DMat3 {
        DMat3::from_cols(self.east, self.north, self.centre)
    }

    /// Why the area cannot be exported: it has too many points.
    pub(in crate::planet) fn blocked(&self) -> Option<String> {
        (self.steps > MAX_STEPS).then(|| {
            let (wide, most) = (self.width / 1000.0, u64::from(MAX_STEPS + 1).pow(2) / 1_000_000);
            let fits = self.width / f64::from(MAX_STEPS);
            format!("an area {wide} km wide with a point each {:.2} m has {} million points, and at most {most} million fit. Take a detail of {fits:.2} m or more, or a smaller area",
                self.step(), self.points() / 1_000_000)
        })
    }

    /// Steps from one side of the grid to the other.
    pub(super) fn steps(&self) -> u32 {
        self.steps
    }

    /// The radius of the body.
    pub(super) fn radius(&self) -> f64 {
        self.radius
    }

    /// The angle from the centre of the grid to one of its sides, seen from the centre of the body.
    pub(super) fn half_angle(&self) -> f64 {
        self.width / self.radius / 2.0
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
        self.at([column, row].map(|index| self.line(index)))
    }

    /// The angle of a column or a row from the centre.
    pub(super) fn line(&self, index: u32) -> f64 {
        (f64::from(index) / f64::from(self.steps) - 0.5) * self.width / self.radius
    }

    /// The direction with these two angles from the centre, to the east and to the north.
    pub(super) fn at(&self, [east, north]: [f64; 2]) -> DVec3 {
        (self.centre + self.east * east.tan() + self.north * north.tan()).normalize()
    }

    /// The angle from the centre to a corner, seen from the centre of the body.
    pub(in crate::planet) fn corner(&self) -> f64 {
        (self.half_angle().tan() * std::f64::consts::SQRT_2).atan()
    }

    /// Whether a point in the direction `up` is inside, or at most `margin` metres outside.
    pub(in crate::planet) fn contains(&self, up: DVec3, margin: f64) -> bool {
        self.width_to(up) <= self.width + 2.0 * margin
    }

    /// The width that a square with this centre needs to have a point in the direction `up` inside. No square has a point
    /// of the other side of the body.
    pub(in crate::planet) fn width_to(&self, up: DVec3) -> f64 {
        let ahead = up.dot(self.centre);
        if ahead <= 0.0 {
            return f64::INFINITY;
        }
        2.0 * [self.east, self.north].map(|axis| (up.dot(axis) / ahead).atan().abs() * self.radius).into_iter().fold(0.0, f64::max)
    }

    /// No point within `angle` (less than a quarter turn) of the direction `up` needs a narrower square than this: [`Self::width_to`].
    pub(in crate::planet) fn least_width_to(&self, up: DVec3, angle: f64) -> f64 {
        let widths = [(self.east, self.north), (self.north, self.east)].map(|(axis, across)| {
            // The square counts the turn around the axis `across`. A step turns more the nearer it is to that axis.
            let turn = up.dot(axis).atan2(up.dot(self.centre)).abs();
            let from_axis = (1.0 - up.dot(across).powi(2)).max(0.0).sqrt();
            let step = if angle.sin() < from_axis { (angle.sin() / from_axis).asin() } else { std::f64::consts::PI };
            2.0 * (turn - step).max(0.0) * self.radius
        });
        widths[0].max(widths[1])
    }

    /// The square `width` metres wide around the same centre. Its grid has the same number of steps.
    pub(in crate::planet) fn with_width(&self, width: f64) -> Self {
        Self { width, ..self.clone() }
    }

    /// `answer` for each point.
    pub(super) fn collect<T: Send>(&self, answer: impl Fn(DVec3) -> T + Sync) -> Vec<T> {
        (0..self.side()).into_par_iter()
            .flat_map_iter(|row| { let answer = &answer; (0..self.side()).map(move |column| answer(self.up(column, row))) })
            .collect()
    }
}

/// The grid and its rings are one side of a cube around the body, a quarter of the way around it. The rings need the outer
/// half to go over into the smooth sphere.
fn widest(radius: f64) -> f64 {
    2.0 * FULL_RELIEF * radius
}

/// The area of [`Area::new`] and what it costs. It reads no image, so it is quick enough to follow a slider.
///
/// Without a `step` the area gets the finest one that fits. No step is finer than the height images of the game: that
/// would show nothing new.
pub fn plan_area(p4k: &MappedP4k, planet: &Planet, centre: [f64; 3], width: f64, step: Option<f64>) -> Result<(Area, AreaCost), Error> {
    let mapping = Mapping::of(planet)?;
    // To check the numbers before the tiles are read.
    let wanted = Area::new(planet, centre, width, step.unwrap_or(width))?;
    let finest_step = match &planet.ground.v5 {
        Some(settings) => settings.finest_step(p4k, mapping.radius, wanted.centre)?,
        None => {
            let sizes = tile_files(p4k, planet)?.iter().map(|tile| tile.height_size(p4k)).collect::<Result<Vec<u32>, Error>>()?;
            let rows = sizes.into_iter().max().ok_or_else(|| planet_error(&planet.container, "uniqueEcoSystemsGUIDs names no ground tile"))?;
            mapping.texel(wanted.centre, rows as usize)
        }
    };
    let area = Area::new(planet, centre, width, step.unwrap_or(width / f64::from(MAX_STEPS)).max(finest_step))?;
    let points = area.points() + ring_points(&area);
    let cost = AreaCost {
        points,
        step: area.step(),
        finest_step,
        memory: (BLENDER_MEMORY + MEMORY_PER_POINT * points as f64) as u64,
        file: (FILE_PER_POINT * points as f64) as u64,
        blocked: area.blocked(),
    };
    Ok((area, cost))
}
