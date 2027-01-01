//! The small cells of the ground of a tech v5 body: [`GroundV5::small_cell`], and the image of the ground on each ([`GroundV5::ground_on_cell`]).
//!
//! The game puts one image of the ground on each cell of about 2 m. The cells lie on the side of the cube around the body, and each has a
//! random number. The kind of the ground in the middle of the cell gives the image. The rule is that of WOR-4949.
//!
//! The images have the numbers of the game: those of the rock sets, then those of the soil sets, then snow ([`GroundV5Settings::images`]).

use glam::{DVec2, DVec3};

use super::GroundV5;
use super::color::{loose_rock, soil_image};
use super::relief::{Page, random};
use super::rock::Rock;
use super::settings::{GroundV5Settings, ROCK_VARIANTS, VARIANTS};

/// The game counts the small cells of the ground in 16 bits.
const CELL_NUMBERS: f64 = 65536.0;
/// `fSnowRoughness`, a constant of the shader.
const SNOW_ROUGHNESS: f64 = 0.4;
/// From this amount of soil on the snow has its second image (`GetSnowTextureIndexV5`).
const DEEP_SNOW: f64 = 0.5;

/// What the material does with an image of the ground. The package has them in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::planet) enum ImageClass {
    /// The game does not turn it.
    Sand,
    /// Soil and loose rock.
    Loose,
    /// Rock that shows, with the colour of the layer of bare rock.
    Rock,
    Snow,
}

/// An image of the ground.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Image<'a> {
    /// The P4k path of its colours.
    pub path: &'a str,
    pub class: ImageClass,
    /// The roughness of its material where the image has no rock and where it is all rock. That of its smoothness comes on top.
    pub roughness: [f64; 2],
}

/// How the game looks at a cell: along the direction in which its ground looks most.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum View {
    Above = 0,
    /// Along the second axis of the pole mapping, and along the first.
    AlongV = 1,
    AlongU = 2,
}

/// The ground on a small cell. The images are places in [`GroundV5Settings::images`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Cell {
    pub image: usize,
    pub view: View,
    /// Bare rock shows in the middle of the cell.
    pub is_rock: bool,
    /// The image that the game takes where the layer of bare rock shows and no cell around has rock.
    pub under_rock: usize,
}

impl GroundV5Settings {
    /// The images of the ground from close by, by their number.
    pub(super) fn images(&self) -> Vec<Image<'_>> {
        // The shader takes the soil around the point here. All sets of the game have the same number.
        let soil = self.soil_sets.first().map_or(0.0, |set| f64::from(set.least_roughness));
        let rocks = self.rock_sets.iter().flat_map(|set| {
            let [least, most] = set.roughness.map(f64::from);
            set.ground.iter().enumerate().map(move |(index, path)| {
                if index < VARIANTS {
                    Image { path, class: ImageClass::Loose, roughness: [soil, 0.5 * (f64::from(set.scree_roughness) + soil)] }
                } else {
                    Image { path, class: ImageClass::Rock, roughness: [0.5 * (least + most); 2] }
                }
            })
        });
        let soils = self.soil_sets.iter().flat_map(|set| {
            let class = if set.sand { ImageClass::Sand } else { ImageClass::Loose };
            set.ground.iter().map(move |path| Image { path, class, roughness: [set.least_roughness.into(); 2] })
        });
        let snow = self.snow.iter().map(|path| Image { path, class: ImageClass::Snow, roughness: [SNOW_ROUGHNESS; 2] });
        rocks.chain(soils).chain(snow).collect()
    }

    fn soil_image(&self, set: usize, image: usize) -> usize {
        self.rock_sets.len() * ROCK_VARIANTS + set * VARIANTS + image
    }

    fn snow_image(&self, image: usize) -> usize {
        self.soil_image(self.soil_sets.len(), 0) + image
    }
}

impl GroundV5 {
    /// Metres of a small cell: about 2, and a power of two of them fits on half a side of the cube.
    pub(super) fn small_cell(&self) -> f64 {
        small_cell(self.mapping.radius)
    }

    /// The number of the small cell at `up`, for its random numbers.
    pub(super) fn cell_number(&self, up: DVec3) -> DVec2 {
        cell_number(Page::of(up, self.mapping.radius).small_cells(self.small_cell()))
    }

