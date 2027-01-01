//! The ground of a tech v5 body from close by: [`GroundV5::load`], then its height and its colour in a direction
//! ([`GroundV5::height`], [`GroundV5::color`]) or on the grid of an [`Area`].
//!
//! The global height map and the ground tiles are those of the older ground. New are a middle layer with a pattern of some metres and
//! the beaches (`relief`), rock that stands out of the soil (`rock`) and the colours (`color`). `settings` reads the numbers and
//! the names of the images, and `tiles` the tiles.
//!
//! The rule is that of the shader `PlanetTerrainV5` (WOR-4842). The height is checked against objects that the game put on
//! the ground, from a captured GPU frame (`tests`), and the baked colour against that of the game for its patches of 4 to 32 km
//! (WOR-4854). The colour of the layer of bare rock over it is read from the shader and not checked against the game.
//!
//! From close by the game puts an image of the ground on each small cell: `cells` says which one, `area_cells` puts them into the
//! package of an area, and the material shows them.
//!
//! The plants and the rocks that colour the ground from far away are not in `color`: [`GroundV5::point`] lays them over it, with [`FarCover`].
//!
//! What is not in the rule: rivers and ground that was shaped by hand.

mod area_cells;
mod cells;
mod color;
mod relief;
mod rock;
mod scatter;
mod settings;
#[cfg(test)]
mod tests;
mod tiles;

use std::sync::Mutex;

use glam::{DVec2, DVec3};
use rayon::prelude::*;
use starbreaker_dds::DdsFile;
use starbreaker_p4k::MappedP4k;

pub(in crate::planet) use area_cells::AreaCells;
pub(in crate::planet) use scatter::{GroundImage, ScatterSite};
pub use settings::GroundV5Settings;

use self::color::SNOW;
use self::relief::{CellKey, Corner, Shape, from_above};
use self::rock::Rock;
use self::settings::MIDDLE_LAYERS;
use self::tiles::{Tile, tile_files};
use super::map::Map;
use super::mapping::Mapping;
use super::processor::height_part;
use super::{Area, GroundColors, mean_color, splat_cells};
use crate::Error;
use crate::planet::images::{colors, height_values, map_values, read_dds};
use crate::planet::objects::{FarCover, Painted};
use crate::planet::{Planet, planet_error};

/// The numbers of the types map go in steps of this many of its 256 values.
const TYPE_STEP: u8 = 64;
/// Metres from the camera between which the plants and the rocks come into the colour of the ground. The program sets it for all bodies of planet tech v5
/// (`fDistantDrawDistClose`, with the constants of the shader `PlanetTerrainPixelShader_V5`).
pub(in crate::planet) const COVER_FADE: [f64; 2] = [160.0, 200.0];
/// Cells of the middle grid that are kept. Points next to each other are in the same few cells.
const KEPT_CELLS: usize = 4096;

/// The ground of a tech v5 body, ready to answer. It holds the images of all its tiles, about 1.5 GB.
pub struct GroundV5 {
    mapping: Mapping,
    settings: GroundV5Settings,
    has_sea: bool,
    height_scale: f64,
    negative_offset: f64,
    tile_height_scale: f64,
    /// 0 to 1.
    height: Map<1>,
    /// Humidity and temperature, 0 to 1.
    climate: Map<2>,
    /// The tile of each cell of the splat map, as a place in `tiles`, and the value of its offset.
    cells: Vec<(u8, u8)>,
    tiles: Vec<Tile>,
    types: Types,
    soil_amount: Map<1>,
    middle_images: Vec<MiddleImage>,
    /// The places in `middle_images` of the layers of each soil set.
    middle_places: Vec<[usize; MIDDLE_LAYERS]>,
    /// For each rock set the image on the sides and the one on the top.
    rock_images: Vec<[RockImage; 2]>,
    /// Linear RGB.
    soil_color: Map<3>,
    rock_color: Map<3>,
    /// The direction in which the ground flows, second axis first.
    flow: Map<2>,
    noise: Map<2>,
    gradient: Map<1>,
    last_cells: Vec<Mutex<Option<(CellKey, [Corner; 4])>>>,
}

/// The number of the rock and that of the soil in each texel.
struct Types {
    size: [usize; 2],
    texels: Vec<[usize; 2]>,
}

struct MiddleImage {
    height: Map<1>,
    data: Map<2>,
}

struct RockImage {
    height: Map<1>,
    /// Two masks for the colour.
    mask: Map<2>,
    gloss: Map<1>,
}

