//! The ground as the processor of the game works it out for the objects that stand on it: [`Ground::object_height`],
//! [`Ground::object_elevation`], [`Ground::object_normal`], [`Ground::object_soil`] and [`Ground::object_tile_texel`].
//!
//! The rule is the one of the parent module. The numbers are not: the game has 32 bits for the place in the maps, so a
//! place in a tile moves in steps of 1/16 texel, and the height moves in steps of 1/16 m on a body of 1000 km. An
//! object is there or not, and one step higher or lower, by these steps. So the sums of the height have the 32 bits and
//! the order of the program too (0x1429017b0 and 0x1428f3d80 in 5.0.205.33738). The climate comes from the blocks of the
//! image with the weights of the processor, which are not those of a graphics card.
//!
//! Read from the program and compared with 17,904 objects of a game frame: each is on its step (WOR-4746, WOR-4756).
//! The normal needs the 32 bits too, see [`along_ground`].

use std::f32::consts::PI;

use glam::{DVec3, Vec3};
use starbreaker_dds::DdsFile;
use starbreaker_p4k::MappedP4k;

use super::map::Map;
use super::mapping::Mapping;
use super::{Ground, TABLE_LEVEL, TILE_HEIGHT_RANGE, Tile, is_bedrock};
use crate::Error;
use crate::planet::images::read_dds;
use crate::planet::{Planet, planet_error};

/// The game turns a height of 16 bits into a part of 1 with this factor, not with a division.
const PER_65535: f32 = 1.525_902_2e-5;
/// Metres under the sea level where the ground under ice ends.
const ICE_DEPTH: f32 = 40.0;

/// The images that only the objects read.
pub(super) struct Footing {
    pub climate: Blocks,
    pub spawn_mask: Mask,
}

/// An image with two channels of BC5 blocks.
pub(super) struct Blocks {
    width: usize,
    height: usize,
    bytes: Vec<u8>,
}

/// A square image with one byte for a texel.
pub(super) struct Mask {
    side: usize,
    bytes: Vec<u8>,
}

/// What an object needs to know about its ground.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::planet) struct Soil {
    /// Column and row of the tables of the body with 128 x 128 entries.
    pub entry: [usize; 2],
    /// The spawn mask of the tiles, 0 to 255.
    pub mask: i32,
    /// Humidity and temperature of the tiles, 0 to 255.
    pub climate: [u8; 2],
    /// Humidity and temperature of the place, 0 to 65535, as the game gives them to the objects of a point.
    pub place_climate: [u16; 2],
}

/// A point in the maps, in 32 bits.
struct Place {
    global: [f32; 2],
    /// In the tiles of the equator mapping and of the pole mapping, and their parts of the mix.
    tiles: [([f32; 2], f32); 2],
    /// The four cells around the point.
    cells: [usize; 4],
    /// The parts of the left and the right cells, and of the upper and the lower ones.
    across: [f32; 2],
    down: [f32; 2],
}

impl Place {
    /// The part of each cell.
    fn parts(&self) -> [f32; 4] {
        let [[left, right], [up, down]] = [self.across, self.down];
        [left * up, right * up, left * down, right * down]
    }
}

impl Mapping {
    fn processor_place(&self, up: DVec3) -> Place {
        let global = longitude_and_latitude(up);
        let [width, height] = self.cells.map(|cells| cells as f32);
        let scale = (f64::from(height) / self.tiles) as f32;
        let [per_width, per_height] = [1.0 / (width / height * scale), 1.0 / scale];
        let equator = [(width * global[0] * per_width * 2.0).abs(), (height * global[1] * per_height).abs()];
        let above = 1.0 + up.z.abs();
        let pole = [(up.x, width, per_width), (up.y, height, per_height)].map(|(at, cells, per_cell)| {
            let tiles = (f64::from(cells) * (0.5 + 0.5 * at / above) * f64::from(per_cell)) as f32;
            if self.offsets_in_2d { tiles * 1.11 } else { tiles }
        });
        let pole_part = ((up.z * up.z * 10.0 - 1.5) as f32).clamp(0.0, 1.0);

        let (x, y) = (global[0] * width, global[1] * height);
        let column = |right: usize| (x as usize + right) % self.cells[0];
        let row = |down: usize| (y as usize + down).min(self.cells[1] - 1) * self.cells[0];
        let [right, down] = [x, y].map(|at| fade(at - at.floor()));
        Place {
            global,
            tiles: [(equator, 1.0 - pole_part), (pole, pole_part)],
            cells: [row(0) + column(0), row(0) + column(1), row(1) + column(0), row(1) + column(1)],
            across: [1.0 - right, right],
            down: [1.0 - down, down],
        }
    }
}

