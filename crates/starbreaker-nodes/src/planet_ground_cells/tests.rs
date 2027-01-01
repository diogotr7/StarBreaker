//! The nodes of the small cells against the rule of the shader. The random numbers and the colours come from the scripts of WOR-4949 (`frame.py`, `v5.py`), which
//! are checked against GPU frames of the game. The rest is worked out here from the centre of the body, in 64 bits.

use starbreaker_blend::node_tree::NodeTree;
use starbreaker_blend::PtrAlloc;

use super::*;
use crate::planet::tests::{Picture, Reader, AIR};
use crate::{AreaColors, Ground, GroundFades, PlanetSurface, GROUND_COLOR_BARE};

/// Four images of one texel: sand, loose rock, rock that shows, and snow.
const ATLAS: TextureAtlas = TextureAtlas { size: 1, levels: 1, textures: 4 };
const SAND: u8 = 0;
const LOOSE: u8 = 1;
const ROCK: u8 = 2;
const SNOW: u8 = 3;
const RADIUS: f64 = 330.0;
const REPEATS: f64 = 240_000.0;
/// 0.3 on a metre.
const SIDE_REPEATS: f64 = 300.0;
const CELLS_PER_RADIUS: f64 = 524_288.0;
const PLAIN: [f64; 3] = [0.1, 0.2, 0.3];
const BARE: [f64; 3] = [0.4, 0.3, 0.05];
const STONE: [f64; 3] = [0.12, 0.1, 0.09];
const ROCK_COLOR: [f64; 3] = [0.3, 0.32, 0.36];

fn area(origin: [f64; 3], size: [u32; 2], faces: &[CubeFace]) -> NodeTree {
    let surface = PlanetSurface { ground: Ground::Rock { climate: "//c.exr", colors: ["//m0.exr", "//m1.exr"] }, sea: None, reflectance: [0.03; 3], air: AIR };
    let cells = GroundCells {
        image: "//images.png", bumps: "//bumps.png", atlas: ATLAS, cells: "//cells.png", size, faces, cells_per_radius: CELLS_PER_RADIUS,
        turned: LOOSE.into(), rock: ROCK.into(), snow: SNOW.into(), origin, radius: RADIUS, repeats: REPEATS, side_repeats: SIDE_REPEATS, hue: 0.05, saturation: 0.3, snow_color: 0.84,
    };
    let colors = AreaColors { fades: GroundFades { middle: [0.055, 0.0825], far: [0.05, 0.3] }, textures: None, cells: Some(cells) };
    Library::default().area_tree(&mut PtrAlloc::new(0x1000), &surface, &colors, 0xC1)
}

/// What a render sample has beside its place.
#[derive(Clone, Copy)]
struct Sample {
    cell: [f64; 2],
    distance: f64,
    rock_shows: f64,
}

/// Not at the camera: the logarithm of 0 is 0 in Blender, and that is the pixel of one texel.
const SAMPLE: Sample = Sample { cell: [0.5; 2], distance: 1e-6, rock_shows: 0.0 };

fn read<T>(tree: &NodeTree, at: [f64; 3], sample: Sample, pictures: &[(&str, &Picture)], take: impl FnOnce(&Reader) -> T) -> T {
    let instance = [
        (GROUND_COLOR_BARE, BARE), (GROUND_COLOR_STONE, STONE), (GROUND_COLOR_ROCK, ROCK_COLOR), ("Ground Colour Rock Alpha", [sample.rock_shows; 3]),
        ("Random For Each Sample", [0.5; 3]), ("Random Cell For Each Sample", [sample.cell[0], sample.cell[1], 0.5]),
        ("Pixel Size (persp, X)", [0.001; 3]), ("Pixel Size (ortho, X)", [0.0; 3]),
    ];
    let near_color = [PLAIN[0], PLAIN[1], PLAIN[2], 1.0];
    take(&Reader { near_color, close_colors: [PLAIN; 2], view_distance: sample.distance, instance: &instance, in_32_bits: true, ..Reader::of_body(tree, at, pictures) })
}

fn value(tree: &NodeTree, at: [f64; 3], sample: Sample, pictures: &[(&str, &Picture)], label: &str) -> [f64; 3] {
    read(tree, at, sample, pictures, |reader| reader.output((reader.node(label), 0)))
}

