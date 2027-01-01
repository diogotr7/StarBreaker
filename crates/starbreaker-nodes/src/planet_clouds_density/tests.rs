//! The nodes against a plain copy of the rule in the export contract, for made-up maps and noises.

use starbreaker_blend::node_tree::NodeTree;
use starbreaker_blend::PtrAlloc;

use super::*;
use crate::planet::tests::{Picture, Reader};

/// A noise with the levels 4 and 2, two slices in a row: 3 cells of 6 texels would not fit, so the first level has 2 rows.
const LEVELS: [[usize; 2]; 2] = [[4, 0], [2, 12]];
const SIZE: [usize; 2] = [12, 16];
const NOISE: CloudNoiseImage = CloudNoiseImage { image: "//noise.png", size: SIZE, across: 2, levels: &LEVELS, tiles: 0.03, level_bias: -0.5, range: [0.25, 1.1] };

pub(crate) const CLOUDS: CloudDensity = CloudDensity {
    property_map: "//property.png", still_map: Some("//still.png"), type_map: "//types.png", shape_noise: NOISE,
    erosion_noise: CloudNoiseImage { image: "//erosion.png", tiles: 0.07, range: [0.0, 1.0], ..NOISE }, ground: 6360.0, layer: [6372.0, 6436.0], shift: 0.3, noise_ratio: 0.4,
    improved_shaping: true, shape_control: 1.7, erosion: 0.45, detail: ByShape { scale: 0.8, bias: 0.1 }, lean_turns: -0.002, lean: ByShape { scale: -1.5, bias: 1.1 },
    occlusion_strength: 5.0, occlusion_local: 0.5,
};

pub(crate) fn wave(seed: f64, x: usize, y: usize, z: usize) -> f64 {
    let number = (seed + 12.9 * x as f64 + 78.2 * y as f64 + 37.7 * z as f64).sin() * 43758.5;
    number - number.floor()
}

/// Two channels of a noise at the texel, by its level.
fn noise_texel(seed: f64, level: usize, [x, y, z]: [usize; 3]) -> [f64; 2] {
    [0.0, 5.0].map(|channel| wave(seed + channel + 100.0 * level as f64, x, y, z))
}

/// The image of a noise and its alpha.
pub(crate) fn atlas(seed: f64) -> [Picture; 2] {
    let (mut colors, mut alphas) = (vec![[f64::NAN; 3]; SIZE[0] * SIZE[1]], vec![[f64::NAN; 3]; SIZE[0] * SIZE[1]]);
    for (level, [side, top]) in LEVELS.into_iter().enumerate() {
        let cell = side + 2;
        for (z, row, column) in (0..side).flat_map(|z| (0..cell).flat_map(move |row| (0..cell).map(move |column| (z, row, column)))) {
            let [x, y] = [column, row].map(|at| (at + side - 1) % side);
            let [here, next] = [z, (z + 1) % side].map(|z| noise_texel(seed, level, [x, y, z]));
            let at = (top + z / 2 * cell + row) * SIZE[0] + z % 2 * cell + column;
            (colors[at], alphas[at]) = ([here[0], here[1], next[0]], [next[1]; 3]);
        }
    }
    [colors, alphas].map(|texels| Picture { size: SIZE, texels })
}

pub(crate) fn maps() -> [Picture; 4] {
    let map = |size: [usize; 2], texel: &dyn Fn(usize, usize) -> [f64; 3]| Picture { size, texels: (0..size[0] * size[1]).map(|index| texel(index % size[0], index / size[0])).collect() };
    [
        map([8, 4], &|x, y| [0.2 + 0.5 * wave(1.0, x, y, 0), 0.5, 0.5 + 0.5 * wave(2.0, x, y, 0)]),
        map([8, 4], &|x, y| [0.2 * wave(3.0, x, y, 0), 0.6 + 0.4 * wave(4.0, x, y, 0), 0.0]),
        map([4, 4], &|x, y| [0.6 + 0.4 * wave(5.0, x, y, 0), 0.6 * wave(6.0, x, y, 0), wave(7.0, x, y, 0)]),
        map([4, 4], &|x, y| [0.2 + 0.7 * wave(8.0, x, y, 0); 3]),
    ]
}