/// Two directions at right angles to `up` and to each other. The game works them out in 32 bits (0x1429d0590) and only
/// then sets them at right angles in 64 bits (0x140476e30). That moves the last bit of the normal of the ground, and the
/// limits of the ground cover hang on it (WOR-4831). Its root is an estimate that differs between processors
/// (`rsqrtps`). This one is exact, so each computer gives the same objects.
fn along_ground(up: DVec3) -> [DVec3; 2] {
    let up = up.as_vec3();
    let side = Vec3::new(up.z, -up.x, up.y);
    let first = (side - up * side.dot(up)).normalize();
    let second = first.cross(up).as_dvec3();
    let first = first.as_dvec3().normalize();
    [first, first.cross(second).normalize().cross(first)]
}

impl Ground {
    /// The height over the radius of the body where an object stands, in metres. `up` has the length 1.
    pub(in crate::planet) fn object_height(&self, up: DVec3) -> f64 {
        // The sum has 32 bits too.
        f64::from(self.object_elevation(up) + self.mapping.radius as f32) - self.mapping.radius
    }

    /// The same height before it moves to a step of the sum with the radius.
    pub(in crate::planet) fn object_elevation(&self, up: DVec3) -> f32 {
        let place = self.mapping.processor_place(up);
        let [a, b, c, d] = around(&self.height, place.global).map(|(height, part)| height * part);
        let global = ((a + b) + (c + d) - self.negative_offset as f32) * self.height_scale as f32;

        // A mapping with no part in the mix stays 0.
        let mut tiles = [[0.0_f32; 4]; 2];
        self.for_each_tile(&place, |tile, at, [cell, mapping]| {
            let [(height, part), rest @ ..] = around(&tile.height, at);
            let height = rest.into_iter().fold(height * part, |sum, (height, part)| height.mul_add(part, sum));
            tiles[mapping][cell] = (height - 0.5) * TILE_HEIGHT_RANGE as f32;
        });
        let between = |[first, second]: [f32; 2], from: f32, to: f32| second.mul_add(to, first * from);
        let [equator, pole] = tiles.map(|[a, b, c, d]| between(place.down, between(place.across, a, b), between(place.across, c, d)));
        let local = (place.tiles[0].1 * equator + place.tiles[1].1 * pole) * self.tile_height_scale as f32;
        let height = local + global;
        self.ice.map_or(height, |ice| height.max(ice - ICE_DEPTH))
    }

    /// The upward normal of the ground at `up`, which is `height` over the radius, from points `step` metres away.
    pub(in crate::planet) fn object_normal(&self, up: DVec3, height: f64, step: f64) -> DVec3 {
        let radius = self.mapping.radius;
        let centre = up * (radius + height);
        let [first, second] = along_ground(up).map(|axis| {
            let up = (centre + axis * step).normalize();
            up * (radius + self.object_height(up)) - centre
        });
        let normal = first.cross(second).normalize();
        if normal.dot(up) < 0.0 { -normal } else { normal }
    }

    pub(in crate::planet) fn object_soil(&self, up: DVec3) -> Soil {
        let place = self.mapping.processor_place(up);
        let parts = place.parts();
        let mut climate = [0.0; 2];
        let mut masks = [[0.0; 4]; 2];
        self.for_each_tile(&place, |tile, at, [cell, mapping]| {
            let part = f64::from(parts[cell]) * f64::from(place.tiles[mapping].1);
            let texel = tile.footing.climate.nearest(at);
            for (sum, value) in climate.iter_mut().zip(texel) {
                *sum += part * f64::from(value);
            }
            masks[mapping][cell] = f64::from(tile.footing.spawn_mask.nearest(at));
        });
        // The game drops the fraction after each step of the mix.
        let [left, right] = place.across.map(f64::from);
        let [upper, lower] = place.down.map(f64::from);
        let [equator, pole] = masks.map(|[a, b, c, d]| ((c * left + d * right).floor() * lower + (a * left + b * right).floor() * upper).floor());
        let [equator_part, pole_part] = place.tiles.map(|(_, part)| f64::from(part));
        let mask = (equator * equator_part + pole * pole_part).floor() as i32;

        let global = self.footing_climate.between(place.global);
        let place_climate: [u16; 2] = std::array::from_fn(|axis| {
            let value = global[axis] + (climate[axis] / 255.0 - 0.5) * self.influence[axis] * 255.0;
            (value.clamp(0.0, 255.0) * 257.0 + 0.499) as u16
        });
        Soil { entry: place_climate.map(|value| usize::from(value >> 9)), mask, climate: climate.map(|value| value as u8), place_climate }
    }

