//! The ground of a tech v4 body from close by: [`Ground::load`], then its height and its colour in a direction
//! ([`Ground::height`], [`Ground::color`]) or on the grid of an [`Area`] ([`Ground::heights`], [`Ground::colors`]).
//!
//! The global maps have a texel every few kilometres. The game puts ground tiles of a few kilometres on top of
//! them: a splat map names a tile for each of its cells, and each point is a mix of the tiles of the four cells
//! around it. `mapping` says where a point falls, `tiles` reads the files of the tiles, `map` filters an image,
//! `area` has the grid and what it costs, `rings` the ground around it, `processor` the same ground in the numbers that
//! decide where objects stand.
//!
//! The rule is that of the shader `PlanetTerrain` (WOR-4736). The height is checked against the places of the system
//! files, which stand on the ground: `tests/planet_ground.rs`. The colour and the bedrock are checked against GPU
//! frames from 1 km over microTech and Daymar (WOR-4743), not between 22.8 and 30 degrees of latitude, where the two
//! mappings of the tiles mix.
//!
//! The colour also depends on the distance from the camera ([`GroundColors`], `textures`): checked against GPU frames of
//! microTech at eye height, on sand and on snow (WOR-4847).
//! A tech v5 body has another rule ([`GroundV5`]). [`BodyGround`] is the ground of either kind.
//!
//! What is not in the rule: rivers, the ground that was shaped by hand (`geometryModifiers`) and the holes under
//! cities and caves (`areas`), the ground textures nearer than 300 m, which the material puts on (`texture_atlas`), and the far colour table, which the game
//! mixes in from 1 to 3 km on.

mod area;
mod body;
pub(super) mod guid_files;
mod map;
mod mapping;
mod processor;
mod rings;
#[cfg(test)]
pub(super) mod tests;
mod texture_atlas;
mod textures;
mod tiles;
mod v5;

use glam::DVec3;
use rayon::prelude::*;
use serde::Serialize;
use starbreaker_dds::DdsFile;
use starbreaker_p4k::MappedP4k;

pub use area::{Area, AreaCost, plan_area};
pub use body::BodyGround;
pub use v5::{GroundV5, GroundV5Settings};
pub(super) use v5::{AreaCells, COVER_FADE, GroundImage, ScatterSite};
pub(super) use mapping::longitude_latitude_uv;
pub(super) use rings::{AreaMesh, FULL_RELIEF, Faces, NO_RELIEF};
pub(super) use texture_atlas::AreaTextures;
pub(super) use textures::TEXTURE_FADE;

use self::map::{Map, mix};
use self::mapping::{Mapping, Spot, TilePlace, equator_axes, pole_axes};
use self::processor::{Blocks, height_part, ice};
use self::textures::{Breakup, GroundTextures};
use self::tiles::{Tile, tile_files};
use super::images::{colors, height_values, map_values, read_dds};
use super::{ColorTable, Planet, PlanetTech, middle_colors, planet_error};
use crate::Error;

/// Metres from the lowest to the highest value of the height image of a tile (`ecosystem_material_hscale`).
const TILE_HEIGHT_RANGE: f64 = 2000.0;
/// The shader asks the colour tables for level 1, and the sampler takes off a half.
const TABLE_LEVEL: f64 = 0.5;
/// `BedrockHumidityStr`: a dry tile has no bedrock.
const BEDROCK_HUMIDITY: f64 = 1.4;
/// The most colours along the way to the next point that count for the colour of a point. Chosen.
const MOST_COLORS: f64 = 4.0;
/// The ground is bedrock from this value of its mask on.
const BEDROCK_MASK: f64 = 0.01;