fn assert_close<const N: usize>(found: [f64; N], wanted: [f64; N], most: f64, what: &str) {
    assert!(found.iter().zip(wanted).all(|(found, wanted)| (found - wanted).abs() < most), "{what}: {found:?} is not {wanted:?}");
}

/// `GetPageUVFromZoneSpace` in cells, with the numbers as the game counts them: `sides` are +x, -x, +y, -y, +z, -z.
fn place(p: [f64; 3], side: usize) -> [f64; 2] {
    let (axis, mirrored) = (side / 2, [1, 2, 5].contains(&side));
    let [first, second] = [[1, 2], [0, 2], [0, 1]][axis].map(|other: usize| p[other] / p[axis].abs() * CELLS_PER_RADIUS);
    [if mirrored { -first } else { first }, second]
}

/// The 16 x 16 cells around `origin` on a side of the cube.
fn face(origin: [f64; 3], side: usize, row: u32) -> CubeFace {
    CubeFace { axis: side / 2, negative: side % 2 == 1, mirrored: [1, 2, 5].contains(&side), first: place(origin, side).map(|place| place.floor() as i64 - 8), size: [16; 2], row }
}

fn cell_picture(image: u8, view: u8, under_rock: u8) -> Picture {
    Picture::one([image, view, under_rock].map(|value| f64::from(value) / 255.0))
}

/// The cells of a tree that needs only one, with this number.
fn one_cell(number: [i64; 2]) -> [CubeFace; 1] {
    [CubeFace { axis: 2, negative: false, mirrored: false, first: number, size: [1; 2], row: 0 }]
}

const NORTH: [f64; 3] = [1.0, -2.0, 330.0];

#[test]
fn a_sample_takes_one_of_the_four_cells_around_it_on_each_side_of_the_cube() {
    for side in 0..6 {
        let mut origin = [70.0, 70.0, 70.0];
        origin[side / 2] = if side % 2 == 0 { 300.0 } else { -300.0 };
        origin[(side / 2 + 1) % 3] = -41.0;
        let faces = [face(origin, side, 0)];
        let tree = area(origin, [16; 2], &faces);
        // A cell is about 0.0006 wide.
        for at in [[0.0; 3], [0.0013, -0.0021, 0.0008], [-0.0017, 0.0009, -0.0022]] {
            let place = place(std::array::from_fn(|axis| origin[axis] + at[axis]), side);
            for cell in [[0.05, 0.9], [0.5, 0.5], [0.97, 0.3]] {
                let found = value(&tree, at, Sample { cell, ..SAMPLE }, &[], "Cell Number");
                for axis in 0..2 {
                    let wanted = place[axis] - 0.5 + cell[axis];
                    // Not where the rounding of 32 bits can give the next cell.
                    if (wanted - wanted.round()).abs() > 0.01 {
                        assert_eq!(found[axis].rem_euclid(CELL_NUMBERS), wanted.floor().rem_euclid(CELL_NUMBERS), "side {side}, {at:?}, axis {axis}");
                    }
                }
            }
        }
    }
}

#[test]
fn a_point_near_the_edge_of_the_cube_has_the_cells_of_its_own_side() {
    let origin = [300.0, 300.0, 20.0];
    let faces = [face(origin, 0, 0), face(origin, 2, 16)];
    let tree = area(origin, [16, 32], &faces);
    // The first side has the images of sand in the package, and the second those of snow.
    let cells = Picture { size: [16, 32], texels: (0..512).map(|index| [f64::from(if index < 256 { SAND } else { SNOW }) / 255.0, 0.0, 1.0]).collect() };
    for (at, side, image) in [([0.001, -0.001, 0.0], 0, SAND), ([-0.001, 0.001, 0.0], 2, SNOW)] {
        let place = place(std::array::from_fn(|axis| origin[axis] + at[axis]), side);
        let found = read(&tree, at, SAMPLE, &[("Ground Cells", &cells)], |reader| {
            let number = reader.output((reader.node("Cell Number"), 0));
            ([number[0], number[1]].map(|number| number.rem_euclid(CELL_NUMBERS)), reader.output((reader.node("Ground Image"), 0))[0].round())
        });
        assert_eq!(found, (place.map(|place| place.floor().rem_euclid(CELL_NUMBERS)), f64::from(image)), "{at:?}");
    }
}