    /// The colour and the gloss of the soil and of the bedrock for an object whose point has this climate. The shaders of
    /// the objects read the tables with the function and the sampler of the ground (`PlanetTerrainBlending`).
    pub(in crate::planet) fn object_colors(&self, climate: [u16; 2]) -> [[f32; 4]; 2] {
        let climate = climate.map(|value| f64::from(value) / f64::from(u16::MAX));
        [&self.near_colors, &self.bedrock_colors].map(|table| table.read(climate, TABLE_LEVEL).map(|channel| channel as f32))
    }

    /// The place of `up` in its tile, in texels of the splat map, always by longitude and latitude. The game makes the
    /// seed of an object from it.
    pub(in crate::planet) fn object_tile_texel(&self, up: DVec3) -> [i32; 2] {
        let place = self.mapping.processor_place(up);
        let (_, random) = self.cells[place.cells[0]];
        let offset = self.mapping.offset(random);
        std::array::from_fn(|axis| (self.mapping.cells[axis] as f32 * (place.tiles[0].0[axis] + offset[axis] as f32)) as i32)
    }

    /// `visit` gets the tile of each of the four cells in both mappings, the place in it, and the numbers of the cell and
    /// of the mapping. It does not get a mapping with no part in the mix.
    fn for_each_tile(&self, place: &Place, mut visit: impl FnMut(&Tile, [f32; 2], [usize; 2])) {
        for (corner, cell) in place.cells.into_iter().enumerate() {
            let (tile, random) = self.cells[cell];
            let offset = self.mapping.offset(random);
            for (mapping, (at, part)) in place.tiles.into_iter().enumerate() {
                if part > 0.0 {
                    let at = std::array::from_fn(|axis| at[axis] + offset[axis] as f32);
                    visit(&self.tiles[usize::from(tile)], at, [corner, mapping]);
                }
            }
        }
    }

    /// Whether the ground is bare rock for a group that moves the limit of the slope by `offset`.
    pub(in crate::planet) fn object_bedrock(&self, slope: f64, offset: f64, soil: &Soil) -> bool {
        is_bedrock(slope, self.bedrock_slope - offset, f64::from(soil.climate[0]) / 255.0)
    }
}

/// A height of the images, 0 to 1.
pub(super) fn height_part(height: u16) -> f32 {
    f32::from(height) * PER_65535
}

/// The four heights around a place of an image that repeats, each with its part of the mix.
fn around(image: &Map<1>, at: [f32; 2]) -> [(f32, f32); 4] {
    let [x, y] = [at[0] * image.columns() as f32, at[1] * image.rows() as f32];
    let (column, row) = (x as usize, y as usize);
    let [right, down] = [x, y].map(|at| at - at.trunc());
    let texel = |across: usize, below: usize| image.texel(column + across, row + below)[0];
    [
        (texel(0, 0), (1.0 - down) * (1.0 - right)),
        (texel(1, 0), (1.0 - down) * right),
        (texel(0, 1), down * (1.0 - right)),
        (texel(1, 1), down * right),
    ]
}

/// The highest height of the ground that is under ice, over the radius of the body: the sea level.
pub(super) fn ice(planet: &Planet) -> Option<f32> {
    planet.ocean.as_ref().filter(|ocean| ocean.frozen).map(|_| planet.ocean_offset)
}

impl Footing {
    pub(super) fn load(p4k: &MappedP4k, climate: &str, spawn_mask: &str) -> Result<Self, Error> {
        Ok(Self { climate: Blocks::load(p4k, climate)?, spawn_mask: Mask::load(p4k, spawn_mask)? })
    }
}

impl Blocks {
    pub(super) fn load(p4k: &MappedP4k, path: &str) -> Result<Self, Error> {
        let image = read_dds(p4k, path)?;
        Self::of(&image).ok_or_else(|| planet_error(path, "the map is not whole blocks of BC5"))
    }

    fn of(image: &DdsFile) -> Option<Self> {
        let (width, height) = image.dimensions(0);
        Self::new(width as usize, height as usize, image.mip_data.first()?.clone())
    }

    /// `None` if the bytes are not those of an image of this size.
    pub(super) fn new(width: usize, height: usize, bytes: Vec<u8>) -> Option<Self> {
        let whole = width > 0 && height > 0 && width % 4 == 0 && height % 4 == 0;
        (whole && bytes.len() == width * height).then_some(Self { width, height, bytes })
    }

