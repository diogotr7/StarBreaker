//! Where an object can stand: the cells on the faces of a cube around the body ([`cells_near`]) and the points in a cell
//! ([`Cell::points`]).
//!
//! A cell is a square of about 600 m. Every cell takes its points from the same table ([`point_table`]): points that
//! are at least 7 steps apart, thrown on a square of 600 x 600 steps. Near the edge of a face there are strips with no
//! cell, or with cells of two faces, as in the game.

use glam::DVec3;
use rayon::prelude::*;

/// Metres on the cube from one cell to the next.
pub(super) const CELL: f64 = 600.0;
/// Metres of a step of the table.
const STEP: f64 = 4.5;
/// The longest side of a cell, in metres.
const LONGEST_SIDE: f32 = 20_000.0;

/// The axes along the columns and the rows of a face, its own axis, and the side of the body.
pub(super) const FACES: [(usize, usize, usize, f64); 6] = [(1, 2, 0, 1.0), (1, 2, 0, -1.0), (0, 2, 1, 1.0), (0, 2, 1, -1.0), (0, 1, 2, 1.0), (0, 1, 2, -1.0)];

/// A point of the table, in steps from the corner of the cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TablePoint {
    pub column: u32,
    pub row: u32,
    /// It goes into the seed.
    pub id: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Cell {
    /// Column and row on its face, from the middle of the face.
    pub place: [i32; 2],
    /// The direction of its centre.
    pub up: DVec3,
    /// The directions of its sides.
    pub sides: [DVec3; 2],
    /// The lengths of its sides in metres.
    pub size: [f64; 2],
}

/// The cells with a centre at most `angle` away from the direction `centre`, on a body of `radius` metres.
pub(super) fn cells_near(radius: f64, centre: DVec3, angle: f64) -> Vec<Cell> {
    let last = (radius / CELL) as i32;
    let nearest = angle.min(std::f64::consts::PI).cos();
    (0..FACES.len()).into_par_iter()
        .flat_map(|face| {
            let range = |[low, high]: [f64; 2]| ((low * radius / CELL).floor() as i32).max(-last)..((high * radius / CELL).ceil() as i32).min(last) + 1;
            let [columns, rows] = span(face, centre, angle).map_or([0..0, 0..0], |spans| spans.map(range));
            columns.into_par_iter().flat_map_iter(move |column| {
                rows.clone().filter_map(move |row| {
                    (direction(radius, face, [column, row]).dot(centre) >= nearest).then(|| Cell::new(radius, face, [column, row]))
                })
            })
        })
        .collect()
}

/// Where the circle of `angle` around the direction `centre` can be on a face: the lowest and the highest place along the
/// columns and along the rows, as parts of the radius. `None` if it is not on the face.
pub(super) fn span(face: usize, centre: DVec3, angle: f64) -> Option<[[f64; 2]; 2]> {
    let (along_columns, along_rows, axis, side) = FACES[face];
    // No direction is nearer to its face than this, and none in the circle has a part that differs by more than the
    // angle.
    let toward = [(centre[axis] * side - angle).max(1.0 / 3.0_f64.sqrt()), (centre[axis] * side + angle).min(1.0)];
    (toward[0] <= toward[1]).then(|| [along_columns, along_rows].map(|along| {
        let ends = [centre[along] - angle, centre[along] + angle].into_iter().flat_map(|part| toward.map(|toward| part / toward));
        ends.fold([f64::MAX, f64::MIN], |[low, high], end| [low.min(end), high.max(end)])
    }))
}

/// The direction of a place on a face, in metres from the middle of the face.
pub(super) fn on_face(radius: f64, face: usize, [x, y]: [f64; 2]) -> DVec3 {
    let (along_columns, along_rows, axis, side) = FACES[face];
    let mut at = DVec3::ZERO;
    at[along_columns] = x;
    at[along_rows] = y;
    at[axis] = side * radius;
    at.normalize()
}

fn direction(radius: f64, face: usize, place: [i32; 2]) -> DVec3 {
    on_face(radius, face, place.map(|at| f64::from(at) * CELL))
}

impl Cell {
    fn new(radius: f64, face: usize, place: [i32; 2]) -> Self {
        let up = direction(radius, face, place);
        let [column, row] = place;
        let sides = [[column + 1, row], [column, row + 1]].map(|next| (direction(radius, face, next) - up) * radius);
        // The second side only gives a length: the direction is at right angles to the first one.
        let first = sides[0].normalize();
        Self { place, up, sides: [first, up.cross(first)], size: sides.map(|side| f64::from((side.length() as f32).min(LONGEST_SIDE))) }
    }

    /// The direction of its middle, and an angle from it that no point of it is beyond, with `reach` metres around each point.
    pub(super) fn circle(&self, radius: f64, reach: f64) -> (DVec3, f64) {
        (self.up, (CELL + reach) / radius)
    }