/// These images by the labels of their nodes.
pub(crate) fn pictures<'p>(maps: &'p [Picture; 4], shape: &'p [Picture; 2], erosion: &'p [Picture; 2]) -> [(&'static str, &'p Picture); 8] {
    [
        ("Cloud Property", &maps[0]), ("Cloud Still", &maps[1]), ("Cloud Types", &maps[2]), ("Cloud Types Alpha", &maps[3]), ("Cloud Shape Noise", &shape[0]),
        ("Cloud Shape Noise Alpha", &shape[1]), ("Cloud Erosion Noise", &erosion[0]), ("Cloud Erosion Noise Alpha", &erosion[1]),
    ]
}

/// A linear read in a map, `v` from the top.
fn read(map: &Picture, [u, v]: [f64; 2], repeats: bool) -> [f64; 3] {
    let places = [u, v].into_iter().zip(map.size).map(|(at, size)| {
        let at = at * size as f64 - 0.5;
        let texel = |index: f64| if repeats { index.rem_euclid(size as f64) } else { index.clamp(0.0, size as f64 - 1.0) } as usize;
        ([texel(at.floor()), texel(at.floor() + 1.0)], at - at.floor())
    });
    let [(columns, across), (rows, down)]: [_; 2] = places.collect::<Vec<_>>().try_into().unwrap();
    std::array::from_fn(|channel| {
        let row = |row: usize| (0..2).map(|side| map.texels[row * map.size[0] + columns[side]][channel] * [1.0 - across, across][side]).sum::<f64>();
        row(rows[0]) * (1.0 - down) + row(rows[1]) * down
    })
}

fn read_noise(seed: f64, level: usize, at: [f64; 3]) -> [f64; 2] {
    let side = LEVELS[level][0];
    let places = at.map(|at| (at - at.floor()) * side as f64 - 0.5);
    let mut sum = [0.0; 2];
    for corner in 0..8 {
        let bits = [0, 1, 2].map(|axis| corner >> axis & 1);
        let weight: f64 = (0..3).map(|axis| { let part = places[axis] - places[axis].floor(); if bits[axis] == 1 { part } else { 1.0 - part } }).product();
        let texel = std::array::from_fn(|axis| (places[axis].floor() as i64 + bits[axis] as i64).rem_euclid(side as i64) as usize);
        noise_texel(seed, level, texel).into_iter().zip(&mut sum).for_each(|(value, sum)| *sum += value * weight);
    }
    sum
}

fn turned([x, y, z]: [f64; 3], turns: f64) -> [f64; 3] {
    let (sine, cosine) = (TAU * turns).sin_cos();
    [x * cosine - y * sine, x * sine + y * cosine, z]
}

/// The contract, step by step. `turn` is the turn by the wind.
pub(crate) fn rule(clouds: &CloudDensity, maps: &[Picture; 4], p: [f64; 3], pixel: f64, random: f64, turn: f64) -> [f64; 2] {
    let mix = |a: f64, b: f64, part: f64| a + (b - a) * part;
    let radius = p.iter().map(|axis| axis * axis).sum::<f64>().sqrt();
    let [bottom, top] = clouds.layer;
    let depth = (top - radius) / (top - bottom);
    if !(0.0..1.0).contains(&depth) {
        return [0.0, 1.0];
    }
    let [u, v] = [p[1].atan2(p[0]) / TAU, 0.5 - (p[2] / radius).asin() / std::f64::consts::PI];
    let [kind, _, cover] = read(&maps[0], [u + clouds.shift + turn, v], true);
    let [offset, stencil, _] = if clouds.still_map.is_some() { read(&maps[1], [u, v], true) } else { [0.0, 1.0, 0.0] };
    let cover = if clouds.improved_shaping { cover * stencil } else { 1.0 };
    let [density, shape, noise_kind] = read(&maps[2], [kind + offset, depth], false);
    let occlusion = read(&maps[3], [kind + offset, depth], false)[0];
    let g = density * cover;
    let low = 1.0 - (g * clouds.shape_control * (1.0 - shape)).clamp(0.0, 1.0);
    if low >= 1.0 {
        return [0.0, 1.0];
    }
    let part = (clouds.lean.bias + clouds.lean.scale * shape).clamp(0.0, 1.0) * (1.0 - depth);
    let there = turned(p, clouds.lean_turns);
    let e: [f64; 3] = std::array::from_fn(|axis| mix(p[axis], there[axis], part));
    let length = e.iter().map(|axis| axis * axis).sum::<f64>().sqrt();
    let e = e.map(|axis| axis * radius / length);
    let noise = |noise: &CloudNoiseImage, seed: f64, at: [f64; 3]| {
        let level = (pixel * noise.tiles * 4.0).log2() + noise.level_bias;
        read_noise(seed, (level.max(0.0) + random).floor().min(1.0) as usize, at.map(|axis| axis * noise.tiles))
    };
    let [first, second] = noise(&clouds.shape_noise, 20.0, turned(e, clouds.shift + clouds.noise_ratio * turn))
        .map(|value| mix(clouds.shape_noise.range[0], clouds.shape_noise.range[1], value).clamp(0.0, 1.0));
    let n = if clouds.improved_shaping { mix(first, second, noise_kind) } else { first };
    let shaped = ((n - low) / (1.0 - low)).clamp(0.0, 1.0);
    let w = noise(&clouds.erosion_noise, 40.0, e)[0];
    let cut = clouds.erosion * mix(1.0 - w, w, noise_kind);
    let density = ((shaped - cut) / (1.0 - cut)).clamp(0.0, 1.0) * mix(g, 1.0, (clouds.detail.bias + clouds.detail.scale * shape).clamp(0.0, 1.0));
    let taken = (1.0 - occlusion) * clouds.occlusion_strength * mix(1.0, shaped, clouds.occlusion_local) * cover;
    [density, occlusion / (occlusion + taken)]
}

