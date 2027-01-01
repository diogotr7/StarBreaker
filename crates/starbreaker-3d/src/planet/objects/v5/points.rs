//! Where a plant or a rock of a tech v5 body can stand ([`Cell::points`]), and the random numbers of a point.
//!
//! Each side of the cube around the body is cut into base cells, and a base cell is cut in four again and again. Each square has
//! one point at a random place in it, and the point has a number: the squares are counted level by level, each level in the
//! order of its quarters. The size of a square is the free space that its object has.
//!
//! The game keeps a point as whole steps from the centre of a large patch ([`Lattice`]), and reads the ground there and not
//! at the point itself.

use glam::{DVec2, DVec3};

use super::super::cells::{FACES, on_face, span};

/// The levels of the squares under a base cell that have points.
pub(super) const DEPTHS: std::ops::RangeInclusive<u32> = 2..=8;
/// How often a side of the cube is cut in half for its base cells and for the patches of the lattice.
const BASE_LEVEL: i32 = 14;
const PATCH_LEVEL: i32 = 7;
/// The lattice of a patch: its side in metres, and the steps of it (`SlimLattice`, 17 bits).
const LATTICE: f64 = 21_000.0;
const LATTICE_STEP: f64 = LATTICE / 131_072.0;

/// Salts of the random numbers: of the points, of the objects and of the thinning.
const POINT_SALT: u32 = 0x9E37_79B9;
const OBJECT_SALT: u32 = 0x632B_E5AB;
const THIN_SALT: u32 = 0x2F6B_8E31;
const TURN_SALT: u32 = 0x68E3_1DA4;
/// Objects that stay in a square near the corner of the cube, against the middle of a side: `CubeAreaAverageDensity`, and 3 / tau for
/// the mean of a side. The first is a default of the console of the game, in no file.
const THINNING: f64 = 1.29 * 3.0 / std::f64::consts::TAU;

/// A base cell: its side of the cube, and its column and row counted from the middle of the side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) struct Cell {
    pub side: usize,
    pub place: [i32; 2],
}

/// A point of a square. The places are metres on the side of the cube, from its middle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Point {
    pub number: u32,
    /// The square: its number on its level, its corner and the length of its side.
    pub square: u32,
    pub corner: DVec2,
    pub size: f64,
    /// Where a large object stands, and where the ground cover does.
    pub large: DVec2,
    pub cover: DVec2,
    /// The random number of the point, 24 bits.
    pub random: u32,
}

impl Point {
    /// Its random number, 0 to 1.
    pub(super) fn random_part(&self) -> f64 {
        f64::from(self.random) / RANDOM_NUMBERS
    }
}

/// `LowBiasHashFunction`.
fn hash(mut value: u32) -> u32 {
    value ^= value >> 16;
    value = value.wrapping_mul(0x7feb_352d);
    value ^= value >> 15;
    value = value.wrapping_mul(0x846c_a68b);
    value ^ value >> 16
}

/// How many random numbers of 24 bits there are.
const RANDOM_NUMBERS: f64 = 16_777_216.0;

/// 0 to 1, in 24 bits.
fn part(hash: u32) -> f64 {
    f64::from(hash >> 8) / RANDOM_NUMBERS
}

/// A random number from 0 to 1 for one choice of an object (`GetSeed_Pop`).
pub(super) fn chance(seed: u32) -> f64 {
    part(hash(seed ^ OBJECT_SALT))
}

/// The number of an object, 0 to 255, by its column and row in the [`Lattice`] (`SlimWindPhase`). The game keeps the column and 15 of
/// the 17 bits of the row in the word that it is made of.
pub(super) fn own_number(column: u32, row: u32) -> f64 {
    255.0 * part(hash(column & 0x1_FFFF | row << 17))
}

/// The number of the first square of a level.
pub(super) fn first_number(depth: u32) -> u32 {
    (4_u32.pow(depth) - 1) / 3
}

/// The column and the row of a square that is counted by its quarters.
fn column_row(square: u32, depth: u32) -> [u32; 2] {
    let bits = |from: u32| (0..depth).fold(0, |sum, bit| sum | (square >> (2 * bit + from) & 1) << bit);
    [bits(0), bits(1)]
}

/// Metres of the side of a base cell.
pub(super) fn cell_size(radius: f64) -> f64 {
    2.0 * radius / f64::from(BASE_LEVEL).exp2()
}

/// The base cells that can have a point within `angle` of the direction `centre`.
pub(super) fn cells_near(radius: f64, centre: DVec3, angle: f64) -> Vec<Cell> {
    let half = 1 << (BASE_LEVEL - 1);
    let size = cell_size(radius);
    // The middle of a cell is no farther from its points than half of its diagonal.
    let nearest = (angle + size / radius * std::f64::consts::FRAC_1_SQRT_2).min(std::f64::consts::PI).cos();
    (0..FACES.len())
        .flat_map(|side| {
            let range = |[low, high]: [f64; 2]| ((low * f64::from(half)).floor() as i32).max(-half)..((high * f64::from(half)).ceil() as i32).min(half);
            let [columns, rows] = span(side, centre, angle).map_or([0..0, 0..0], |spans| spans.map(range));
            columns.flat_map(move |column| rows.clone().map(move |row| Cell { side, place: [column, row] }))
        })
        .filter(|cell| on_face(radius, cell.side, cell.place.map(|at| (f64::from(at) + 0.5) * size)).dot(centre) >= nearest)
        .collect()
}

