//! What a plant or a rock takes from the ground of a tech v5 body at its point: [`GroundV5::scatter_site`].
//!
//! It is the ground of [`GroundV5::at`] with the parts that only the rule of the objects reads: the total soil, the mix of the
//! soils around the point and the loose rock. The rule itself is in `planet::objects::v5`.

use glam::{DVec2, DVec3};

use super::super::mapping::pole_axes;
use super::super::tile_value;
use super::GroundV5;
use super::color::loose_rock;
use super::rock::{ROCK_MASK, Rock};
use super::settings::VARIANTS;

/// The numbers of the soils go from 0 to this, without it: the map has 4, counted from 1.
const SOIL_NUMBERS: usize = 5;

/// The image of rock that shows (`iExposedRockID`).
const BARE_ROCK_IMAGE: usize = VARIANTS + 1;
/// The image of soil: the game takes no slope, no soil of the place and the middle of its random numbers here, and that gives the
/// second one (`GetAverageSurfaceProperties`, `GetSoilVariant`).
const SOIL_IMAGE: usize = 1;

/// The image that the ground has at a point, by its set in [`GroundV5Settings`](super::GroundV5Settings).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::planet) enum GroundImage {
    /// Loose rock, or rock that shows.
    Rock { set: usize, image: usize },
    Soil { set: usize, image: usize },
}

/// The ground at the point of an object.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::planet) struct ScatterSite {
    /// Metres over the radius of the body, without the relief of the rock.
    pub height: f64,
    /// The same where a large object stands: soil that covers rock lies a little lower.
    pub stand: f64,
    /// In the axes of the body.
    pub normal: DVec3,
    /// 1 minus the upward part of the normal.
    pub slope: f64,
    /// The soil of the global map and of the tiles, 0 to 1.
    pub soil: f64,
    /// The soil of the tiles alone, that with the middle layer, and the middle layer. All are 0.5 on average.
    pub tile_soil: f64,
    pub local_soil: f64,
    pub middle_soil: f64,
    /// Small where rock shows.
    pub mask: f64,
    /// The size of the loose rocks, 0 to 1.
    pub stones: f64,
    /// Rock lies under the soil.
    pub covered_rock: bool,
    /// Rock shows.
    pub bare_rock: bool,
    /// The place of the kind of rock in `uniqueGeologySetGUIDs`, and how far its loose rock goes (`fScreeSpread`).
    pub rock: usize,
    pub scree_spread: f64,
    /// The set of images of that rock, and its place in the global maps of the colours.
    pub rock_set: usize,
    pub color_place: [f64; 2],
    /// Snow lies over it.
    pub image: GroundImage,
    /// How much of the ground around the point has the soil with each number.
    pub soils: [f64; SOIL_NUMBERS],
    /// The nearest texel of the map of the kinds of ground.
    pub texel: usize,
}

impl GroundV5 {
    pub(in crate::planet) fn scatter_site(&self, up: DVec3) -> ScatterSite {
        let point = self.at(up, 0.0);
        let (shape, soil, normal) = (&point.shape, &point.soil, point.normal);
        let [amount] = self.soil_amount.read(self.color_place(shape), 0.0);
        let [_, tile] = tile_value(&self.mapping, &self.cells, &self.tiles, &shape.base.spot, 0.0, |tile| &tile.data);
        let covered = point.rock == Rock::Covered;
        let set = self.rock_set(shape);
        let (soils, texel) = self.soils_around(shape.base.spot.global);
        let [first, second] = pole_axes(up);
        let bare_rock = matches!(point.rock, Rock::Shown { .. });
        let loose = loose_rock(&self.settings.rock_sets[set], soil, 0.0, 0.5);
        // Just under the limit the rock has no relief yet, so `bare_rock` is not set, but the ground already has its image (`IsBedrock`).
        let image = if soil.mask <= ROCK_MASK && !covered {
            GroundImage::Rock { set, image: BARE_ROCK_IMAGE }
        } else if loose > 0.0 {
            GroundImage::Rock { set, image: (loose * (VARIANTS - 1) as f64).round() as usize }
        } else {
            GroundImage::Soil { set: self.settings.soils[soil.number % self.settings.soils.len()].set, image: SOIL_IMAGE }
        };
        ScatterSite {
            height: shape.height,
            stand: if covered { point.height } else { shape.height },
            normal: first * normal.x + second * normal.y + up * normal.z,
            slope: 1.0 - normal.z,
            soil: (amount + 2.0 * (tile - 0.5)).clamp(0.0, 1.0),
            tile_soil: soil.tile,
            local_soil: soil.local,
            middle_soil: soil.middle,
            mask: soil.mask,
            stones: soil.size,
            covered_rock: covered,
            bare_rock,
            rock: shape.base.kinds.rock % self.settings.rocks.len(),
            scree_spread: self.settings.rock_sets[set].scree_spread.into(),
            rock_set: set,
            color_place: self.color_place(shape),
            image,
            soils,
            texel,
        }
    }

    /// The height without the relief of the rock, in metres over the radius of the body.
    pub(in crate::planet) fn soil_height(&self, up: DVec3) -> f64 {
        self.shape(up, 0.0).height
    }

    pub(in crate::planet) fn has_sea(&self) -> bool {
        self.has_sea
    }

    /// Humidity and temperature of the global map, 0 to 1.
    pub(in crate::planet) fn global_climate(&self, up: DVec3) -> [f64; 2] {
        let global = self.mapping.spot(up).global;
        self.climate.read(std::array::from_fn(|axis| global[axis] + 0.5 / self.mapping.cells[axis] as f64), 0.0)
    }

    /// A smooth mix of the 9 texels around, in the steps of 8 bits that the game keeps, and the nearest texel.
    fn soils_around(&self, uv: [f64; 2]) -> ([f64; SOIL_NUMBERS], usize) {
        let [width, height] = self.types.size;
        let at = DVec2::new(uv[0] * width as f64, uv[1] * height as f64);
        let near = (at + 0.5).floor();
        let texel = |right: f64, down: f64| {
            (near.y + down).clamp(0.0, (height - 1) as f64) as usize * width + (near.x + right).rem_euclid(width as f64) as usize
        };
        let parts = |off: f64| [0.5 * (0.5 - off).powi(2), 0.75 - off * off, 0.5 * (0.5 + off).powi(2)];
        let (across, below) = (parts(at.x - near.x), parts(at.y - near.y));
        let mut soils = [0.0; SOIL_NUMBERS];
        for (row, below) in below.into_iter().enumerate() {
            for (column, across) in across.into_iter().enumerate() {
                let [_, soil] = self.types.texels[texel(column as f64 - 1.0, row as f64 - 1.0)];
                soils[soil] += across * below;
            }
        }
        (soils.map(|part| (part.clamp(0.0, 1.0) * 255.0 + 0.5).floor() / 255.0), texel(0.0, 0.0))
    }
}