    /// The points of the cell on the flat square `height` metres from the centre of the body, with their ids.
    pub(super) fn points<'a>(&'a self, table: &'a [TablePoint], height: f64) -> impl Iterator<Item = (DVec3, u32)> + 'a {
        let [columns, rows] = self.size.map(|size| (size / STEP) as u32);
        let table = &table[..table.partition_point(|point| point.column <= columns)];
        let last_column = table.last().map(|point| point.column);
        table.iter().enumerate()
            .filter(move |(index, point)| {
                // The game leaves out the last point of the last column when the table has more points in that column.
                let more = table.get(index + 1).is_some_and(|next| next.column == point.column && next.row > rows);
                point.row <= rows && !(more && Some(point.column) == last_column)
            })
            .map(move |(_, point)| {
                let along = |steps: u32, axis: usize| self.sides[axis] * (f64::from(steps) * STEP - self.size[axis] * 0.5);
                (self.up * height + along(point.column, 0) + along(point.row, 1), point.id)
            })
    }

    /// Whether a point, given from the centre of the cell, is over the square of the cell.
    pub(super) fn holds(&self, from_centre: DVec3) -> bool {
        self.sides.iter().zip(self.size).all(|(side, size)| from_centre.dot(side.as_vec3().as_dvec3()).abs() <= f64::from((size * 0.5) as f32))
    }
}

/// The points of every cell, by column and then by row.
pub(super) fn point_table() -> Vec<TablePoint> {
    let mut ids = MersenneTwister::new(33);
    let mut table: Vec<_> = scatter().into_iter().map(|[x, y]| TablePoint { column: x as u32, row: y as u32, id: ids.next() }).collect();
    table.sort_by_key(|point| (point.column, point.row));
    table
}

/// Points on a square of 600 x 600 that are at least 7 apart, after Bridson: each point throws up to 30 others around
/// it, 7 to 14 away, and the first one with enough room stays. All numbers have 32 bits, so the order of the
/// operations is part of the result.
fn scatter() -> Vec<[f32; 2]> {
    const SIDE: f32 = 600.0;
    const DISTANCE: f32 = 7.0;
    const TRIES: u32 = 30;
    // A square of the grid has room for one point.
    let per_metre = 1.0 / (DISTANCE * 0.999 / 2.0_f32.sqrt());
    let squares = (SIDE * per_metre).ceil() as usize;
    let square = |at: f32| ((at * per_metre) as i32).clamp(0, squares as i32 - 1) as usize;
    let mut seed = 0;
    let mut roll = || {
        seed += 1;
        unit(seed - 1)
    };

    let mut points = vec![[roll() * SIDE, roll() * SIDE]];
    let mut grid = vec![None; squares * squares];
    grid[square(points[0][1]) * squares + square(points[0][0])] = Some(0);
    let mut open = vec![0];
    while !open.is_empty() {
        let picked = (roll() * (open.len() as f32 - 1e-4)) as usize;
        let [from_x, from_y] = points[open[picked]];
        let found = (0..TRIES).find_map(|_| {
            let [x, y] = loop {
                let [x, y] = [roll(), roll()].map(|part| part * 4.0 - 2.0);
                let square = y * y + x * x;
                if square > 1.0 && square <= 4.0 {
                    break [x * DISTANCE + from_x, y * DISTANCE + from_y];
                }
            };
            let inside = [x, y].iter().all(|at| (0.0..=SIDE).contains(at));
            let crowded = || {
                (square(y - DISTANCE)..=square(y + DISTANCE)).any(|row| (square(x - DISTANCE)..=square(x + DISTANCE)).any(|column| {
                    grid[row * squares + column].filter(|other| *other != open[picked]).is_some_and(|other: usize| {
                        let [other_x, other_y] = points[other];
                        DISTANCE * DISTANCE > (y - other_y) * (y - other_y) + (x - other_x) * (x - other_x)
                    })
                }))
            };
            (inside && !crowded()).then_some([x, y])
        });
        match found {
            Some([x, y]) => {
                grid[square(y) * squares + square(x)] = Some(points.len());
                open.push(points.len());
                points.push([x, y]);
            }
            None => {
                open.swap_remove(picked);
            }
        }
    }
    points
}

/// A number from 0 to 1 for each seed.
fn unit(seed: u32) -> f32 {
    let mut key = (seed ^ 0xbc_602f).wrapping_mul(0x9e37_79b9);
    key ^= (key << 6) ^ (key >> 26);
    key = key.wrapping_mul(0x9e37_79b9);
    ((key << 5) ^ (key >> 12)).wrapping_add(key) as f32 * 2.0_f32.powi(-32)
}

/// The generator MT19937.
struct MersenneTwister {
    state: [u32; 624],
    next: usize,
}