/// What the planet data says about the ground tiles.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GroundSettings {
    /// `uniqueEcoSystemsGUIDs`: the GUID of each tile. The splat map has the place in this list.
    pub tiles: Vec<String>,
    /// `globalSplatXY`: cells of the splat map, across and down.
    pub splat_size: [u32; 2],
    /// `fFractalScale`: cells of the splat map on one tile.
    pub fractal_scale: f32,
    /// `fGScale`, a factor on the height of the tiles.
    pub tile_height_scale: f32,
    /// `bRandomOffsetsIn2D`.
    pub offsets_in_2d: bool,
    /// How much the tiles change the climate of the body, of 255.
    pub humidity_influence: f32,
    pub temperature_influence: f32,
    /// `fBedrockSlopeCutoff`: 1 minus the upward part of the normal where bedrock starts.
    pub bedrock_slope: f32,
    /// `groundLayers`: the textures of the ground, as the planet data names them.
    pub textures: Vec<String>,
    /// `groundTexIDLUT`: a row for each temperature. The low 5 bits are a place in `textures`. Not in a report, for its size.
    #[serde(skip)]
    pub texture_table: Vec<Vec<u8>>,
    /// What only a tech v5 body has.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub v5: Option<GroundV5Settings>,
}

/// The mean colour of a piece of ground, linear RGB, at three distances from the camera. Between them the game mixes: `close` goes
/// over to `middle` where the middle colour table comes in, and both go over to `far` where the ground texture goes away.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GroundColors {
    /// The near colour table under the ground texture.
    pub close: [f32; 3],
    /// The near and the middle table under the ground texture.
    pub middle: [f32; 3],
    /// The near and the middle table.
    pub far: [f32; 3],
    /// The near table alone.
    pub bare: [f32; 3],
    /// What the texture depends on, not a colour: the humidity and the temperature of the soil, 0 to 1, and how far the ground is over the edge of
    /// bedrock. It is bedrock from 0 on.
    pub soil: [f32; 3],
    /// Not a colour: the smoothness of the near table, the same with the middle table mixed in, which has none, and 0.
    pub gloss: [f32; 3],
    /// For a tech v5 body: under images of loose rock, and under those of rock that shows.
    pub stone: [f32; 3],
    pub rock: [f32; 3],
    /// How much of the ground is the layer of bare rock of a tech v5 body, 0 to 1.
    pub rock_shows: f32,
    /// How much of the ground of a tech v5 body one sees between the plants and the rocks in `far`, 0 to 1.
    pub uncovered: f32,
}

/// The ground of a tech v4 body, ready to answer. It holds the images of all its tiles, up to about 0.7 GB.
pub struct Ground {
    mapping: Mapping,
    height_scale: f64,
    negative_offset: f64,
    tile_height_scale: f64,
    /// How much the humidity and the temperature of a tile count.
    influence: [f64; 2],
    bedrock_slope: f64,
    /// 0 to 1.
    height: Map<1>,
    /// Humidity and temperature, 0 to 1.
    climate: Map<2>,
    /// The tile of each cell of the splat map, as a place in `tiles`, and the value of its offset.
    cells: Vec<(u8, u8)>,
    tiles: Vec<Tile>,
    /// Linear RGB and gloss.
    near_colors: Map<4>,
    bedrock_colors: Map<4>,
    /// Linear RGB and how much of the ground it covers.
    middle_colors: Map<4>,
    textures: GroundTextures,
    breakup: Breakup,
    /// The climate map again, as the processor reads it.
    footing_climate: Blocks,
    /// The height of the sea level over the radius, where the sea is ice.
    ice: Option<f32>,
}

impl Planet {
    /// Why the body has no [`BodyGround`] and no [`Area`], or `None` when it has.
    pub fn ground_block(&self) -> Option<&'static str> {
        if self.gas_giant {
            Some("a gas giant has no ground")
        } else if self.hemisphere_mapping {
            Some("its ground has the hemisphere mapping, which is not supported")
        } else {
            None
        }
    }
}

/// Fails for a body whose ground does not follow the rule.
fn check(planet: &Planet) -> Result<(), Error> {
    planet.ground_block().map_or(Ok(()), |reason| Err(planet_error(&planet.container, reason)))
}

