//! The comparison with Blender: makes the geometry and the queries of
//! `tests/data/blender_bvh_fixture.py` again (see there for the format) and compares each result.
//! [`Lcg`] and [`geometry`] must take the same steps as that script.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt::Write;

use super::super::{BlenderBvh, Hit, NEAREST_DISTANCE_MAX, RAY_DISTANCE_MAX};

const FULL: usize = 8;
const BLOCK: usize = 100;
const SIZES: [f64; 5] = [0.01, 0.05, 0.25, 1.0, 5.0];
const OUTLINES: [&[(i32, i32)]; 5] = [
    &[(0, 0), (4, 0), (1, 3)],
    &[(0, 0), (4, 0), (5, 3), (2, 5), (-1, 3)],
    &[(0, 0), (4, 0), (4, 1), (1, 1), (1, 4), (0, 4)],
    &[(0, 0), (2, 1), (4, 0), (3, 2), (4, 4), (2, 3), (0, 4), (1, 2)],
    &[(0, 0), (1, 0)],
];

type Point = [f64; 3];

pub(super) struct Lcg(u32);

impl Lcg {
    pub(super) fn new(seed: u32) -> Self {
        Self(seed)
    }

    fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        self.0 >> 8
    }

    fn below(&mut self, count: usize) -> usize {
        self.next() as usize % count
    }

    fn unit(&mut self) -> f64 {
        f64::from(self.next()) / 16_777_216.0
    }

    fn vector(&mut self, size: f64) -> Point {
        [(); 3].map(|()| (self.unit() * 2.0 - 1.0) * size)
    }
}

fn round(point: Point) -> [f32; 3] {
    point.map(|c| c as f32)
}

fn each(value: impl Fn(usize) -> f64) -> Point {
    std::array::from_fn(value)
}

pub(super) fn geometry(kind: &str, count: usize, rng: &mut Lcg) -> (Vec<[f32; 3]>, Vec<Vec<u32>>) {
    let (mut points, mut faces) = (Vec::new(), Vec::<Vec<u32>>::new());
    match kind {
        "soup" | "dense" => {
            for number in 0..count as u32 {
                let centre = rng.vector(if kind == "soup" { 100.0 } else { 5.0 });
                let size = SIZES[rng.below(5)];
                for _ in 0..3 {
                    let offset = rng.vector(size);
                    points.push(round(each(|i| centre[i] + offset[i])));
                }
                faces.push((3 * number..3 * number + 3).collect());
            }
        }
        "copies" => {
            points.extend((0..count / 4 + 4).map(|_| round(rng.vector(4.0))));
            for _ in 0..count {
                let (first, turn, flip) = (rng.below(count / 4 + 2), rng.below(3), rng.below(2));
                let mut face: Vec<u32> = (0..3).map(|corner| (first + (turn + corner) % 3) as u32).collect();
                if flip == 1 {
                    face.reverse();
                }
                faces.push(face);
            }
        }
        "grid" => {
            let side = count as u32 + 1;
            for axis in 0..3 {
                let base = points.len() as u32;
                for i in 0..side {
                    for j in 0..side {
                        let mut point = [0.0f32; 3];
                        point[axis] = axis as f32;
                        point[(axis + 1) % 3] = i as f32 * 0.5;
                        point[(axis + 2) % 3] = j as f32 * 0.5;
                        points.push(point);
                    }
                }
                for i in 0..side - 1 {
                    for j in 0..side - 1 {
                        let a = base + i * side + j;
                        faces.extend([vec![a, a + side, a + side + 1], vec![a, a + side + 1, a + 1]]);
                    }
                }
            }
        }
        "polygons" => {
            for _ in 0..count {
                let outline = OUTLINES[rng.below(5)];
                let (centre, across, up) = (rng.vector(4.0), rng.vector(1.0), rng.vector(1.0));
                let first = points.len() as u32;
                faces.push((first..first + outline.len() as u32).collect());
                for &(x, y) in outline {
                    let (x, y, bend) = (f64::from(x), f64::from(y), rng.vector(0.02));
                    points.push(round(each(|i| centre[i] + across[i] * x + up[i] * y + bend[i])));
                }
            }
        }
        _ => panic!("unknown kind of geometry: {kind}"),
    }
    (points, faces)
}