    /// The ground on the cell with its middle at `up` and this number (`GetSurfaceProperties`): snow, bare rock, loose rock or soil. `step` is as for
    /// [`GroundV5::at`].
    pub(super) fn ground_on_cell(&self, up: DVec3, number: DVec2, step: f64) -> Cell {
        let point = self.at(up, step);
        let (shape, soil) = (&point.shape, &point.soil);
        let settings = &self.settings;
        let set = self.rock_set(shape);
        let randoms = random(number);
        let slope = 1.0 - point.normal.z;
        let rock_image = |image: usize| set * ROCK_VARIANTS + image;

        let is_rock = matches!(point.rock, Rock::Shown { .. });
        let loose = loose_rock(&settings.rock_sets[set], soil, slope, randoms[0]);
        let image = if let Rock::Shown { image, uv } = point.rock {
            // Smooth rock, or rough.
            let [gloss] = self.rock_images[set][image].gloss.read(uv, 0.0);
            rock_image(VARIANTS + usize::from(gloss <= 0.5))
        } else if self.has_snow(shape, soil, number, step) {
            settings.snow_image(usize::from(soil.local > DEEP_SNOW).min(settings.snow.len() - 1))
        } else if loose > 0.0 {
            rock_image((loose * (VARIANTS - 1) as f64).round() as usize)
        } else {
            let set = settings.soils[soil.number % settings.soils.len()].set;
            settings.soil_image(set, soil_image(soil, slope, randoms).round() as usize)
        };
        Cell { image, view: view(point.normal), is_rock, under_rock: rock_image(ROCK_VARIANTS - 1) }
    }
}

/// `DeriveGroundCellProjectionDir`. `normal` is in the axes of the pole mapping.
fn view(normal: DVec3) -> View {
    let [u, v, up] = normal.abs().to_array();
    if up >= u.max(v) {
        View::Above
    } else if v >= u {
        View::AlongV
    } else {
        View::AlongU
    }
}

pub(super) fn small_cell(radius: f64) -> f64 {
    radius * (-(radius / 2.0).log2().round()).exp2()
}

/// The number of a cell, for its random numbers ([`super::relief::random`]). `cell` is from [`Page::small_cells`].
pub(super) fn cell_number(cell: DVec2) -> DVec2 {
    let cell = cell.floor();
    cell - (cell / CELL_NUMBERS).floor() * CELL_NUMBERS
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The numbers come from `frame.py` of WOR-4949, which is checked against a GPU frame on two sides of the cube.
    #[test]
    fn a_cell_has_the_number_of_the_game_on_each_side_of_the_cube() {
        let radius = 1e6;
        for (up, wanted) in [
            ([0.9, 0.23, -0.31], [2912.0, 16019.0]),
            ([-0.9, 0.23, -0.31], [62623.0, 16019.0]),
            ([0.13, 0.8, 0.31], [45875.0, 6553.0]),
            ([0.13, -0.8, 0.31], [19660.0, 6553.0]),
            ([0.21, 0.37, 0.9], [56797.0, 18932.0]),
            ([0.21, 0.37, -0.9], [8738.0, 18932.0]),
        ] {
            let up = DVec3::from(up).normalize();
            let page = Page::of(up, radius);
            let place = page.small_cells(small_cell(radius));
            assert_eq!(cell_number(place).to_array(), wanted, "{up}");
            // The middle of the cell is in the same cell, at most 1.4 m away.
            let middle = Page::in_small_cell(page.side(), place.floor(), small_cell(radius));
            assert_eq!(middle.small_cells(small_cell(radius)).floor(), place.floor(), "{up}");
            assert!((middle.up(radius) - up).length() * radius < 1.4, "{up}");
        }
    }

    #[test]
    fn a_cell_is_seen_from_where_its_ground_looks() {
        let views = [[0.1, -0.2, 0.9], [0.1, -0.9, 0.2], [-0.8, 0.3, 0.5]].map(|normal| view(DVec3::from(normal)));
        assert_eq!(views, [View::Above, View::AlongV, View::AlongU]);
    }
}