impl Cell {
    pub(super) fn seed(self) -> u32 {
        let [column, row] = self.place.map(|at| at as u32);
        hash(column.wrapping_mul(0x1f12_3bb5).wrapping_add(row.wrapping_mul(0x0549_1333)))
    }

    /// The points of a level, by the number of their square.
    pub(super) fn points(self, radius: f64, depth: u32) -> impl Iterator<Item = Point> {
        let size = cell_size(radius) / f64::from(1_u32 << depth);
        let seed = self.seed();
        let start = DVec2::from(self.place.map(f64::from)) * cell_size(radius);
        (0..4_u32.pow(depth)).map(move |square| {
            let number = first_number(depth) + square;
            let random = point_hash(seed, number);
            let draw = |shift: u32| hash(random.wrapping_add(shift) ^ POINT_SALT);
            let shift = DVec2::new(part(draw(0)), part(draw(13))) * size;
            let corner = start + DVec2::from(column_row(square, depth).map(f64::from)) * size;
            Point { number, square, corner, size, large: corner + shift, cover: corner + shift * 0.1, random: draw(29) >> 8 }
        })
    }

    /// The direction of the middle of its patch.
    pub(super) fn patch_centre(self, radius: f64) -> DVec3 {
        let patch = 2.0 * radius / f64::from(PATCH_LEVEL).exp2();
        on_face(radius, self.side, self.place.map(|at| (f64::from(at >> (BASE_LEVEL - PATCH_LEVEL)) + 0.5) * patch))
    }

    /// The direction of its middle, and an angle from it that no point of it is beyond.
    pub(in super::super) fn circle(self, radius: f64) -> (DVec3, f64) {
        let size = cell_size(radius);
        (on_face(radius, self.side, self.place.map(|at| (f64::from(at) + 0.5) * size)), (size * std::f64::consts::FRAC_1_SQRT_2 + LATTICE_STEP) / radius)
    }

    /// The place of a direction on the side of the cube, in metres.
    pub(super) fn on_side(self, radius: f64, up: DVec3) -> DVec2 {
        let (first, second, axis, _) = FACES[self.side];
        DVec2::new(up[first], up[second]) * (radius / up[axis].abs())
    }

    /// Whether the object of a point stays. A square near a corner of the cube is smaller on the body than one in the middle
    /// of a side, so the game takes some of its objects away (`CubeAreaThinningKeeps`). `at` is on the side, in metres.
    pub(super) fn keeps(self, radius: f64, point: &Point, depth: u32, at: DVec2) -> bool {
        part(rank(self.seed(), point.square, depth)) * stretch(radius, at) < THINNING
    }
}

/// How much smaller a square is on the body than in the middle of a side of the cube.
fn stretch(radius: f64, at: DVec2) -> f64 {
    (1.0 + (at / radius).length_squared()).powf(1.5)
}

/// The part of the objects that [`Cell::keeps`] (`CubeAreaThinningKeepFraction`).
pub(super) fn kept_part(radius: f64, at: DVec2) -> f64 {
    (THINNING / stretch(radius, at)).min(1.0)
}

/// The place of a direction on the side of the cube that it goes through, in metres.
pub(super) fn on_cube(radius: f64, up: DVec3) -> DVec2 {
    let axis = up.abs().max_position();
    let side = FACES.iter().position(|(.., own, _)| *own == axis).expect("each axis has two sides");
    Cell { side, place: [0; 2] }.on_side(radius, up)
}

fn point_hash(seed: u32, number: u32) -> u32 {
    hash(seed.wrapping_mul(POINT_SALT).wrapping_add(number))
}

/// The order in which the points of a level go away. The four quarters of each square go one after the other, so that no
/// place gets empty.
fn rank(seed: u32, square: u32, depth: u32) -> u32 {
    let mut rank = hash(seed ^ THIN_SALT);
    for level in 1..=depth {
        let shift = 2 * (depth - level);
        let parent = first_number(level - 1) + (square >> (shift + 2));
        let quarter = (square >> shift & 3) ^ (hash(point_hash(seed, parent) ^ THIN_SALT) & 3);
        let digit = ((quarter ^ quarter >> 1) & 1) << 1 | quarter >> 1;
        rank = digit << 30 | rank >> 2;
    }
    let turn = hash((seed ^ TURN_SALT).wrapping_add(depth.wrapping_mul(POINT_SALT)));
    const FIRST: u32 = 0xC000_0000;
    (rank ^ turn) & FIRST | rank.wrapping_add(turn) & !FIRST
}

/// The lattice of a patch: a flat square that touches the ground at its middle.
pub(super) struct Lattice {
    axes: [DVec3; 3],
    /// From the centre of the body to the middle of the patch.
    distance: f64,
}