/// One case of the fixture while its queries are repeated.
struct Case {
    name: String,
    soup: bool,
    points: Vec<[f32; 3]>,
    faces: Vec<Vec<u32>>,
    bvh: BlenderBvh,
    rng: Lcg,
}

impl Case {
    fn new(name: String, fans: &HashMap<usize, Vec<[u32; 3]>>) -> Self {
        let parts: Vec<&str> = name.split(' ').collect();
        let [kind, count, seed] = parts[..] else { panic!("bad case line: {name}") };
        let mut rng = Lcg::new(seed.parse().expect("seed"));
        let (points, faces) = geometry(kind, count.parse().expect("count"), &mut rng);
        let bvh = if kind == "polygons" {
            let mut large = (0..faces.len()).filter(|&number| faces[number].len() > 3);
            let order = RefCell::new(&mut large);
            BlenderBvh::from_polygons(points.clone(), &faces, |_, _| {
                fans[&order.borrow_mut().next().expect("one more polygon")].clone()
            })
        } else {
            let triangles = faces.iter().map(|face| [face[0], face[1], face[2]]).collect();
            BlenderBvh::from_triangles(points.clone(), triangles)
        };
        let soup = kind == "soup";
        Self { name, soup, points, faces, bvh, rng }
    }

    fn aim(&mut self) -> Point {
        let face = &self.faces[self.rng.below(self.faces.len())];
        let corner = |i: usize| self.points[face[i] as usize].map(f64::from);
        let (a, b) = (corner(0), corner(1));
        let c = if face.len() > 2 { corner(2) } else { b };
        match self.rng.below(4) {
            0 => {
                let (u, v) = (self.rng.unit(), self.rng.unit() * 0.5);
                each(|i| a[i] + (b[i] - a[i]) * u * 0.5 + (c[i] - a[i]) * v)
            }
            1 => b,
            2 => each(|i| (a[i] + c[i]) * 0.5),
            _ => {
                let offset = self.rng.vector(1.0);
                each(|i| a[i] + offset[i])
            }
        }
    }

    fn near(&mut self) -> [f32; 3] {
        let target = self.aim();
        let size = SIZES[self.rng.below(5)];
        let offset = self.rng.vector(size);
        round(each(|i| target[i] + offset[i]))
    }

    fn ray(&mut self) -> Option<Vec<u32>> {
        let target = self.aim();
        let direction = if self.rng.below(2) == 1 {
            let axis = self.rng.below(3);
            let part = if self.rng.below(2) == 1 { 1.0 } else { -1.0 };
            each(|i| if i == axis { part } else { 0.0 })
        } else {
            self.rng.vector(3.0)
        };
        let step = self.rng.below(4) as f64 * 2.5;
        let origin = each(|i| target[i] - direction[i] * step);
        let limited = self.rng.below(3) == 0;
        let distance = if limited { (self.rng.unit() * 12.0) as f32 } else { RAY_DISTANCE_MAX };
        let (from, direction) = (round(origin), round(direction));
        let hit = self.bvh.ray_cast(from, direction, distance);
        self.check_beam(from, direction, distance, hit);
        hit.map(words)
    }

    /// A beam with the ray in it finds the same.
    fn check_beam(&self, origin: [f32; 3], direction: [f32; 3], distance: f32, hit: Option<Hit>) {
        let size = direction.map(f64::from).iter().map(|part| part * part).sum::<f64>().sqrt();
        for distance in [distance.min(100.0), hit.map_or(1.0, |hit| hit.distance.next_up())] {
            let end = round(each(|i| f64::from(origin[i]) + f64::from(direction[i]) / size.max(1e-30) * f64::from(distance)));
            for area in [vec![origin, end], vec![origin, end, self.points[0]]] {
                let beam = self.bvh.beam(direction, &area);
                assert_eq!(self.bvh.ray_cast_in(&beam, origin, direction, distance), self.bvh.ray_cast(origin, direction, distance), "{}", self.name);
            }
        }
    }

    fn nearest(&mut self) -> Option<Vec<u32>> {
        let origin = self.near();
        let limited = self.rng.below(2) == 1;
        let distance = if limited { (self.rng.unit() * 2.0) as f32 } else { NEAREST_DISTANCE_MAX };
        self.bvh.find_nearest(origin, distance).map(words)
    }