    /// The two values of a texel, 0 to 255. The image repeats.
    fn texel(&self, column: usize, row: usize) -> [f32; 2] {
        let (column, row) = (column % self.width, row % self.height);
        let block = (row / 4 * (self.width / 4) + column / 4) * 16;
        [block, block + 8].map(|start| channel(self.bytes[start..start + 8].try_into().expect("8 bytes"), row % 4 * 4 + column % 4))
    }

    fn nearest(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        self.texel((x * self.width as f32) as usize, (y * self.height as f32) as usize)
    }

    /// The mix of four texels, with the place between them in steps of 1/256.
    fn between(&self, [x, y]: [f32; 2]) -> [f64; 2] {
        let (x, y) = (x * self.width as f32, y * self.height as f32);
        let (column, row) = (x as usize, y as usize);
        let [right, down] = [x, y].map(|at| (f64::from(at - at.floor()) * 256.0).round_ties_even() / 256.0);
        let texel = |across: usize, below: usize| self.texel(column + across, row + below).map(f64::from);
        let four = [texel(0, 0), texel(1, 0), texel(0, 1), texel(1, 1)];
        std::array::from_fn(|axis| {
            (four[0][axis] * (1.0 - right) + four[1][axis] * right) * (1.0 - down) + (four[2][axis] * (1.0 - right) + four[3][axis] * right) * down
        })
    }
}

/// One texel of a block of 4 x 4 texels with one channel (BC4), 0 to 255.
fn channel(block: [u8; 8], texel: usize) -> f32 {
    /// The part of the second end, of 257.
    const EIGHT_VALUES: [u32; 8] = [0, 257, 36, 72, 113, 144, 185, 221];
    const SIX_VALUES: [u32; 6] = [0, 257, 48, 96, 161, 209];
    const PER_257: f32 = 0.003_891_050_6;
    let [first, second] = [block[0], block[1]].map(u32::from);
    let index = (u64::from_le_bytes(block) >> (16 + 3 * texel)) as usize & 7;
    let part = match index {
        _ if first > second => EIGHT_VALUES[index],
        6 => return 0.0,
        7 => return 255.0,
        _ => SIX_VALUES[index],
    };
    (first * (257 - part) + second * part) as f32 * PER_257
}

impl Mask {
    fn load(p4k: &MappedP4k, path: &str) -> Result<Self, Error> {
        let bytes = p4k.read_file(path).map_err(|error| planet_error(path, error))?;
        let count = bytes.len();
        Self::new(bytes).ok_or_else(|| planet_error(path, format!("{count} bytes are not a square image of 8 bits")))
    }

    /// `None` if the bytes are not a square image.
    pub(super) fn new(bytes: Vec<u8>) -> Option<Self> {
        let side = bytes.len().isqrt();
        (side > 0 && side * side == bytes.len()).then_some(Self { side, bytes })
    }

    fn nearest(&self, at: [f32; 2]) -> u8 {
        let [column, row] = at.map(|at| (at * self.side as f32) as usize % self.side);
        self.bytes[row * self.side + column]
    }
}

/// The place of a direction in the global maps, 0 to 1, with the arcsine and the arctangent of the game.
fn longitude_and_latitude(up: DVec3) -> [f32; 2] {
    let sine = (up.z as f32).clamp(-1.0, 1.0);
    let a = sine.abs();
    let from_pole = (1.0 - a).sqrt() * (((0.074_773_699 - a * 0.018_823_599) * a - 0.212_532_89) * a + 1.570_796_4);
    let latitude = 0.5 - (1.570_796_4 - from_pole) * (sine / (a + 1e-37)) / PI;

    let (x, y) = (-up.x as f32, -up.y as f32);
    let (long, short) = (x.abs().max(y.abs()), x.abs().min(y.abs()));
    // A pole has no longitude. Any will do there: the maps have the same value along their edge.
    let t = if long > 0.0 { short * (1.0 / long) } else { 0.0 };
    let q = t * t;
    let mut angle = q * 0.008_006_907_1 - 0.037_442_997;
    angle = angle * q + 0.084_354_103;
    angle = angle * q - 0.135_121_76;
    angle = angle * q + 0.198_873_21;
    angle = angle * q - 0.333_270_13;
    angle = (angle * q + 0.999_999_4) * t;
    if y.abs() > x.abs() {
        angle = 1.570_796_4 - angle;
    }
    if x < 0.0 {
        angle = PI - angle;
    }
    if y < 0.0 {
        angle = -angle;
    }
    [angle / (2.0 * PI) + 0.5, latitude]
}