/// All that the rule says about a point.
struct Point {
    /// Metres over the radius of the body.
    height: f64,
    shape: Shape,
    soil: rock::Soil,
    normal: DVec3,
    rock: Rock,
}

impl GroundV5Settings {
    /// The most that the rock, the middle layer and the beach add to the height, in metres.
    pub(super) fn highest(&self) -> f64 {
        GroundV5::highest(self) + f64::from(self.projection.side_relief.max(self.projection.top_relief))
    }

    /// Metres between two texels of the finest height image at `up`.
    pub(super) fn finest_step(&self, p4k: &MappedP4k, radius: f64, up: DVec3) -> Result<f64, Error> {
        let middle = self.soil_sets.iter().flat_map(|set| &set.middle).map(|layer| (&layer.height, 0.5 * self.sphere.middle_scale));
        let middle = middle.filter(|_| self.sphere.middle_layer);
        let rock = self.rock_sets.iter().flat_map(|set| &set.images).map(|image| (&image.height, self.projection.scale));
        let mut finest = f64::INFINITY;
        for (path, scale) in middle.chain(rock) {
            let entry = p4k.entry_case_insensitive(path).ok_or_else(|| planet_error(path, "not in the game data"))?;
            let bytes = p4k.read(entry).map_err(|error| planet_error(path, error))?;
            let (_, rows) = DdsFile::headers_only(&bytes).map_err(|error| planet_error(path, error))?.dimensions(0);
            finest = finest.min(2.0 * radius * (1.0 + up.z.abs()) / ((radius / 32.0).floor() * f64::from(scale) * f64::from(rows)));
        }
        Ok(finest)
    }
}

impl GroundV5 {
    pub fn load(p4k: &MappedP4k, planet: &Planet) -> Result<Self, Error> {
        let mapping = Mapping::of(planet)?;
        let settings = planet.ground.v5.clone().ok_or_else(|| planet_error(&planet.container, "its ground is not of planet tech v5"))?;
        let surface = &planet.surface;
        let files = tile_files(p4k, planet)?;
        let (cells, tiles) = splat_cells(p4k, planet, &files, |tile| tile.load(p4k))?;

        let mut paths = Vec::new();
        let middle_places = settings.soil_sets.iter()
            .map(|set| set.middle.each_ref().map(|layer| {
                let path = (layer.height.as_str(), layer.data.as_str());
                paths.iter().position(|known| *known == path).unwrap_or_else(|| {
                    paths.push(path);
                    paths.len() - 1
                })
            }))
            .collect();
        let middle_images = paths.par_iter()
            .map(|(height, data)| Ok(MiddleImage { height: middle_heights(p4k, height)?, data: values(p4k, data)? }))
            .collect::<Result<_, Error>>()?;
        let rock_image = |image: &settings::RockImage| {
            let (size, texels) = block_heights(p4k, &image.height)?;
            Ok::<_, Error>(RockImage {
                height: repeating(&image.height, size, texels.into_iter().map(|height| [height]).collect(), 0.5)?,
                mask: color_map(p4k, &image.color, |[first, second, _]| [first, second])?,
                gloss: {
                    let bumps = read_dds(p4k, &image.bumps)?;
                    let gloss = bumps.decode_alpha_mip(0).map_err(|error| planet_error(&image.bumps, error))?;
                    repeating(&image.bumps, bumps.dimensions(0).into(), gloss.into_iter().map(|gloss| [f32::from(gloss) / 255.0]).collect(), 0.5)?
                },
            })
        };
        let rock_images = settings.rock_sets.par_iter()
            .map(|set| {
                let [side, top] = &set.images;
                Ok([rock_image(side)?, rock_image(top)?])
            })
            .collect::<Result<_, Error>>()?;

        let (heights, height_size) = height_values(p4k, &surface.height_map)?;
        let maps = &settings.maps;
        Ok(Self {
            mapping,
            has_sea: planet.ocean.is_some(),
            height_scale: planet.height_scale.into(),
            negative_offset: planet.height_negative_offset.into(),
            tile_height_scale: planet.ground.tile_height_scale.into(),
            height: repeating(&surface.height_map, height_size, heights.into_iter().map(|height| [height_part(height)]).collect(), 0.0)?,
            climate: values(p4k, &surface.climate_map)?,
            cells,
            tiles,
            types: Types::load(p4k, &maps.types)?,
            soil_amount: {
                let (values, size) = map_values(p4k, &maps.soil_amount)?;
                repeating(&maps.soil_amount, size, values.into_iter().map(|[amount, _]| [amount]).collect(), 0.5)?
            },
            middle_images,
            middle_places,
            rock_images,
            soil_color: color_map(p4k, &maps.soil_color, |color| color)?,
            rock_color: color_map(p4k, &maps.rock_color, |color| color)?,
            flow: {
                let image = read_dds(p4k, &maps.flow)?;
                let values = image.decode_signed_bc5_to_float_rg(0).map_err(|error| planet_error(&maps.flow, error))?
                    .ok_or_else(|| planet_error(&maps.flow, "the map is not BC5 with two signed channels"))?;
                repeating(&maps.flow, image.dimensions(0).into(), values.as_chunks::<2>().0.to_vec(), 0.5)?
            },
            noise: color_map(p4k, &maps.noise, |[first, second, _]| [first, second])?,
            gradient: color_map(p4k, &maps.gradient, |[red, _, _]| [red])?,
            last_cells: (0..KEPT_CELLS).map(|_| Mutex::new(None)).collect(),
            settings,
        })
    }

