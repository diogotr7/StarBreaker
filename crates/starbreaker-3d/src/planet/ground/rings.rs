//! The mesh of an area and of the ground around it, without heights: [`AreaMesh::of`].
//!
//! The grid of the area is the middle of one side of a cube around the body. Rings go around it to the edge of
//! that side, each with cells twice as wide as the one inside it and [`RING_CELLS`] cells across. So from any place
//! in the area a cell of the rings looks about equally large. Two rings share the points where they meet, and a cell
//! with a point of the finer side in the middle of its edge is cut into triangles: the ground has no gaps.
//!
//! The relief is full to [`FULL_RELIEF`] from the centre and gone at the edge of the cube side. The rest of the body
//! ([`AreaMesh::rest`]) starts there with the same points and is smooth: loops of points on the way to the far side.

use std::f64::consts::{FRAC_PI_4, PI};

use glam::DVec3;

use super::area::Area;

/// Cells from the inner to the outer side of a ring. Chosen: a cell is then at most 1/128 of the way from the area
/// to it.
const RING_CELLS: usize = 128;
/// Where the relief and the near colours start to fade out, as an angle from the centre along the grid. Chosen: on a
/// body of 1000 km that is 390 km away, the horizon from 76 km up.
pub(in crate::planet) const FULL_RELIEF: f64 = FRAC_PI_4 / 2.0;
/// Where they are gone.
pub(in crate::planet) const NO_RELIEF: f64 = FRAC_PI_4;
/// The widest cell of the smooth rest, as wide as those of the whole body.
const REST_CELL: f64 = 2.0 * PI / 256.0;

/// A point of the ground.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::planet) struct GroundPoint {
    /// From the centre of the body.
    pub up: DVec3,
    /// Metres to the next point.
    pub step: f64,
    /// How much relief and near colour it has, 0 to 1.
    pub relief: f64,
}

/// Faces of a mesh: the corners of all faces, and the first corner of each with the end.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::planet) struct Faces {
    pub corners: Vec<i32>,
    pub offsets: Vec<i32>,
}

/// The mesh of an area with its rings, and the smooth rest of the body. All faces look out.
pub(in crate::planet) struct AreaMesh<'a> {
    area: &'a Area,
    /// The points of the rings. Those of the grid come before them.
    rings: Vec<GroundPoint>,
    pub faces: Faces,
    /// Directions from the centre of the body.
    pub rest: Vec<DVec3>,
    pub rest_faces: Faces,
}

/// The lines of a ring, for its columns and for its rows.
struct Ring {
    /// Angles from the centre of the area.
    lines: Vec<f64>,
    /// The first and the last line of the square inside the ring.
    inner: [usize; 2],
    /// The angle between two lines.
    step: f64,
}

/// The rings around the area, from the inside.
fn rings(area: &Area) -> Vec<Ring> {
    let mut lines: Vec<f64> = (0..=area.steps()).map(|index| area.line(index)).collect();
    let mut edge = area.half_angle();
    let mut step = 2.0 * edge / f64::from(area.steps());
    let mut rings = Vec::new();
    while edge < NO_RELIEF {
        step *= 2.0;
        // The last ring ends at the edge of the cube side.
        let room = ((NO_RELIEF - edge) / step).round() as usize;
        let (cells, wide) = if room <= RING_CELLS { (room.max(1), (NO_RELIEF - edge) / room.max(1) as f64) } else { (RING_CELLS, step) };
        // Each second line of the inside. With an odd number of cells the last one keeps its width.
        let inside: Vec<f64> = lines.iter().copied().step_by(2).chain((lines.len() % 2 == 0).then(|| lines[lines.len() - 1])).collect();
        let outside = |cell: usize| if cell == cells && room <= RING_CELLS { NO_RELIEF } else { edge + wide * cell as f64 };
        let inner = [cells, cells + inside.len() - 1];
        lines = (1..=cells).rev().map(|cell| -outside(cell)).chain(inside).chain((1..=cells).map(outside)).collect();
        edge = outside(cells);
        rings.push(Ring { lines: lines.clone(), inner, step });
    }
    rings
}