fn fade(part: f32) -> f32 {
    part * part * part * (part * (part * 6.0 - 15.0) + 10.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_direction_has_the_place_of_the_shader_in_32_bits() {
        let mapping = Mapping { radius: 1e6, cells: [1024, 1024], tiles: 512.0, offsets_in_2d: true, shader_longitude: false };
        for up in [[0.9, 0.05, 0.02], [-0.5, 0.8, 0.1], [0.3, -0.9, -0.2], [-0.2, -0.1, 0.9], [0.7, 0.2, -0.6]].map(|up| DVec3::from(up).normalize()) {
            let (spot, place) = (mapping.spot(up), mapping.processor_place(up));
            let near = |found: [f32; 2], wanted: [f64; 2], most: f64| found.iter().zip(wanted).all(|(found, wanted)| (f64::from(*found) - wanted).abs() < most);
            assert!(near(place.global, spot.global, 1e-6), "{up}: {:?} {:?}", place.global, spot.global);
            assert!(near(place.tiles[0].0, spot.equator.uv, 1e-3) && near(place.tiles[1].0, spot.pole.uv, 1e-3), "{up}");
            assert_eq!(place.cells, spot.cells.map(|(cell, _)| cell));
            assert!(place.parts().iter().zip(spot.cells).all(|(found, (_, wanted))| (f64::from(*found) - wanted).abs() < 5e-3), "{up}");
        }
        assert!(longitude_and_latitude(DVec3::Z).iter().all(|at| at.is_finite()));
    }

    /// A division gives other numbers for 512 of the 65536 heights.
    #[test]
    fn a_height_is_a_product_in_32_bits() {
        assert_eq!([0, 65535].map(height_part), [0.0, 1.0]);
        let other = (0..=u16::MAX).filter(|height| height_part(*height) != f32::from(*height) / 65535.0).count();
        assert_eq!(other, 512);
    }

    #[test]
    fn the_four_heights_around_a_place_have_parts_of_one() {
        let image = Map::repeating([4, 2], (0..8).map(|texel| [texel as f32]).collect(), 0.0).unwrap();
        // The place is a quarter of a texel right of the last column, and half a texel under the last row.
        assert_eq!(around(&image, [3.25 / 4.0, 1.5 / 2.0]), [(7.0, 0.375), (4.0, 0.125), (3.0, 0.375), (0.0, 0.125)]);
        assert_eq!(around(&image, [5.0 / 4.0, 0.0]).map(|(_, part)| part), [1.0, 0.0, 0.0, 0.0]);
    }

    /// The parts of the two ends are of 257, and a block with the smaller end first has 0 and 255 as well.
    #[test]
    fn a_block_has_the_weights_of_the_processor() {
        // Texels 0 to 7 have the indices 0 to 7: 3 bits each, from the lowest one.
        let indices = (0..8_u64).fold(0, |bits, index| bits | index << (3 * index)).to_le_bytes();
        let block = |ends: [u8; 2]| [ends[0], ends[1], indices[0], indices[1], indices[2], indices[3], indices[4], indices[5]];
        let values = |ends| std::array::from_fn::<f32, 8, _>(|texel| channel(block(ends), texel));
        let near = |found: [f32; 8], wanted: [f32; 8]| found.iter().zip(wanted).all(|(found, wanted)| (found - wanted).abs() < 1e-3);
        assert!(near(values([200, 0]), [200.0, 0.0, 171.984, 143.969, 112.062, 87.938, 56.031, 28.016]), "{:?}", values([200, 0]));
        assert!(near(values([0, 200]), [0.0, 200.0, 37.354, 74.708, 125.292, 162.646, 0.0, 255.0]), "{:?}", values([0, 200]));
    }

    #[test]
    fn an_image_repeats_and_mixes_in_steps() {
        // Two blocks side by side: 0 and 200 in both channels.
        let block = |value: u8| [[value, value, 0, 0, 0, 0, 0, 0]; 2].concat();
        let image = Blocks::new(8, 4, [block(0), block(200)].concat()).unwrap();
        assert_eq!([image.nearest([0.49, 0.0])[0], image.nearest([0.51, 1.3])[1], image.nearest([1.1, 0.0])[0]].map(f32::round), [0.0, 200.0, 0.0]);
        // Halfway between the texels 3 and 4, and between the last one and the first.
        let between = |x: f32| image.between([x / 8.0, 0.0])[0].round();
        assert_eq!([between(3.0), between(3.5), between(4.0), between(7.25)], [0.0, 100.0, 200.0, 150.0]);
        assert!(Blocks::new(6, 4, vec![0; 24]).is_none() && Blocks::new(4, 4, vec![0; 8]).is_none());
        assert!(Mask::new(vec![0; 5]).is_none());
        assert_eq!(Mask::new(vec![1, 2, 3, 4]).unwrap().nearest([0.6, 1.2]), 2);
    }
}