impl Lattice {
    /// `height` is that of the ground in the middle of the patch. The game keeps the middle in single precision.
    pub(super) fn new(centre: DVec3, radius: f64, height: f64) -> Self {
        let middle = (centre * (radius + height)).as_vec3().as_dvec3();
        let distance = middle.length();
        let up = middle / distance;
        let side = if up.z >= 0.0 { 1.0 } else { -1.0 };
        let scale = -1.0 / (side + up.z);
        let mixed = up.x * up.y * scale;
        let first = DVec3::new(1.0 + side * up.x * up.x * scale, side * mixed, -side * up.x);
        let second = DVec3::new(mixed, side + up.y * up.y * scale, -up.y);
        Self { axes: [first, second, up], distance }
    }

    /// The direction of the nearest point of the lattice, and the number of an object there.
    pub(super) fn snap(&self, up: DVec3) -> (DVec3, f64) {
        let [first, second, middle] = self.axes;
        let steps = [first, second].map(|axis| ((up.dot(axis) * self.distance + LATTICE / 2.0) / LATTICE_STEP + 0.5).floor());
        let [x, y] = steps.map(|steps| steps * LATTICE_STEP - LATTICE / 2.0);
        let rest = (self.distance * self.distance - x * x - y * y).sqrt();
        let [column, row] = steps.map(|steps| steps as u32);
        (((first * x + second * y + middle * rest) / self.distance).normalize(), own_number(column, row))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RADIUS: f64 = 1e6;

    #[test]
    fn the_squares_of_a_level_fill_the_cell_and_hold_their_points() {
        let cell = Cell { side: 1, place: [-3, 7] };
        let size = cell_size(RADIUS);
        let start = DVec2::new(-3.0, 7.0) * size;
        for depth in DEPTHS {
            let points: Vec<Point> = cell.points(RADIUS, depth).collect();
            let area: f64 = points.iter().map(|point| point.size * point.size).sum();
            assert!((area - size * size).abs() < 1e-6);
            for point in &points {
                for at in [point.large, point.cover] {
                    assert!((at - point.corner).min_element() >= 0.0 && (at - point.corner).max_element() < point.size);
                    assert!((at - start).min_element() >= 0.0 && (at - start).max_element() < size);
                }
            }
        }
    }

    /// The parent of a square is the one that it is a quarter of.
    #[test]
    fn a_square_lies_in_the_one_with_a_quarter_of_its_number() {
        let cell = Cell { side: 4, place: [100, -100] };
        let parents: Vec<Point> = cell.points(RADIUS, 4).collect();
        for point in cell.points(RADIUS, 5) {
            let from = point.corner - parents[point.square as usize / 4].corner;
            assert!(from.min_element() >= 0.0 && from.max_element() < 2.0 * point.size, "{from}");
        }
    }

    #[test]
    fn the_lattice_moves_a_point_by_half_a_step_at_most() {
        for up in [DVec3::new(-0.612, 0.6, 0.52), DVec3::new(0.3, -0.2, -0.9)].map(DVec3::normalize) {
            let lattice = Lattice::new(up, RADIUS, 1700.0);
            let near = (up + DVec3::new(0.003, 0.002, -0.001)).normalize();
            let (snapped, number) = lattice.snap(near);
            assert!((snapped - near).length() * RADIUS < LATTICE_STEP * 0.72);
            let (again, same) = lattice.snap(snapped);
            assert!((again - snapped).length() * RADIUS < 1e-6 && same == number);
        }
    }

    #[test]
    fn the_cells_near_a_place_have_the_place_and_no_cell_twice() {
        for up in [DVec3::new(-0.612, 0.6, 0.52), DVec3::new(1.0, 1.0, 1.0), DVec3::Z].map(DVec3::normalize) {
            let cells = cells_near(RADIUS, up, 300.0 / RADIUS);
            let holds = |cell: &Cell| {
                let (_, _, axis, side) = FACES[cell.side];
                up[axis] * side > 0.0 && {
                    let from = cell.on_side(RADIUS, up) / cell_size(RADIUS) - DVec2::from(cell.place.map(f64::from));
                    from.min_element() >= 0.0 && from.max_element() <= 1.0
                }
            };
            assert!(cells.iter().any(holds), "{up}");
            assert!((1..cells.len()).all(|index| !cells[..index].contains(&cells[index])));
            assert!((10..250).contains(&cells.len()), "{}", cells.len());
        }
    }

    /// More objects stay in the middle of a side than at its corners, but no more than all.
    #[test]
    fn fewer_objects_stay_near_a_corner_of_the_cube() {
        let kept = |place: [i32; 2]| {
            let cell = Cell { side: 0, place };
            cell.points(RADIUS, 6).filter(|point| cell.keeps(RADIUS, point, 6, point.large)).count() as f64 / 4096.0
        };
        let (middle, corner) = (kept([0, 0]), kept([8191, 8191]));
        assert!((middle - THINNING).abs() < 0.02 && (corner - THINNING / 27_f64.sqrt()).abs() < 0.02, "{middle} {corner}");
    }
}