    fn range(&mut self) -> Option<Vec<u32>> {
        let origin = self.near();
        let distance = self.rng.unit() * if self.soup { 3.0 } else { 0.5 };
        let hits = self.bvh.find_nearest_range(origin, distance as f32);
        Some(std::iter::once(hits.len() as u32).chain(hits.into_iter().flat_map(words)).collect())
    }
}

fn words(hit: Hit) -> Vec<u32> {
    let floats = hit.location.into_iter().chain(hit.normal).chain([hit.distance]);
    std::iter::once(hit.index).chain(floats.map(f32::to_bits)).collect()
}

fn fnv(words: &[u32]) -> u32 {
    words.iter().fold(0x811C_9DC5, |value, word| (value ^ word).wrapping_mul(0x0100_0193))
}

fn text(words: &[u32]) -> String {
    words.iter().map(|word| format!("{word:08x}")).collect::<Vec<_>>().join(" ")
}

/// The lines of the fixture, one after the other.
struct Lines<'a> {
    lines: std::iter::Peekable<std::iter::Enumerate<std::str::Lines<'a>>>,
}

impl<'a> Lines<'a> {
    /// The rest of the next line, when it starts with `name`.
    fn take(&mut self, name: &str) -> Option<&'a str> {
        let rest = self.lines.peek()?.1.strip_prefix(name)?.strip_prefix(' ')?;
        self.lines.next();
        Some(rest)
    }

    fn expect(&mut self, case: &str, name: &str, ours: &str) {
        let (number, line) = self.lines.next().expect("the fixture ends too early");
        assert_eq!(ours, line, "case '{case}', {name}, line {} of the fixture (ours, Blender's)", number + 1);
    }
}

/// Gives the words of the next hit, or None.
type Query = fn(&mut Case) -> Option<Vec<u32>>;

fn check_queries(lines: &mut Lines, case: &mut Case, name: &str, query: Query, total: usize) {
    let (mut hashes, mut block) = (Vec::new(), Vec::new());
    for number in 0..total {
        let found = query(case);
        if number < FULL {
            let shown = found.as_deref().map_or("-".to_owned(), text);
            lines.expect(&case.name, name, &format!("{name} {number} {shown}"));
        }
        block.extend(found.unwrap_or(vec![u32::MAX]));
        if (number + 1) % BLOCK == 0 {
            hashes.push(fnv(&block));
            block.clear();
        }
    }
    lines.expect(&case.name, name, &format!("{name}s {}", text(&hashes)));
}

fn check_overlap(lines: &mut Lines, case: &Case, last: &Case) {
    let pairs = case.bvh.overlap(&last.bvh);
    let flat: Vec<u32> = pairs.iter().flat_map(|&(a, b)| [a, b]).collect();
    let mut ours = format!("overlap {} {:08x}", pairs.len(), fnv(&flat));
    for (a, b) in pairs.iter().take(10) {
        write!(ours, " {a}:{b}").expect("a string takes all text");
    }
    lines.expect(&case.name, "overlap", &ours);
}

#[test]
fn every_query_gives_the_bits_of_blender() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/blender_bvh.txt");
    let text = std::fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("{path}: {error}; make it with blender_bvh_fixture.py"));
    let mut lines = Lines { lines: text.lines().enumerate().peekable() };
    let mut last: Option<Case> = None;
    let mut cases = 0;
    while let Some(name) = lines.take("case") {
        let mut fans = HashMap::new();
        while let Some(fan) = lines.take("fan") {
            let (polygon, corners) = fan.split_once(' ').expect("a polygon and its corners");
            let digits: Vec<u32> = corners.chars().map(|c| c.to_digit(10).expect("a corner")).collect();
            let parts = digits.as_chunks::<3>().0.to_vec();
            fans.insert(polygon.parse().expect("a polygon"), parts);
        }
        let mut case = Case::new(name.to_owned(), &fans);
        check_queries(&mut lines, &mut case, "ray", Case::ray, 1500);
        check_queries(&mut lines, &mut case, "nearest", Case::nearest, 800);
        check_queries(&mut lines, &mut case, "range", Case::range, 300);
        if lines.lines.peek().is_some_and(|(_, line)| line.starts_with("overlap ")) {
            check_overlap(&mut lines, &case, last.as_ref().expect("a case to overlap with"));
        }
        last = Some(case);
        cases += 1;
    }
    assert_eq!(lines.lines.next(), None, "a line that belongs to no case");
    assert_eq!(cases, 23, "cases in the fixture");
}