/// A tree with one density node. Its point is the one on the mesh, and its other inputs are values by name.
fn tree(clouds: &CloudDensity) -> (Library, NodeTree, usize) {
    let (mut library, mut ptrs, mut tree) = (Library::default(), PtrAlloc::new(0x1000), NodeTree::default());
    let mut builder = Builder { ptrs: &mut ptrs, tree: &mut tree };
    let position = builder.position_from(0);
    let [level, turn, random] = ["Level", "Turn", "Random"].map(|label| (builder.labelled("ShaderNodeValue", label), 0));
    let view = builder.cloud_view(clouds, Some(turn), random);
    let [density, _] = library.cloud_density(&mut builder, clouds, position, level, view);
    (library, tree, density.0)
}

#[test]
fn the_density_is_that_of_the_contract() {
    let (maps, shape, erosion) = (maps(), atlas(20.0), atlas(40.0));
    let pictures = pictures(&maps, &shape, &erosion);
    let plain = CloudDensity { still_map: None, improved_shaping: false, lean_turns: 0.0, shift: 0.0, ..CLOUDS };
    for clouds in [CLOUDS, plain] {
        let (library, tree, node) = tree(&clouds);
        let (mut cloudy, mut clear) = (0, 0);
        for index in 0..400 {
            let random = |channel: usize| wave(60.0, index, channel, 0);
            // Also a little under and over the layer.
            let radius = 6365.0 + 80.0 * random(0);
            let (longitude, height) = (TAU * random(1), 2.0 * random(2) - 1.0);
            let flat = (1.0 - height * height).sqrt();
            let point = [longitude.cos() * flat, longitude.sin() * flat, height].map(|axis| axis * radius);
            let (pixel, turn) = (0.1 * 200.0_f64.powf(random(3)), random(4) - 0.5);
            let values = [("Level", [pixel.log2(); 3]), ("Turn", [turn; 3]), ("Random", [random(5); 3])];
            let reader = Reader { instance: &values, library: Some(&library), ..Reader::of_body(&tree, point, &pictures) };
            let [density, occlusion] = [0, 1].map(|output| reader.output((node, output))[0]);
            let wanted = rule(&clouds, &maps, point, pixel, random(5), turn);
            // The sockets have 32 bits, and a noise has 450 cells from the centre to here: the largest difference was 3.2e-5.
            assert!((density - wanted[0]).abs() < 1e-4, "{index}: {density}, not {wanted:?}");
            if wanted[0] > 0.0 {
                // No cloud takes no light, so its occlusion does not count.
                assert!((occlusion - wanted[1]).abs() < 1e-4, "{index}: {occlusion}, not {wanted:?}");
                cloudy += 1;
            } else {
                clear += 1;
            }
        }
        assert!(cloudy > 50 && clear > 50, "{cloudy} points in clouds, {clear} outside");
    }
}
