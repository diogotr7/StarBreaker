//! The height of a tech v5 body before the relief of its rock: [`GroundV5::shape`].
//!
//! Three layers make it: the global map, the ground tiles, and a middle layer of hollows and stones on a grid of
//! about 61 m. At the sea a soil can turn the height into a beach. A cell of the grid takes its image by the slope of the ground
//! and by chance, and turns it so that it looks down the slope.

use glam::{DVec2, DVec3};

use super::super::mapping::Spot;
use super::super::{TILE_HEIGHT_RANGE, tile_value};
use super::{GroundV5, MiddleImage};
use super::settings::MIDDLE_LAYERS;

/// Metres from the lowest to the highest value of an image of the middle layer, before its own scale. It is in no file that was
/// searched: it comes from a captured GPU frame of the one v5 body (WOR-4842). A game patch can change it.
const MIDDLE_RELIEF: f64 = 20.0;
/// Cells of the middle grid along one side of the cube around a body, as a power of two. It comes from a captured GPU frame of the
/// one v5 body (WOR-4842): its cells are 61.035 m, which is 2 x 1000 km / 2^15. It is not proven for a body with another radius.
const GRID_LEVELS: i32 = 15;
/// The slopes from which the game takes the images for slopes and for steep ground.
const SLOPE: f64 = 0.10;
const STEEP: f64 = 0.25;
/// The images of a soil set for flat ground, for slopes and for steep ground.
const BANDS: [std::ops::Range<usize>; 3] = [0..4, 4..6, 6..MIDDLE_LAYERS];

/// The place of a point, its layers and its kinds of ground.
pub(super) struct Base {
    pub spot: Spot,
    /// Metres.
    pub global: f64,
    pub tiles: f64,
    pub kinds: Kinds,
}

pub(super) struct Kinds {
    /// The numbers of the rock and of the soil at the nearest texel.
    pub rock: usize,
    pub soil: usize,
    /// How much of the ground around the point has a soil that makes a beach, 0 to 1.
    pub beach: f64,
}

/// The ground of a point before the relief of its rock.
pub(super) struct Shape {
    pub base: Base,
    /// Metres over the radius of the body.
    pub height: f64,
    /// How far the beach lifts the ground, in metres. 0: no beach.
    pub beach: f64,
    /// The two channels of data of the middle layer, 0 to 1 and 0.5 where it changes nothing.
    pub middle: [f64; 2],
}

/// A side of the cube around the body, and a place on it in metres.
#[derive(Clone, Copy)]
pub(super) struct Page {
    side: usize,
    at: DVec2,
}

/// A cell of the middle grid.
pub(super) type CellKey = (usize, i64, i64);

/// The image of a corner of a cell, as a place in `images`, with its height scale and its turn in steps of 90 degrees.
#[derive(Clone, Copy)]
pub(super) struct Corner {
    image: usize,
    height_scale: f64,
    turn: usize,
}

const CORNERS: [(usize, usize); 4] = [(0, 0), (1, 0), (0, 1), (1, 1)];

impl Page {
    pub(super) fn of(up: DVec3, radius: f64) -> Self {
        let up = up.to_array();
        let size = up.map(f64::abs);
        let axis = if size[0] > size[1] { if size[0] > size[2] { 0 } else { 2 } } else if size[1] > size[2] { 1 } else { 2 };
        let side = axis * 2 + usize::from(up[axis] <= 0.0);
        let [first, second] = Self::axes(side);
        Self { side, at: DVec2::new(up[first], up[second]) * (radius / size[axis]) }
    }

    /// The axes of the body along the two numbers of a side.
    fn axes(side: usize) -> [usize; 2] {
        [if side < 2 { 1 } else { 0 }, if side < 4 { 2 } else { 1 }]
    }

    pub(super) fn up(self, radius: f64) -> DVec3 {
        let [first, second] = Self::axes(self.side);
        let mut point = [0.0; 3];
        point[first] = self.at.x;
        point[second] = self.at.y;
        point[self.side / 2] = if self.side % 2 == 1 { -radius } else { radius };
        DVec3::from(point).normalize()
    }

    /// The place in cells of `size` metres.
    pub(super) fn cells(self, size: f64) -> DVec2 {
        self.at / size
    }

    /// The middle of a small cell.
    pub(super) fn in_small_cell(side: usize, cell: DVec2, size: f64) -> Self {
        let page = Self { side, at: (cell + 0.5) * size };
        Self { at: page.small_cells(1.0), ..page }
    }

    pub(super) fn side(self) -> usize {
        self.side
    }