/// Fails for a body that has the newer ground. [`Ground`] and the objects on it are those of the older one.
pub(super) fn check_v4(planet: &Planet) -> Result<(), Error> {
    match planet.tech {
        PlanetTech::V4 => Ok(()),
        PlanetTech::V5 => Err(planet_error(&planet.container, "its ground and its objects are of planet tech v5, which has other rules")),
    }
}

/// How far from the centre of the body the ground can be at most, in metres: no map has more.
pub(super) fn highest_ground(planet: &Planet) -> Result<f64, Error> {
    check(planet)?;
    let above = (1.0 - f64::from(planet.height_negative_offset)) * f64::from(planet.height_scale) + planet.ground.v5.as_ref().map_or(0.0, GroundV5Settings::highest);
    Ok(f64::from(planet.radius) + above + TILE_HEIGHT_RANGE / 2.0 * f64::from(planet.ground.tile_height_scale))
}

impl Mapping {
    fn of(planet: &Planet) -> Result<Self, Error> {
        check(planet)?;
        let ground = &planet.ground;
        let cells = ground.splat_size.map(|cells| cells as usize);
        let tiles = cells[1] as f64 / f64::from(ground.fractal_scale);
        if cells[0] == 0 || !(tiles.is_finite() && tiles > 0.0) {
            return Err(planet_error(&planet.container, format!("globalSplatXY is {cells:?} and fFractalScale is {}", ground.fractal_scale)));
        }
        Ok(Self { radius: planet.radius.into(), cells, tiles, offsets_in_2d: ground.offsets_in_2d })
    }
}

impl Ground {
    pub fn load(p4k: &MappedP4k, planet: &Planet) -> Result<Self, Error> {
        let mapping = Mapping::of(planet)?;
        check_v4(planet)?;
        let surface = &planet.surface;
        let files = tile_files(p4k, planet)?;
        let (cells, tiles) = splat_cells(p4k, planet, &files, |tile| tile.load(p4k))?;

        let (heights, height_size) = height_values(p4k, &surface.height_map)?;
        let (climate, climate_size) = map_values(p4k, &surface.climate_map)?;
        let heights = heights.into_iter().map(|height| [height_part(height)]).collect();
        let bad = |path: &str| { let path = path.to_owned(); move |reason: String| planet_error(path, reason) };
        Ok(Self {
            mapping,
            height_scale: planet.height_scale.into(),
            negative_offset: planet.height_negative_offset.into(),
            tile_height_scale: planet.ground.tile_height_scale.into(),
            influence: [planet.ground.humidity_influence, planet.ground.temperature_influence].map(|part| f64::from(part) / 255.0),
            bedrock_slope: planet.ground.bedrock_slope.into(),
            height: Map::repeating(height_size, heights, 0.0).map_err(bad(&surface.height_map))?,
            climate: Map::repeating(climate_size, climate, 0.5).map_err(bad(&surface.climate_map))?,
            cells,
            tiles,
            near_colors: color_map(&planet.near_colors),
            bedrock_colors: color_map(&planet.bedrock_colors),
            middle_colors: color_map(&middle_colors(p4k, planet)?),
            textures: GroundTextures::load(p4k, planet)?,
            breakup: Breakup::load(p4k)?,
            footing_climate: Blocks::load(p4k, &surface.climate_map)?,
            ice: ice(planet),
        })
    }

    /// The height of the ground over the radius of the body, in metres. `direction` is from the centre of the body,
    /// in its own axes. `step` is the distance to the next point in metres: the answer is the average of about that much
    /// ground. 0 gives the finest detail.
    pub fn height(&self, direction: [f64; 3], step: f64) -> f64 {
        self.height_at(DVec3::from(direction).normalize(), step)
    }