#[test]
fn the_samples_have_the_parts_of_the_four_cells() {
    let faces = [face(NORTH, 4, 0)];
    let tree = area(NORTH, [16; 2], &faces);
    // A chessboard of images, so the mean is the part of two cells on a diagonal.
    let cells = Picture { size: [16; 2], texels: (0..256).map(|index| [f64::from((index / 16 + index) % 2) / 255.0, 0.0, 1.0]).collect() };
    for at in [[0.0; 3], [0.00041, 0.00017, 0.0], [-0.0011, 0.0009, 0.0]] {
        let point = place(std::array::from_fn(|axis| NORTH[axis] + at[axis]), 4);
        let corner = point.map(|place| (place - 0.5).floor());
        let [across, down] = [0, 1].map(|axis| point[axis] - 0.5 - corner[axis]);
        let is_odd = |right: i64, below: i64| f64::from((corner[0] as i64 - faces[0].first[0] + right + corner[1] as i64 - faces[0].first[1] + below) % 2 == 1);
        let wanted = is_odd(0, 0) * (1.0 - across) * (1.0 - down) + is_odd(1, 0) * across * (1.0 - down) + is_odd(0, 1) * (1.0 - across) * down + is_odd(1, 1) * across * down;
        let steps = 40;
        let mean = (0..steps * steps)
            .map(|index| {
                let cell = [index % steps, index / steps].map(|step| (f64::from(step) + 0.5) / f64::from(steps));
                value(&tree, at, Sample { cell, ..SAMPLE }, &[("Ground Cells", &cells)], "Ground Image")[0]
            })
            .sum::<f64>() / f64::from(steps * steps);
        assert!((mean - wanted).abs() < 0.03, "{at:?}: {mean} is not {wanted}");
    }
}

/// `hash2` of `frame.py`, and the turn of `v5.py`.
#[test]
fn a_cell_has_the_shift_and_the_turn_of_the_game() {
    for (number, shift, turns) in [
        ([2912, 16019], [0.504_272_460_9, 0.116_943_359_4], 2),
        ([62623, 16019], [0.790_771_484_4, 0.428_466_796_9], 0),
        ([45875, 6553], [0.898_437_5, 0.925_781_25], 3),
        ([65535, 65535], [0.293_457_031_3, 0.363_769_531_3], 2),
        ([8738, 18932], [0.278_808_593_8, 0.629_638_671_9], 3),
    ] {
        let faces = one_cell(number);
        let tree = area(NORTH, [1; 2], &faces);
        for (image, turns) in [(LOOSE, turns), (ROCK, turns), (SAND, 0)] {
            let cells = cell_picture(image, 0, 255);
            read(&tree, [0.0013, -0.0021, 0.0], Sample { cell: [0.0; 2], ..SAMPLE }, &[("Ground Cells", &cells)], |reader| {
                let value = |label| reader.output((reader.node(label), 0));
                let found = value("Random Place Of The Cell");
                assert_close([found[0], found[1]], shift, 1e-3, &format!("{number:?}"));
                assert_eq!(value("Quarter Turns")[0], f64::from(turns), "{number:?}, image {image}");
                let [u, v, _] = value("Ground Image UV");
                let turned = [[u, v], [-v, u], [-u, -v], [v, -u]][turns as usize];
                let found = value("Turned Ground Image UV");
                assert_close([found[0], found[1]], [turned[0] + shift[0], turned[1] + shift[1]], 1e-3, "the place on the image");
            });
        }
    }
}

/// `s = n.xy / (1 + |n.z|)` in repeats, and `-0.3` times the height in metres.
#[test]
fn an_image_lies_on_the_side_of_steep_ground() {
    // The normal of the mesh is along z. So the ground looks up at the pole, and along an axis of the mapping at the equator.
    for (origin, cell_view, [across, down]) in [
        (NORTH, 0, [0, 1]), ([10.0, 330.0, 20.0], 1, [0, 2]), ([330.0, 10.0, 20.0], 2, [1, 2]),
        // The pixel looks another way than its cell.
        ([10.0, 330.0, 20.0], 0, [0, 2]), ([330.0, 10.0, 20.0], 0, [1, 2]), (NORTH, 1, [0, 1]),
    ] {
        let faces = one_cell([0; 2]);
        let tree = area(origin, [1; 2], &faces);
        let cells = cell_picture(SAND, cell_view, 255);
        for at in [[0.0; 3], [0.0013, -0.0021, 0.0011]] {
            let [x, y, z] = std::array::from_fn(|axis| origin[axis] + at[axis]);
            let length = (x * x + y * y + z * z).sqrt();
            let flat = [x, y].map(|axis| (0.5 + 0.5 * axis / (length + z.abs())) * REPEATS);
            let places = [flat[0], flat[1], -SIDE_REPEATS * (length - RADIUS)];
            let found = value(&tree, at, SAMPLE, &[("Ground Cells", &cells)], "Ground Image UV");
            for (found, wanted) in [(found[0], places[across]), (found[1], places[down])] {
                let apart = (found - wanted).rem_euclid(1.0);
                assert!(apart.min(1.0 - apart) < 1e-3, "{origin:?} {at:?}, view {cell_view}: {found} is not {wanted}");
            }
        }
    }
}