    /// The same for the small cells of the ground, which are [`mirrored`] on some sides. Those of the middle grid are not.
    pub(super) fn small_cells(self, size: f64) -> DVec2 {
        self.cells(size) * DVec2::new(if mirrored(self.side) { -1.0 } else { 1.0 }, 1.0)
    }
}

/// Whether the game counts the small cells of a side of the cube the other way along its first axis: on -x, +y and -z.
pub(super) fn mirrored(side: usize) -> bool {
    matches!(side, 1 | 2 | 5)
}

/// The place seen from the pole on its side, 0 to 1 over that half of the body.
pub(super) fn from_above(up: DVec3) -> DVec2 {
    up.truncate() / (1.0 + up.z.abs()) * 0.5 + 0.5
}

/// The two random numbers of a cell (`medCellHash`), in the 32 bits of the shader.
pub(super) fn random(cell: DVec2) -> [f64; 2] {
    let [x, y] = [cell.x as f32, cell.y as f32];
    let fract = |value: f32| value - value.floor();
    let mut q = [fract(x * 0.1031), fract(y * 0.1030), fract(x * 0.0973)];
    let shift = q[0] * (q[1] + 19.19) + q[1] * (q[2] + 19.19) + q[2] * (q[0] + 19.19);
    q = q.map(|part| part + shift);
    [fract((q[0] + q[1]) * q[2]), fract((q[0] + q[2]) * q[1])].map(f64::from)
}

fn mix(from: f64, to: f64, part: f64) -> f64 {
    from + (to - from) * part
}

/// One of the four images of the middle layer that a point mixes.
struct MiddlePart<'a> {
    image: &'a MiddleImage,
    height_scale: f64,
    /// In the image, 1 over all of it.
    place: [f64; 2],
    /// How often the image repeats from a point to the next one.
    repeats: f64,
    weight: f64,
}

impl MiddlePart<'_> {
    fn relief(&self) -> f64 {
        let map = &self.image.height;
        self.weight * (map.read_average(self.place, self.repeats * map.rows() as f64)[0] - 0.5) * self.height_scale
    }
}

impl GroundV5 {
    /// Metres of a cell of the middle grid.
    pub(super) fn cell(&self) -> f64 {
        2.0 * self.mapping.radius / f64::from(GRID_LEVELS).exp2()
    }

    /// The distance in metres over which an image repeats that has `scale` of the unit of the game.
    pub(super) fn repeat(&self, up: DVec3, scale: f64) -> f64 {
        2.0 * self.mapping.radius * (1.0 + up.z.abs()) / (self.units() * scale)
    }

    /// The unit of the images that lie on the ground from above: 1 of it for each 32 m of the radius.
    pub(super) fn units(&self) -> f64 {
        (self.mapping.radius / 32.0).floor()
    }

    pub(super) fn middle_scale(&self) -> f64 {
        0.5 * f64::from(self.settings.sphere.middle_scale)
    }

    /// The most that the middle layer and the beach can add, in metres.
    pub(super) fn highest(settings: &super::GroundV5Settings) -> f64 {
        let layers = settings.soil_sets.iter().flat_map(|set| &set.middle).map(|layer| f64::from(layer.height_scale)).fold(0.0, f64::max);
        let beach = f64::from(settings.sphere.beach_additive).max(0.0) + f64::from(settings.sphere.beach_blend) / 4.0;
        MIDDLE_RELIEF / 2.0 * layers + beach
    }

    pub(super) fn shape(&self, up: DVec3, step: f64) -> Shape {
        let base = self.base(up, step);
        let (relief, middle) = self.middle(up, step);
        let (height, beach) = self.compose(&base, relief);
        Shape { base, height, beach, middle }
    }

    /// The height of the global map in metres.
    pub(super) fn global(&self, uv: [f64; 2], step: f64) -> f64 {
        (self.height.read_average(uv, step / self.global_texel(self.height.rows()))[0] - self.negative_offset) * self.height_scale
    }

    /// Metres between two texels of a global map with `rows`.
    pub(super) fn global_texel(&self, rows: usize) -> f64 {
        std::f64::consts::PI * self.mapping.radius / rows as f64
    }

    /// [`Shape::height`] over that of the global map. It leaves out what only the soil needs.
    pub(super) fn local_height(&self, up: DVec3, step: f64) -> f64 {
        let base = self.base(up, step);
        let mut relief = 0.0;
        self.each_middle(up, step, |part| relief += part.relief());
        self.compose(&base, relief * MIDDLE_RELIEF).0 - base.global
    }