    /// The colours of the bare ground. `direction` and `step` are those of [`Self::height`].
    pub fn color(&self, direction: [f64; 3], step: f64) -> GroundColors {
        self.color_at(DVec3::from(direction).normalize(), step)
    }

    /// [`Self::height`] of each point of `area`, in the order of [`Area::direction`].
    pub fn heights(&self, area: &Area) -> Vec<f32> {
        area.collect(|up| self.height_at(up, area.step()) as f32)
    }

    /// [`Self::color`] of each point of `area`, in the order of [`Area::direction`].
    pub fn colors(&self, area: &Area) -> Vec<GroundColors> {
        area.collect(|up| self.color_at(up, area.step()))
    }

    /// The mean colours of the ground around a point, for points that are `step` metres apart. Steep places are bedrock, and
    /// they are gone in the mean of the slope. So a wide step takes the mean of the colours and not the colour of the mean.
    pub(super) fn mean_color(&self, up: DVec3, step: f64) -> GroundColors {
        let texels = self.tiles.iter().map(|tile| tile.normal.rows()).max().unwrap_or(1);
        let [close, middle, far, bare, soil, gloss] = mean_color(&self.mapping, texels, up, step, |up, step| {
            let GroundColors { close, middle, far, bare, soil, gloss, .. } = self.color_at(up, step);
            [close, middle, far, bare, soil, gloss]
        });
        GroundColors { close, middle, far, bare, soil, gloss, ..GroundColors::default() }
    }

    fn height_at(&self, up: DVec3, step: f64) -> f64 {
        let spot = self.mapping.spot(up);
        let [global] = self.global(&self.height, spot.global, step);
        let [tile] = self.tile_value(&spot, step, |tile| &tile.height);
        (global - self.negative_offset) * self.height_scale + (tile - 0.5) * TILE_HEIGHT_RANGE * self.tile_height_scale
    }

    fn color_at(&self, up: DVec3, step: f64) -> GroundColors {
        let spot = self.mapping.spot(up);
        // The climate map is read half a cell of the splat map further (WOR-4743).
        let half_cell = |axis: usize| 0.5 / self.mapping.cells[axis] as f64;
        let global = self.global(&self.climate, [spot.global[0] + half_cell(0), spot.global[1] + half_cell(1)], step);
        let local = self.tile_value(&spot, step, |tile| &tile.climate);
        let climate: [f64; 2] = std::array::from_fn(|axis| (global[axis] + (local[axis] - 0.5) * self.influence[axis]).clamp(0.0, 1.0));
        let bedrock = over_bedrock_edge(self.slope(up, &spot, step), self.bedrock_slope, local[0]);
        let read = |table: &Map<4>| {
            let [red, green, blue, rest] = table.read(climate, TABLE_LEVEL);
            ([red, green, blue], rest)
        };
        let (texture, near, far, gloss) = if bedrock >= 0.0 {
            let (color, gloss) = read(&self.bedrock_colors);
            (self.textures.bedrock(), color, color, [gloss; 2])
        } else {
            let ((near, gloss), (middle, cover)) = (read(&self.near_colors), read(&self.middle_colors));
            let share = self.breakup.share(cover, self.breakup.at(&spot.pole, step));
            (self.textures.soil(climate), near, mix(near, middle, share), [gloss, gloss * (1.0 - share)])
        };
        let soil = [climate[0], climate[1], bedrock];
        let gloss = [gloss[0], gloss[1], 0.0];
        let [close, middle, far, bare, soil, gloss] = [texture.over(near), texture.over(far), far, near, soil, gloss].map(|numbers| numbers.map(|number| number as f32));
        GroundColors { close, middle, far, bare, soil, gloss, ..GroundColors::default() }
    }

    fn global<const N: usize>(&self, map: &Map<N>, uv: [f64; 2], step: f64) -> [f64; N] {
        let texel = std::f64::consts::PI * self.mapping.radius / map.rows() as f64;
        map.read_average(uv, step / texel)
    }