/// The numbers of `overlay`, `hsl` and `rgb` of `v5.py`, with the strengths 0.05 and 0.3.
#[test]
fn an_image_changes_the_colour_of_the_ground_as_in_the_game() {
    let faces = one_cell([0; 2]);
    let tree = area(NORTH, [1; 2], &faces);
    let shown = |[image, under_rock]: [u8; 2], texel, sample| {
        let (cells, image) = (cell_picture(image, 0, under_rock), Picture::one(texel));
        value(&tree, [0.0; 3], sample, &[("Ground Cells", &cells), ("Ground Images", &image)], "Ground With Images")
    };
    let none = NO_TEXTURE;
    for ([image, under_rock], texel, rock_shows, wanted) in [
        ([SAND, none], [0.7, 0.1, 0.0], 0.0, [0.193_187, 0.153_431, 0.017_053]),
        ([LOOSE, none], [0.2, 0.4, 0.6], 0.0, [0.504_109, 0.384_663, 0.176_963]),
        ([SAND, none], [0.0, 0.214, 0.25], 0.0, [0.308_003, 0.215_582, 0.081_922]),
        ([ROCK, none], [0.9, 0.6, 1.0], 1.0, [0.6453, 0.665_006, 0.704_417]),
        // The layer of bare rock shows and no cell around has rock. Where one has, the image stays.
        ([SAND, ROCK], [0.9, 0.6, 1.0], 1.0, [0.6453, 0.665_006, 0.704_417]),
        ([LOOSE, none], [0.2, 0.4, 0.6], 1.0, [0.504_109, 0.384_663, 0.176_963]),
        ([LOOSE, ROCK], [0.2, 0.4, 0.6], 0.0, [0.504_109, 0.384_663, 0.176_963]),
        ([SNOW, none], [0.0; 3], 0.0, [0.84; 3]),
        ([none, none], [0.7, 0.1, 0.0], 0.0, PLAIN),
    ] {
        assert_close(shown([image, under_rock], texel, Sample { rock_shows, ..SAMPLE }), wanted, 1e-5, &format!("image {image}, under rock {under_rock}"));
    }
    // It is gone where a pixel is half of a repeat, and half of it where a pixel is `2^-1.5` of one.
    let repeat = 2.0 * (NORTH.iter().map(|axis| axis * axis).sum::<f64>().sqrt() + NORTH[2]) / REPEATS;
    for (pixel, part) in [(0.25, 1.0), (f64::exp2(-1.5), 0.5), (0.5, 0.0), (40.0, 0.0)] {
        let wanted = std::array::from_fn(|channel| PLAIN[channel] + ([0.193_187, 0.153_431, 0.017_053][channel] - PLAIN[channel]) * part);
        assert_close(shown([SAND, none], [0.7, 0.1, 0.0], Sample { distance: pixel * repeat / 0.001, ..SAMPLE }), wanted, 1e-4, &format!("a pixel of {pixel} repeats"));
    }
}