    /// The height of the ground over the radius of the body, in metres: [`super::Ground::height`].
    pub fn height(&self, direction: [f64; 3], step: f64) -> f64 {
        self.at(DVec3::from(direction).normalize(), step).height
    }

    /// The colour of the bare ground, linear RGB: [`super::Ground::color`].
    pub fn color(&self, direction: [f64; 3], step: f64) -> [f32; 3] {
        let up = DVec3::from(direction).normalize();
        self.color_at(up, &self.at(up, step), step)
    }

    /// [`Self::height`] of each point of `area`, in the order of [`Area::direction`].
    pub fn heights(&self, area: &Area) -> Vec<f32> {
        area.collect(|up| self.at(up, area.step()).height as f32)
    }

    /// [`Self::height`] and the mean colours of the ground around the point, for points that are `step` metres apart. For a fine step both are of the same
    /// point. `cover` is that of the same body.
    pub(in crate::planet) fn point(&self, cover: &FarCover, up: DVec3, step: f64) -> (f64, GroundColors) {
        let point = self.at(up, step);
        let fine = step <= self.mapping.texel(up, self.tile_texels());
        let [far, close, bare, stone, rock, [rock_shows, uncovered, _]] = if fine {
            self.all_colors(cover, up, &point, step)
        } else {
            mean_color(&self.mapping, self.tile_texels(), up, step, |up, step| self.all_colors(cover, up, &self.at(up, step), step))
        };
        (point.height, GroundColors { close, middle: close, far, bare, stone, rock, rock_shows, uncovered, ..GroundColors::default() })
    }

    fn tile_texels(&self) -> usize {
        self.tiles.iter().map(|tile| tile.height.rows()).max().unwrap_or(1)
    }

    fn at(&self, up: DVec3, step: f64) -> Point {
        let shape = self.shape(up, step);
        let soil = self.soil(&shape, step);
        let normal = self.normal(up, &shape, step);
        let (rock, relief) = self.rock(up, &shape, soil.mask, normal, step);
        Point { height: shape.height + normal.z * relief, shape, soil, normal, rock }
    }

    fn color_at(&self, up: DVec3, point: &Point, step: f64) -> [f32; 3] {
        self.color_of(up, &point.shape, &point.soil, point.normal, point.rock, step).to_array().map(|channel| channel as f32)
    }

    /// The colour that one sees from far away, with the plants, the same without them, and those under the images of the ground: the bare ground, loose rock and the
    /// layer of bare rock. The last one is also the colour of the cells with rock around the layer, with the image of the top there. The first number after them
    /// is 1 where the layer shows, and the second one the part of the ground that the plants leave.
    fn all_colors(&self, cover: &FarCover, up: DVec3, point: &Point, step: f64) -> [[f32; 3]; 6] {
        let cell = self.cell_number(up);
        let under = self.under_images(up, &point.shape, &point.soil, point.normal, cell, step);
        let (shows, place) = match point.rock {
            Rock::Shown { image, uv } => (1.0, (image, uv)),
            Rock::None | Rock::Covered => (0.0, (1, (from_above(up) * self.units() * f64::from(self.settings.projection.scale)).to_array())),
        };
        let rock = self.rock_color_of(up, &point.shape, place, step);
        let bare_ground = |color| (color, Painted { color: DVec3::ZERO, rest: 1.0 });
        let (close, painted) = if shows == 1.0 {
            bare_ground(rock)
        } else if self.has_snow(&point.shape, &point.soil, cell, step) {
            bare_ground(DVec3::splat(SNOW))
        } else {
            (under.baked(), cover.paint(self, up, self.site_of(up, point), under.stone, step))
        };
        let far = painted.color + close * painted.rest;
        [far, close, under.bare, under.stone, rock, DVec3::new(shows, painted.rest, 0.0)].map(|color| color.to_array().map(|channel| channel as f32))
    }
}