    /// The mix of the tiles around the point.
    fn tile_value<const N: usize>(&self, spot: &Spot, step: f64, map: impl Fn(&Tile) -> &Map<N>) -> [f64; N] {
        tile_value(&self.mapping, &self.cells, &self.tiles, spot, step, map)
    }

    /// The same in one of the two mappings.
    fn cells_value<const N: usize>(&self, spot: &Spot, place: &TilePlace, step: f64, map: impl Fn(&Tile) -> &Map<N>) -> [f64; N] {
        cells_value(&self.mapping, &self.cells, &self.tiles, spot, place, step, map)
    }

    /// 1 minus the upward part of the normal of the tiles.
    fn slope(&self, up: DVec3, spot: &Spot, step: f64) -> f64 {
        // The two mappings have other axes, so their normals mix as directions in space.
        let side = |place: &TilePlace, [first, second]: [DVec3; 2]| {
            let [along_second, along_first] = self.cells_value(spot, place, step, |tile| &tile.normal);
            first * along_first + second * along_second
        };
        let side = match spot.pole_part {
            0.0 => side(&spot.equator, equator_axes(up)),
            1.0 => side(&spot.pole, pole_axes(up)),
            part => side(&spot.equator, equator_axes(up)).lerp(side(&spot.pole, pole_axes(up)), part),
        };
        1.0 - (1.0 - side.length_squared()).max(0.0).sqrt()
    }
}

/// The means of the `N` colours around a point: [`Ground::mean_color`]. The tiles have `texels` from side to side.
fn mean_color<const N: usize>(mapping: &Mapping, texels: usize, up: DVec3, step: f64, colors_at: impl Fn(DVec3, f64) -> [[f32; 3]; N]) -> [[f32; 3]; N] {
    let side = (step / mapping.texel(up, texels)).ceil().clamp(1.0, MOST_COLORS);
    let (right, down) = up.any_orthonormal_pair();
    let count = side as usize;
    let beside = |index: usize| ((index as f64 + 0.5) / side - 0.5) * step / mapping.radius;
    let mut sum = [[0.0; 3]; N];
    for place in 0..count * count {
        let colors = colors_at((up + right * beside(place % count) + down * beside(place / count)).normalize(), step / side);
        sum.as_flattened_mut().iter_mut().zip(colors.as_flattened()).for_each(|(sum, channel)| *sum += channel / (side * side) as f32);
    }
    sum
}

/// The cells of the splat map, as [`Ground`] has them, and the tiles that they use. `files` has the tiles by their number.
fn splat_cells<F: Sync, T: Send>(p4k: &MappedP4k, planet: &Planet, files: &[F], load: impl Fn(&F) -> Result<T, Error> + Sync) -> Result<(Vec<(u8, u8)>, Vec<T>), Error> {
    let surface = &planet.surface;
    let offset_map = surface.offset_map.as_deref().ok_or_else(|| planet_error(&surface.path, "no image that moves the ground tiles"))?;
    let splat = bytes_map(p4k, &surface.splat_map, planet.ground.splat_size)?;
    let offsets = bytes_map(p4k, offset_map, planet.ground.splat_size)?;

    // The high half of a byte of the splat map is the number of the tile.
    let mut used: Vec<u8> = splat.iter().map(|cell| cell >> 4).collect();
    used.sort_unstable();
    used.dedup();
    let tiles = used.par_iter()
        .map(|number| {
            let file = files.get(usize::from(*number))
                .ok_or_else(|| planet_error(&surface.splat_map, format!("it names the ground tile {number} of {}", files.len())))?;
            load(file)
        })
        .collect::<Result<_, Error>>()?;
    let mut place = [0; 16];
    for (index, number) in used.iter().enumerate() {
        place[usize::from(*number)] = index as u8;
    }
    Ok((splat.iter().zip(&offsets).map(|(cell, offset)| (place[usize::from(cell >> 4)], *offset)).collect(), tiles))
}