impl Ring {
    /// Points that the inside does not have.
    fn points(&self) -> usize {
        self.lines.len().pow(2) - (self.inner[1] - self.inner[0] + 1).pow(2)
    }
}

/// The number of points of the rings around `area`.
pub(super) fn ring_points(area: &Area) -> u64 {
    rings(area).iter().map(|ring| ring.points() as u64).sum()
}

/// The points on the sides of a square, from the south-west corner: along the south, east, north and west side. The south
/// and the north side go east, the others go north.
struct Sides([Vec<i32>; 4]);

impl Sides {
    fn of(lines: usize, id: impl Fn(usize, usize) -> i32) -> Self {
        let last = lines - 1;
        Self([
            (0..lines).map(|column| id(column, 0)).collect(),
            (0..lines).map(|row| id(last, row)).collect(),
            (0..lines).map(|column| id(column, last)).collect(),
            (0..lines).map(|row| id(0, row)).collect(),
        ])
    }

    /// The points once around, against the clock as seen from above.
    fn around(&self) -> Vec<i32> {
        let [south, east, north, west] = &self.0;
        let last = south.len() - 1;
        south[..last].iter().chain(&east[..last]).chain(north[1..].iter().rev()).chain(west[1..].iter().rev()).copied().collect()
    }
}

impl Faces {
    fn new() -> Self {
        Self { corners: Vec::new(), offsets: vec![0] }
    }

    fn add(&mut self, face: &[i32]) {
        self.corners.extend(face);
        self.offsets.push(self.corners.len() as i32);
    }

    /// A cell that can have a point in the middle of its first edge.
    fn add_cell(&mut self, cell: [i32; 4], middle: Option<i32>) {
        let [first, second, third, fourth] = cell;
        match middle {
            None => self.add(&cell),
            Some(middle) => [[first, middle, fourth], [middle, third, fourth], [middle, second, third]].iter().for_each(|face| self.add(face)),
        }
    }
}

/// Every second point of the side of a square and always the last one, each with the point between it and the next.
fn halved(side: &[i32]) -> Vec<(i32, Option<i32>)> {
    let mut kept: Vec<_> = side.chunks(2).map(|pair| (pair[0], pair.get(1).copied())).collect();
    // With an odd number of cells the last cell keeps its width.
    if side.len().is_multiple_of(2) && let Some(last) = kept.last_mut().and_then(|(_, middle)| middle.take()) {
        kept.push((last, None));
    }
    kept
}

impl<'a> AreaMesh<'a> {
    pub fn of(area: &'a Area) -> Self {
        let side = area.side() as usize;
        let mut faces = Faces::new();
        let cells = (side - 1).pow(2);
        faces.corners.reserve(4 * cells);
        faces.offsets.reserve(cells);
        let id = |column: usize, row: usize| (row * side + column) as i32;
        for row in 0..side - 1 {
            for column in 0..side - 1 {
                faces.add(&[id(column, row), id(column + 1, row), id(column + 1, row + 1), id(column, row + 1)]);
            }
        }
        let mut points = Vec::new();
        let mut sides = Sides::of(side, id);
        for ring in rings(area) {
            sides = add_ring(area, &ring, &sides, &mut points, &mut faces);
        }
        let start: Vec<DVec3> = sides.around().iter().map(|point| points[*point as usize - side * side].up).collect();
        let (rest, rest_faces) = smooth_rest(-DVec3::from(area.centre()), start);
        Self { area, rings: points, faces, rest, rest_faces }
    }

    /// `answer` for each point, in the order of the faces.
    pub fn collect<T: Send>(&self, answer: impl Fn(GroundPoint) -> T + Sync) -> Vec<T> {
        use rayon::prelude::*;
        let mut all = self.area.collect(|up| answer(GroundPoint { up, step: self.area.step(), relief: 1.0 }));
        all.par_extend(self.rings.par_iter().map(|point| answer(*point)));
        all
    }
}