impl Types {
    fn load(p4k: &MappedP4k, path: &str) -> Result<Self, Error> {
        let image = read_dds(p4k, path)?;
        let texels = image.decode_rgba(0).map_err(|error| planet_error(path, error))?;
        let (width, height) = image.dimensions(0);
        // The game counts the soils of the map from 1. The first soil of a body is the one below its beaches.
        let texels = texels.as_chunks::<4>().0.iter().map(|[rock, soil, ..]| [usize::from(rock / TYPE_STEP), usize::from(soil / TYPE_STEP) + 1]).collect();
        Ok(Self { size: [width as usize, height as usize], texels })
    }

    /// The 9 texels around a place with their parts of a smooth mix, and the index of the nearest one.
    fn around(&self, uv: [f64; 2]) -> ([([usize; 2], f64); 9], usize) {
        let [width, height] = self.size;
        let at = DVec2::new(uv[0] * width as f64, uv[1] * height as f64);
        let near = (at + 0.5).floor();
        let (left, top) = (near.x as i64 - 1, near.y as i64 - 1);
        let columns: [usize; 3] = std::array::from_fn(|right| (left + right as i64).rem_euclid(width as i64) as usize);
        let rows: [usize; 3] = std::array::from_fn(|down| (top + down as i64).clamp(0, height as i64 - 1) as usize * width);
        let parts = |off: f64| [0.5 * (0.5 - off).powi(2), 0.75 - off * off, 0.5 * (0.5 + off).powi(2)];
        let (across, below) = (parts(at.x - near.x), parts(at.y - near.y));
        (std::array::from_fn(|index| (self.texels[rows[index / 3] + columns[index % 3]], across[index % 3] * below[index / 3])), rows[1] + columns[1])
    }
}

fn repeating<const N: usize>(path: &str, size: [u32; 2], texels: Vec<[f32; N]>, first_texel: f64) -> Result<Map<N>, Error> {
    Map::repeating(size, texels, first_texel).map_err(|reason| planet_error(path, reason))
}

/// Two channels, 0 to 1.
fn values(p4k: &MappedP4k, path: &str) -> Result<Map<2>, Error> {
    let (values, size) = map_values(p4k, path)?;
    repeating(path, size, values, 0.5)
}

/// Some channels of an image, linear.
fn color_map<const N: usize>(p4k: &MappedP4k, path: &str, channels: impl Fn([f32; 3]) -> [f32; N]) -> Result<Map<N>, Error> {
    let image = read_dds(p4k, path)?;
    let texels = image.decode_rgba(0).map_err(|error| planet_error(path, error))?;
    let colors = colors(texels.as_chunks::<4>().0, image.is_srgb());
    repeating(path, image.dimensions(0).into(), colors.as_chunks::<3>().0.iter().map(|color| channels(*color)).collect(), 0.5)
}

/// The size and the heights of an image with one channel, 0 to 1.
fn block_heights(p4k: &MappedP4k, path: &str) -> Result<([u32; 2], Vec<f32>), Error> {
    let image = read_dds(p4k, path)?;
    let heights = image.decode_bc4_to_float(0).map_err(|error| planet_error(path, error))?
        .ok_or_else(|| planet_error(path, "the height image is not BC4"))?;
    Ok((image.dimensions(0).into(), heights))
}

/// The heights of the middle layer. The game cuts them to whole steps of 1/255 before it filters them.
fn middle_heights(p4k: &MappedP4k, path: &str) -> Result<Map<1>, Error> {
    let (size, heights) = block_heights(p4k, path)?;
    repeating(path, size, heights.into_iter().map(|height| [whole_steps(height)]).collect(), 0.0)
}

/// The values of the image are sevenths and fifths of a step, so a small part of one keeps a whole step whole.
fn whole_steps(height: f32) -> f32 {
    (height * 255.0 + 0.01).floor() / 255.0
}