/// The mix of the tiles around the point.
fn tile_value<const N: usize, T>(mapping: &Mapping, cells: &[(u8, u8)], tiles: &[T], spot: &Spot, step: f64, map: impl Fn(&T) -> &Map<N>) -> [f64; N] {
    let value = |place: &TilePlace| cells_value(mapping, cells, tiles, spot, place, step, &map);
    match spot.pole_part {
        0.0 => value(&spot.equator),
        1.0 => value(&spot.pole),
        part => mix(value(&spot.equator), value(&spot.pole), part),
    }
}

/// The same in one of the two mappings.
fn cells_value<const N: usize, T>(mapping: &Mapping, cells: &[(u8, u8)], tiles: &[T], spot: &Spot, place: &TilePlace, step: f64, map: impl Fn(&T) -> &Map<N>) -> [f64; N] {
    let mut sum = [0.0; N];
    for (cell, part) in spot.cells {
        let (tile, random) = cells[cell];
        let offset = mapping.offset(random);
        let map = map(&tiles[usize::from(tile)]);
        let value = map.read_average([place.uv[0] + offset[0], place.uv[1] + offset[1]], step * map.rows() as f64 / place.size);
        for (sum, value) in sum.iter_mut().zip(value) {
            *sum += value * part;
        }
    }
    sum
}

/// How far the ground is over the edge of bedrock: it has the colour of bedrock from 0 on (`ApplyMediumNormals`). `humidity` is that of the tile. The shader
/// also adds a small normal map and a noise to the slope, which an area cannot show.
fn over_bedrock_edge(slope: f64, start: f64, humidity: f64) -> f64 {
    // The game has the 0.001 too: a group of objects can move `start` up to 1.
    let steep = (slope - start) / (1.0 - start).max(0.001);
    let wet = (1.0 + BEDROCK_HUMIDITY * (humidity - 1.0)).clamp(0.0, 1.0);
    steep * wet - BEDROCK_MASK
}

fn is_bedrock(slope: f64, start: f64, humidity: f64) -> bool {
    over_bedrock_edge(slope, start, humidity) >= 0.0
}

/// The texels of an image with one channel of 8 bits.
fn bytes_map(p4k: &MappedP4k, path: &str, size: [u32; 2]) -> Result<Vec<u8>, Error> {
    let image = read_dds(p4k, path)?;
    let texels = one_byte_texels(&image).ok_or_else(|| planet_error(path, "the map is not one channel of 8 bits"))?;
    let found: [u32; 2] = image.dimensions(0).into();
    if found != size || texels.len() != size[0] as usize * size[1] as usize {
        return Err(planet_error(path, format!("the map is {found:?} with {} texels, and globalSplatXY is {size:?}", texels.len())));
    }
    Ok(texels.to_vec())
}

fn one_byte_texels(image: &DdsFile) -> Option<&[u8]> {
    const DXGI_FORMAT_R8_UNORM: u32 = 61;
    // An older file has no format there, but the bits of a texel and those of red.
    let old = image.header.pixel_format;
    let one_byte = image.dxt10_header.as_ref()
        .map_or((old.four_cc, old.rgb_bit_count, old.r_bit_mask) == ([0; 4], 8, 0xff), |header| header.dxgi_format == DXGI_FORMAT_R8_UNORM);
    if !one_byte {
        return None;
    }
    image.mip_data.first().map(Vec::as_slice)
}

/// The game makes the colours linear before it filters them.
fn color_map(table: &ColorTable) -> Map<4> {
    Map::table(table.mips.iter().map(|mip| {
        let colors = colors(&mip.texels, true);
        let texels = colors.as_chunks::<3>().0.iter().zip(&mip.texels);
        (mip.size, texels.map(|([red, green, blue], [.., gloss])| [*red, *green, *blue, f32::from(*gloss) / 255.0]).collect())
    }))
}