/// Adds the points and the faces of a ring around the square with the sides `inside`. Gives its outer sides.
fn add_ring(area: &Area, ring: &Ring, inside: &Sides, points: &mut Vec<GroundPoint>, faces: &mut Faces) -> Sides {
    let (size, [low, high]) = (ring.lines.len(), ring.inner);
    let [south, east, north, west] = inside.0.each_ref().map(|side| halved(side));
    let mut ids = vec![0; size * size];
    for along in low..=high {
        let place = along - low;
        ids[low * size + along] = south[place].0;
        ids[high * size + along] = north[place].0;
        ids[along * size + low] = west[place].0;
        ids[along * size + high] = east[place].0;
    }
    let first = (area.side() as usize).pow(2);
    let is_inside = |line: usize| (low..=high).contains(&line);
    for row in 0..size {
        for column in (0..size).filter(|column| !(is_inside(row) && is_inside(*column))) {
            ids[row * size + column] = (first + points.len()) as i32;
            let at = [ring.lines[column], ring.lines[row]];
            points.push(GroundPoint { up: area.at(at), step: ring.step * area.radius(), relief: relief(at) });
        }
    }
    let id = |column: usize, row: usize| ids[row * size + column];
    for row in 0..size - 1 {
        for column in 0..size - 1 {
            let [a, b, c, d] = [id(column, row), id(column + 1, row), id(column + 1, row + 1), id(column, row + 1)];
            // The edge that the cell shares with the inside comes first.
            match [column, row].map(|line| (low..high).contains(&line)) {
                [true, true] => {}
                [true, false] if row + 1 == low => faces.add_cell([c, d, a, b], south[column - low].1),
                [true, false] if row == high => faces.add_cell([a, b, c, d], north[column - low].1),
                [false, true] if column + 1 == low => faces.add_cell([b, c, d, a], west[row - low].1),
                [false, true] if column == high => faces.add_cell([d, a, b, c], east[row - low].1),
                _ => faces.add(&[a, b, c, d]),
            }
        }
    }
    Sides::of(size, id)
}

/// The part of the relief at two angles from the centre.
fn relief(at: [f64; 2]) -> f64 {
    let part = ((NO_RELIEF - at[0].abs().max(at[1].abs())) / (NO_RELIEF - FULL_RELIEF)).clamp(0.0, 1.0);
    part * part * (3.0 - 2.0 * part)
}