    fn base(&self, up: DVec3, step: f64) -> Base {
        let spot = self.mapping.spot(up);
        let global = self.global(spot.global, step);
        let [tiles] = tile_value(&self.mapping, &self.cells, &self.tiles, &spot, step, |tile| &tile.height);
        let kinds = self.kinds(spot.global);
        Base { spot, global, tiles: (tiles - 0.5) * TILE_HEIGHT_RANGE * self.tile_height_scale, kinds }
    }

    /// The nearest texel has the numbers. The part of the beach is a smooth mix of the 9 texels around.
    fn kinds(&self, uv: [f64; 2]) -> Kinds {
        let (texels, nearest) = self.types.around(uv);
        let mut beach = 0.0;
        for ([_, soil], part) in texels {
            if self.settings.soils.get(soil).is_some_and(|soil| soil.beach) {
                beach += part;
            }
        }
        let [rock, soil] = self.types.texels[nearest];
        Kinds { rock, soil, beach: beach.clamp(0.0, 1.0) }
    }

    /// The height with `middle` metres of the middle layer, and how far the beach lifts it (`ComposeTerrainHeight`).
    fn compose(&self, base: &Base, middle: f64) -> (f64, f64) {
        let ground = base.global + base.tiles;
        if base.kinds.beach <= 0.0 {
            return (ground + middle, 0.0);
        }
        let sphere = &self.settings.sphere;
        let blend = f64::from(sphere.beach_blend);
        let beach = base.global * 0.5 + f64::from(sphere.beach_additive) + f64::from(sphere.beach_multiplicative) * base.tiles;
        let beach = mix(beach, beach * 0.025, (1.0 - 0.05 * beach.abs()).clamp(0.0, 1.0));
        let lift = (beach - ground) * base.kinds.beach;
        // A smooth maximum of the two.
        let ground = ground + if lift.abs() < blend { (lift + blend).powi(2) * 0.25 / blend } else { lift.max(0.0) };
        // Near the sea the middle layer is flat.
        (ground + middle * (0.2 + 0.8 * (ground * 0.5).abs().clamp(0.0, 1.0)), lift.max(0.0))
    }

    /// The middle layer: its metres and its data.
    fn middle(&self, up: DVec3, step: f64) -> (f64, [f64; 2]) {
        if !self.settings.sphere.middle_layer {
            return (0.0, [0.5; 2]);
        }
        let (mut height, mut data) = (0.0, [0.0; 2]);
        self.each_middle(up, step, |part| {
            height += part.relief();
            let values = part.image.data.read_average(part.place, part.repeats * part.image.data.rows() as f64);
            data.iter_mut().zip(values).for_each(|(sum, value)| *sum += part.weight * value);
        });
        (height * MIDDLE_RELIEF, data)
    }

    /// Gives the four images of the middle layer at a point to `add`, if the body has the layer.
    fn each_middle(&self, up: DVec3, step: f64, mut add: impl FnMut(MiddlePart)) {
        if !self.settings.sphere.middle_layer {
            return;
        }
        let page = Page::of(up, self.mapping.radius);
        let at = page.cells(self.cell());
        let cell = at.floor();
        let part = (at - cell) * (at - cell) * (3.0 - 2.0 * (at - cell));
        let corners = self.corners((page.side, cell.x as i64, cell.y as i64));
        let scale = self.middle_scale();
        let place = from_above(up) * (self.units() * scale);
        let repeats = step / self.repeat(up, scale);
        for ((right, down), corner) in CORNERS.into_iter().zip(corners) {
            let [x, y] = random(((cell + DVec2::new(right as f64, down as f64)) / 2.0).trunc());
            let moved = place + DVec2::new(x, y) * 0.5;
            let moved = moved - moved.floor();
            let turned = match corner.turn {
                0 => [moved.x, moved.y],
                1 => [-moved.y, moved.x],
                2 => [-moved.x, -moved.y],
                _ => [moved.y, -moved.x],
            };
            let side = |far: usize, part: f64| if far == 1 { part } else { 1.0 - part };
            let weight = side(right, part.x) * side(down, part.y);
            add(MiddlePart { image: &self.middle_images[corner.image], height_scale: corner.height_scale, place: turned, repeats, weight });
        }
    }

    /// The images at the corners of a cell. Each point of the cell needs them, so the last cells are kept.
    fn corners(&self, key: CellKey) -> [Corner; 4] {
        let slot = &self.last_cells[(key.0 as i64 + key.1 * 31 + key.2 * 1009).rem_euclid(self.last_cells.len() as i64) as usize];
        if let Some((_, corners)) = slot.lock().unwrap().filter(|(kept, _)| *kept == key) {
            return corners;
        }
        let corners = self.pick_corners(key);
        *slot.lock().unwrap() = Some((key, corners));
        corners
    }