impl MersenneTwister {
    fn new(seed: u32) -> Self {
        let mut state = [seed; 624];
        for index in 1..state.len() {
            let last = state[index - 1];
            state[index] = 0x6c07_8965_u32.wrapping_mul(last ^ (last >> 30)).wrapping_add(index as u32);
        }
        Self { state, next: 624 }
    }

    fn next(&mut self) -> u32 {
        if self.next == self.state.len() {
            for index in 0..624 {
                let bits = (self.state[index] & 0x8000_0000) | (self.state[(index + 1) % 624] & 0x7fff_ffff);
                self.state[index] = self.state[(index + 397) % 624] ^ (bits >> 1) ^ if bits & 1 == 1 { 0x9908_b0df } else { 0 };
            }
            self.next = 0;
        }
        let mut bits = self.state[self.next];
        self.next += 1;
        bits ^= bits >> 11;
        bits ^= (bits << 7) & 0x9d2c_5680;
        bits ^= (bits << 15) & 0xefc6_0000;
        bits ^ (bits >> 18)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The numbers of an independent port in Python (WOR-4746), whose objects are those of a game frame.
    #[test]
    fn the_table_is_the_one_of_the_game() {
        let table = point_table();
        let point = |column, row, id| TablePoint { column, row, id };
        assert_eq!((table.len(), table[0], table[1], *table.last().unwrap()), (4584, point(0, 14, 3_836_481_754), point(0, 38, 2_726_327_328), point(599, 596, 3_523_601_217)));
        assert_eq!(table.iter().fold(0, |all, point| all ^ point.id), 0xc3df_8e13);
        assert_eq!(table.iter().filter(|point| point.column <= 133 && point.row <= 133).count(), 234);
    }

    #[test]
    fn the_generator_gives_the_known_numbers() {
        let mut generator = MersenneTwister::new(5489);
        assert_eq!([generator.next(), generator.next()], [3_499_211_612, 581_869_302]);
        // The number that the C++ standard names for this seed.
        (0..9997).for_each(|_| { generator.next(); });
        assert_eq!(generator.next(), 4_123_659_995);
    }

    #[test]
    fn the_last_column_loses_its_last_point_when_the_table_has_more() {
        let table: Vec<_> = [(0, 0), (0, 100), (0, 120), (133, 5), (133, 60), (133, 140), (134, 0)].iter().enumerate()
            .map(|(id, &(column, row))| TablePoint { column, row, id: id as u32 }).collect();
        let cell = Cell { place: [0; 2], up: DVec3::Z, sides: [DVec3::X, DVec3::Y], size: [600.0, 500.0] };
        let ids = |cell: Cell| cell.points(&table, 10.0).map(|(_, id)| id).collect::<Vec<_>>();
        // 500 m are 111 steps. Column 0 only loses what is outside, column 133 also the point before that.
        assert_eq!(ids(cell), [0, 1, 3]);
        assert_eq!(ids(Cell { size: [600.0, 600.0], ..cell }), [0, 1, 2, 3]);
        assert_eq!(cell.points(&table, 10.0).next().unwrap().0, DVec3::new(-300.0, -250.0, 10.0));
    }

    /// The rows run to the other side on three of the faces, because the second side is `up x first`.
    #[test]
    fn a_cell_has_a_right_handed_frame_on_every_face() {
        let radius = 60_000.0;
        for face in 0..6 {
            let cell = Cell::new(radius, face, [3, -2]);
            let (along_columns, along_rows, axis, side) = FACES[face];
            assert!((cell.up[axis] * radius - side * radius).abs() < 50.0 && (cell.up[along_columns] * radius - 1800.0).abs() < 2.0 && (cell.up[along_rows] * radius + 1200.0).abs() < 2.0);
            assert!(cell.sides[0][along_columns] > 0.99 && cell.sides[0].cross(cell.sides[1]).dot(cell.up) > 0.99);
            assert!(cell.size.iter().all(|size| (598.0..600.0).contains(size)), "{:?}", cell.size);
        }
    }

    #[test]
    fn the_cells_near_a_place_are_those_of_a_circle_also_over_an_edge() {
        let radius = 60_000.0;
        // At an edge the cells of the cube are seen from the side, so there are more of them.
        for (centre, count) in [(DVec3::X, 60..=95), (DVec3::new(1.0, 1.0, 0.0).normalize(), 150..=260)] {
            let near = cells_near(radius, centre, 3000.0 / radius);
            assert!(count.contains(&near.len()), "{}", near.len());
            assert!(near.iter().all(|cell| cell.up.angle_between(centre) * radius <= 3000.0 + 1e-6));
        }
        // 100 cells to each side of the middle.
        assert_eq!(cells_near(radius, DVec3::X, 4.0).len(), 6 * 201 * 201);
    }
}