/// The sphere from the loop `start` to the point `far`. The cells get wider to [`REST_CELL`].
fn smooth_rest(far: DVec3, start: Vec<DVec3>) -> (Vec<DVec3>, Faces) {
    let mut faces = Faces::new();
    let mut around: Vec<i32> = (0..start.len() as i32).collect();
    let mut points = start;
    let way = PI - NO_RELIEF;
    let (mut gone, mut cell) = (0.0, 8.0 * NO_RELIEF / around.len() as f64);
    // The way of each point goes over the sphere, straight away from the area.
    let beside = |up: DVec3| (up - far * up.dot(far)).normalize();
    let mut ways: Vec<(DVec3, f64)> = points.iter().map(|up| (beside(*up), up.angle_between(far))).collect();
    loop {
        cell = (cell * 2.0).min(REST_CELL);
        gone += cell;
        if gone + cell / 2.0 > way {
            break;
        }
        // The loops have fewer points until their cells are as wide as those of the whole body.
        let kept: Vec<(i32, Option<i32>)> = if around.len() as f64 * REST_CELL > 2.0 * PI {
            ways = ways.into_iter().step_by(2).collect();
            around.chunks(2).map(|pair| (pair[0], pair.get(1).copied())).collect()
        } else {
            around.iter().map(|point| (*point, None)).collect()
        };
        let first = points.len() as i32;
        points.extend(ways.iter().map(|(side, angle)| {
            let (sine, cosine) = (angle * (1.0 - gone / way)).sin_cos();
            far * cosine + *side * sine
        }));
        let count = kept.len();
        for (index, (point, middle)) in kept.iter().enumerate() {
            let next = (index + 1) % count;
            faces.add_cell([kept[next].0, *point, first + index as i32, first + next as i32], *middle);
        }
        around = (first..first + count as i32).collect();
    }
    let end = points.len() as i32;
    points.push(far);
    for (index, point) in around.iter().enumerate() {
        faces.add(&[around[(index + 1) % around.len()], *point, end]);
    }
    (points, faces)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    /// Every edge has a face on both sides, in the two directions, but the `open` ones, which have one. Every face looks
    /// away from the centre.
    fn check(points: &[DVec3], faces: &Faces) -> usize {
        let mut sides = HashMap::new();
        for ends in faces.offsets.windows(2) {
            let face = &faces.corners[ends[0] as usize..ends[1] as usize];
            let [a, b, c] = [0, 1, 2].map(|corner| points[face[corner] as usize]);
            assert!((b - a).cross(c - a).dot(a) > 0.0, "{face:?} looks in: {a} {b} {c}");
            for (from, to) in face.iter().zip(face.iter().cycle().skip(1)) {
                assert!(sides.insert((*from, *to), ()).is_none(), "two faces have the edge {from} to {to}");
            }
        }
        sides.keys().filter(|(from, to)| !sides.contains_key(&(*to, *from))).count()
    }

    #[test]
    fn the_ground_has_no_gaps_for_an_even_and_an_odd_number_of_cells() {
        let radius = 295_000.0;
        for (width, step) in [(10_000.0, 100.0), (10_000.0, 143.0), (3_000.0, 3000.0), (radius * PI / 4.0, 1000.0), (50_000.0, 777.0)] {
            let area = Area::around(radius, DVec3::new(0.3, -0.5, 0.4), width, step).unwrap();
            let mesh = AreaMesh::of(&area);
            let points = mesh.collect(|point| point);
            assert_eq!(points.len() as u64, area.points() + ring_points(&area));
            assert_eq!(points[3].up.to_array(), area.direction(3 % area.side(), 3 / area.side()));
            let ups: Vec<DVec3> = points.iter().map(|point| point.up).collect();
            let [open, rest_open] = [check(&ups, &mesh.faces), check(&mesh.rest, &mesh.rest_faces)];
            assert_eq!(open, rest_open, "{width} {step}");

            // The rest starts where the rings end, and there the ground is smooth.
            let last = points.iter().filter(|point| point.relief == 0.0);
            assert_eq!(last.clone().count(), open);
            assert!(last.clone().all(|point| mesh.rest[..open].contains(&point.up)));
            assert!(mesh.rest.iter().all(|up| (up.length() - 1.0).abs() < 1e-12));
            assert!(points.iter().all(|point| (0.0..=1.0).contains(&point.relief)));
        }
    }

    /// The corners of the cube side are the farthest: the whole sphere has the solid angle 4 pi.
    #[test]
    fn the_area_and_the_rest_are_the_whole_sphere() {
        let area = Area::around(1.0e6, DVec3::Z, 40_000.0, 500.0).unwrap();
        let mesh = AreaMesh::of(&area);
        let volume = |points: &[DVec3], faces: &Faces| -> f64 {
            faces.offsets.windows(2).map(|ends| {
                let face: Vec<DVec3> = faces.corners[ends[0] as usize..ends[1] as usize].iter().map(|corner| points[*corner as usize]).collect();
                (1..face.len() - 1).map(|next| face[0].dot(face[next].cross(face[next + 1])) / 6.0).sum::<f64>()
            }).sum()
        };
        let ups = mesh.collect(|point| point.up);
        let whole = volume(&ups, &mesh.faces) + volume(&mesh.rest, &mesh.rest_faces);
        assert!((whole / (4.0 / 3.0 * PI) - 1.0).abs() < 1e-3, "{whole}");
        // The cost stays small beside an area of 16 million points.
        assert!(ups.len() < 3_000_000 && mesh.rest.len() < 60_000, "{} {}", ups.len(), mesh.rest.len());
    }

    #[test]
    fn a_ring_has_cells_twice_as_wide() {
        let area = Area::around(1.0e6, DVec3::X, 10_000.0, 10.0).unwrap();
        let rings = rings(&area);
        let steps: Vec<f64> = rings.iter().map(|ring| (ring.step * 1.0e6).round()).collect();
        assert_eq!(steps[..3], [20.0, 40.0, 80.0]);
        assert_eq!((rings[0].lines.len(), rings[0].inner), (500 + 256 + 1, [128, 628]));
        assert_eq!(*rings.last().unwrap().lines.last().unwrap(), NO_RELIEF);
        assert_eq!([0.0, FULL_RELIEF, NO_RELIEF].map(|angle| relief([0.0, -angle])), [1.0, 1.0, 0.0]);
    }
}