    fn pick_corners(&self, (side, column, row): CellKey) -> [Corner; 4] {
        struct Node {
            /// Whole metres.
            height: f64,
            place: DVec2,
            soil: usize,
            beach: bool,
        }
        let nodes: [[Node; 3]; 3] = std::array::from_fn(|down| std::array::from_fn(|right| {
            let at = DVec2::new((column + right as i64) as f64, (row + down as i64) as f64) * self.cell();
            let up = Page { side, at }.up(self.mapping.radius);
            let base = self.base(up, 0.0);
            let (height, beach) = self.compose(&base, 0.0);
            Node { height: height.trunc(), place: from_above(up), soil: base.kinds.soil, beach: beach > 0.0 }
        }));
        CORNERS.map(|(right, down)| {
            let (node, next, below) = (&nodes[down][right], &nodes[down][right + 1], &nodes[down + 1][right]);
            let rise = DVec2::new(next.height - node.height, below.height - node.height);
            // The rise along the two axes of the images.
            let along = DVec2::new((next.place - node.place).normalize().dot(rise), (below.place - node.place).normalize().dot(rise));
            let size = along.abs();
            let slope = size.max_element() / self.cell();
            let band = if slope > STEEP { 2 } else if slope > SLOPE { 1 } else { 0 };
            let cell = DVec2::new((column + right as i64) as f64, (row + down as i64) as f64);
            let [chance, turn] = random(((cell + 0.1).trunc() / 3.0).trunc());
            let second = size.y > size.x;
            let steepest = if second { along.y } else { along.x };
            let falls = steepest <= 0.0;
            let turn = if band == 0 && !node.beach {
                (turn * 3.0) as usize
            } else {
                usize::from(!second) + 2 * usize::from(falls != (side > 1))
            };
            let soil = if node.beach { 0 } else { node.soil };
            let set = self.settings.soils[soil % self.settings.soils.len()].set;
            let layers = &self.settings.soil_sets[set].middle;
            let picked = pick(&layers.each_ref().map(|layer| layer.weight), BANDS[band].clone(), chance as f32);
            Corner { image: self.middle_places[set][picked], height_scale: layers[picked].height_scale.into(), turn }
        })
    }
}

/// One of the layers of `band`, by their weights.
fn pick(weights: &[f32; MIDDLE_LAYERS], band: std::ops::Range<usize>, chance: f32) -> usize {
    let total: f32 = weights[band.clone()].iter().sum();
    let mut sum = 0.0;
    let last = band.end - 1;
    // The last one whose limit the chance has passed, as the shader goes through them.
    let mut picked = band.start;
    for layer in band.start..last {
        sum += weights[layer];
        if chance >= sum / total {
            picked = layer + 1;
        }
    }
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layer_is_picked_by_its_weight() {
        // The weights of a soil of the game: 6, 2, 1 and 1.5 of 10.5 for flat ground.
        let weights = [6.0, 2.0, 1.0, 1.5, 1.0, 1.0, 3.0, 1.0];
        let picked = |band: usize, chance: f32| pick(&weights, BANDS[band].clone(), chance);
        assert_eq!([0.0, 0.571, 0.572, 0.761, 0.762, 0.857, 0.858, 0.999].map(|chance| picked(0, chance)), [0, 0, 1, 1, 2, 2, 3, 3]);
        assert_eq!([(1, 0.49), (1, 0.5), (2, 0.74), (2, 0.76)].map(|(band, chance)| picked(band, chance)), [4, 5, 6, 7]);
    }

    #[test]
    fn a_place_on_the_cube_goes_back_to_its_direction() {
        for up in [[0.9, 0.2, -0.3], [-0.9, 0.2, -0.3], [0.1, 0.8, 0.3], [0.1, -0.8, 0.3], [0.2, 0.3, 0.9], [0.2, 0.3, -0.9]] {
            let up = DVec3::from(up).normalize();
            let page = Page::of(up, 1000.0);
            assert!((page.up(1000.0) - up).length() < 1e-12, "{up} {}", page.side);
            assert!(page.at.abs().max_element() <= 1000.0);
        }
        assert_eq!([DVec3::X, -DVec3::X, DVec3::Y, -DVec3::Y, DVec3::Z, -DVec3::Z].map(|up| Page::of(up, 1.0).side), [0, 1, 2, 3, 4, 5]);
    }
}