/// The plants and the rocks of the far colour cover a part of the ground, also where its image still shows.
#[test]
fn the_plants_far_away_lie_over_the_images() {
    let faces = one_cell([0; 2]);
    let tree = area(NORTH, [1; 2], &faces);
    let (cells, image) = (cell_picture(SAND, 0, NO_TEXTURE), Picture::one([0.7, 0.1, 0.0]));
    let pictures = [("Ground Cells", &cells), ("Ground Images", &image)];
    let (plants, uncovered) = ([0.05, 0.3, 0.02], 0.25);
    let far: [f64; 3] = std::array::from_fn(|channel| plants[channel] * (1.0 - uncovered) + PLAIN[channel] * uncovered);
    for (distance, part) in [(1e-6, 0.0), (0.05, 0.0), (0.175, 0.5), (0.3, 1.0), (40.0, 1.0)] {
        let instance = [
            (GROUND_COLOR_BARE, BARE), (GROUND_COLOR_STONE, STONE), (GROUND_COLOR_ROCK, ROCK_COLOR), ("Ground Colour Close Alpha", [uncovered; 3]),
            ("Ground Colour Rock Alpha", [0.0; 3]), ("Random For Each Sample", [0.5; 3]), ("Random Cell For Each Sample", [0.5; 3]), ("Pixel Size (persp, X)", [0.001; 3]), ("Pixel Size (ortho, X)", [0.0; 3]),
        ];
        let near_color = [far[0], far[1], far[2], 1.0];
        let reader = Reader { near_color, close_colors: [PLAIN; 2], view_distance: distance, instance: &instance, in_32_bits: true, ..Reader::of_body(&tree, [0.0; 3], &pictures) };
        let [ground, found] = ["Ground With Images", "Ground With Plants And Rocks"].map(|label| reader.output((reader.node(label), 0)));
        let wanted = std::array::from_fn(|channel| ground[channel] + (plants[channel] - ground[channel]) * (1.0 - uncovered) * part);
        assert_close(found, wanted, 1e-5, &format!("at {distance}"));
    }
}

/// `NN` of `v5.py` turns the bump back with the cell. It lies on the axes along which the image does.
#[test]
fn a_bump_lies_as_its_image() {
    let dot = |a: [f64; 3], b: [f64; 3]| (0..3).map(|axis| a[axis] * b[axis]).sum::<f64>();
    let unit = |a: [f64; 3]| a.map(|value| value / dot(a, a).sqrt());
    let mesh = [0.0, 0.0, 1.0];
    let [lean_u, lean_v, gloss] = [0.3, -0.2, 0.7];
    let bump = Picture::one([(127.0 * lean_u + 128.0) / 255.0, (127.0 * lean_v + 128.0) / 255.0, gloss]);
    // Two turns, three, and none.
    for (number, [first, second]) in [([2912, 16019], [-lean_u, -lean_v]), ([45875, 6553], [-lean_v, lean_u]), ([62623, 16019], [lean_u, lean_v])] {
        for (origin, view) in [(NORTH, 0), ([10.0, 330.0, 20.0], 1), ([330.0, 10.0, 20.0], 2)] {
            let faces = one_cell(number);
            let tree = area(origin, [1; 2], &faces);
            let cells = cell_picture(LOOSE, view, 255);
            let (normal, smoothness) = read(&tree, [0.0; 3], Sample { cell: [0.0; 2], ..SAMPLE }, &[("Ground Cells", &cells), ("Ground Image Bumps", &bump), ("Ground Images", &bump)], |reader| {
                let lighting = tree.nodes().iter().position(|node| node.idname() == "ShaderNodeGroup").unwrap();
                let input = |name: &str| reader.input(lighting, tree.node_ref(lighting).inputs().position(|socket| socket.name == name).unwrap());
                (input("Normal"), input("Smoothness")[0])
            });
            let [u, v, up] = flat_axes(origin);
            let down = up.map(|axis| -axis);
            let outwards = |axis: [f64; 3]| axis.map(|value| value * dot(axis, mesh).signum());
            let axes = [[u, v, up], [u, down, outwards(v)], [v, down, outwards(u)]][usize::from(view)];
            // The two normals as one (`RNM`).
            let mut base = axes.map(|axis| dot(axis, mesh));
            base[2] += 1.0;
            let detail = [-first, -second, (1.0 - first * first - second * second).sqrt()];
            let along = dot(base, detail);
            let sum = unit(std::array::from_fn(|axis| base[axis] * along - detail[axis] * base[2]));
            let wanted = std::array::from_fn(|axis| axes[0][axis] * sum[0] + axes[1][axis] * sum[1] + axes[2][axis] * sum[2]);
            assert_close(normal, wanted, 1e-4, &format!("{number:?}, view {view}"));
            assert_close([smoothness], [gloss], 1e-5, "smoothness");
        }
    }
}
