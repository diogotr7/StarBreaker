//! The nodes of the ground textures against the rule of the shader, worked out by hand.

use starbreaker_blend::node_tree::NodeTree;
use starbreaker_blend::PtrAlloc;

use super::*;
use crate::planet::tests::{assert_near, Picture, Reader, AIR};
use crate::{AreaColors, Ground, GroundFades, PlanetSurface};

/// Three textures of 4 x 4 texels with the levels of 4, 2 and 1.
const ATLAS: TextureAtlas = TextureAtlas { size: 4, levels: 3, textures: 3 };
const TEXTURES: GroundTextures = GroundTextures {
    image: "//textures.png", bumps: "//bumps.png", atlas: ATLAS, table: "//types.png", table_size: 2, bedrock: Some(2), origin: [100.0, -200.0, 250.0], repeats: 240_000.0,
};
const FAR: [f64; 3] = [0.1, 0.2, 0.3];
const BARE: [f64; 3] = [0.4, 0.3, 0.05];

fn area(textures: GroundTextures) -> NodeTree {
    let surface = PlanetSurface { ground: Ground::Rock { climate: "//c.exr", colors: ["//m0.exr", "//m1.exr"] }, sea: None, reflectance: [0.03; 3], air: AIR };
    let colors = AreaColors { fades: GroundFades { middle: [0.055, 0.0825], far: [0.05, 0.3] }, textures: Some(textures), cells: None };
    Library::default().area_tree(&mut PtrAlloc::new(0x1000), &surface, &colors, 0xC1)
}

/// What a point of the ground has beside its place.
struct Point {
    climate: [f64; 3],
    random: [f64; 3],
    distance: f64,
}

const POINT: Point = Point { climate: [0.25, 0.25, -0.01], random: [0.5; 3], distance: 0.0 };

/// The value of the node with this label.
fn value(tree: &NodeTree, at: [f64; 3], Point { climate, random, distance }: Point, pictures: &[(&str, &Picture)], label: &str) -> [f64; 3] {
    let instance = [
        (GROUND_CLIMATE, climate), (GROUND_COLOR_BARE, BARE), ("Random For Each Sample", random), ("Pixel Size (persp, X)", [0.001; 3]), ("Pixel Size (ortho, X)", [0.0; 3]),
    ];
    let reader = Reader { near_color: [FAR[0], FAR[1], FAR[2], 1.0], close_colors: [[0.0; 3]; 2], view_distance: distance, instance: &instance, ..Reader::of_body(tree, at, pictures) };
    reader.output((reader.node(label), 0))
}

/// `OverlayBlendApprox` as the shader has it.
fn overlay(over: [f64; 3], base: [f64; 3]) -> [f64; 3] {
    let x = GREY.sqrt();
    let (y, z) = (1.0 / x, 1.0 / (1.0 - x));
    std::array::from_fn(|channel| {
        let (a, b) = (over[channel].sqrt(), base[channel].sqrt());
        let root = if a < x { y * a * b } else { z * a + z * b - z * a * b - (z - 1.0) };
        root * root
    })
}

/// The first textures in the table, and one that is not there: the humidity goes to the right and the temperature down.
fn table() -> Picture {
    Picture { size: [2, 2], texels: [0, 1, NO_TEXTURE, 1].map(|entry| [f64::from(entry) / 255.0; 3]).into() }
}

/// An image whose texels are what `value` says for a texture, a level and a place in it.
fn atlas_picture(value: impl Fn(u32, u32, [u32; 2]) -> [f64; 3]) -> Picture {
    let [width, height] = ATLAS.dimensions();
    let mut texels = vec![[f64::NAN; 3]; (width * height) as usize];
    for texture in 0..ATLAS.textures {
        for level in 0..ATLAS.levels {
            let ([left, top], side) = ATLAS.place(texture, level);
            for (row, column) in (0..side).flat_map(|row| (0..side).map(move |column| (row, column))) {
                let texel = &mut texels[((top + row) * width + left + column) as usize];
                assert!(texel[0].is_nan(), "two texels have the place {column} {row} of {texture} {level}");
                *texel = value(texture, level, [column, row]);
            }
        }
    }
    Picture { size: [width as usize, height as usize], texels }
}

#[test]
fn a_real_atlas_has_a_place_for_each_level() {
    for textures in [1, 5, 32] {
        let atlas = TextureAtlas { size: 1024, levels: 11, textures };
        let [width, height] = atlas.dimensions();
        assert!(width <= 8192 && height <= 8192, "{textures}: {width} x {height} is too large for a graphics card");
        let ([left, top], side) = atlas.place(textures - 1, 10);
        assert!(side == 1 && left < width && top < height);
    }
}

/// `s * floor(R / 32) * 24` of the shader, from the centre of the body, against the nodes that count from the origin of the area.
#[test]
fn a_point_has_its_place_in_the_flat_mapping() {
    let game = |p: [f64; 3]| {
        let [x, y, z] = p;
        let length = (x * x + y * y + z * z).sqrt();
        [x, y].map(|axis| (0.5 + 0.5 * axis / length / (1.0 + (z / length).abs())) * TEXTURES.repeats)
    };
    // The last area lies over the equator, so some points are on its other side.
    for origin in [[100.0, -200.0, 250.0], [-300.0, 40.0, -900.0], [0.0, 0.0, 300.0], [250.0, 160.0, 0.5], [250.0, 160.0, -0.5]] {
        let tree = area(GroundTextures { origin, ..TEXTURES });
        for at in [[0.0; 3], [0.7, -1.9, 1.3], [-2.0, 0.4, -1.8], [0.001, 0.0, 0.0]] {
            let found = value(&tree, at, POINT, &[], "Ground Texture UV");
            let wanted = game(std::array::from_fn(|axis| origin[axis] + at[axis]));
            for axis in 0..2 {
                let apart = (found[axis] - wanted[axis]).rem_euclid(1.0);
                // A tenth of a texel of the game. The constants of the nodes have 32 bits.
                assert!(apart.min(1.0 - apart) < 1e-4, "{origin:?} {at:?}: {found:?} is not {wanted:?}");
            }
        }
    }
}

#[test]
fn a_climate_has_one_type_and_some_pixels_at_the_border_have_the_next() {
    let (tree, table) = (area(TEXTURES), table());
    let kind = |humidity, temperature, bedrock, random| {
        value(&tree, [0.0; 3], Point { climate: [humidity, temperature, bedrock], random: [random; 3], ..POINT }, &[("Type Table", &table)], "Ground Type")[0]
    };
    let missing = f64::from(NO_TEXTURE);
    assert_eq!([kind(0.1, 0.1, -0.01, 0.0), kind(0.9, 0.1, -0.01, 0.0), kind(0.1, 0.9, -0.01, 0.0), kind(1.0, 1.0, -0.01, 0.99)], [0.0, 1.0, missing, 1.0]);
    // An entry is 0.5 wide, so its last tenth starts at 0.45. Half-way through it, half of the pixels have the next one.
    assert_eq!([(0.44, 0.99), (0.475, 0.49), (0.475, 0.51), (0.5, 0.0)].map(|(humidity, random)| kind(humidity, 0.1, -0.01, random)), [0.0, 0.0, 1.0, 1.0]);
    // Never a type between two others.
    assert!((0..100).all(|step| [0.0, 1.0].contains(&kind(0.45 + 0.05 * f64::from(step) / 100.0, 0.1, -0.01, 0.3))));
    assert_eq!([kind(0.1, 0.1, 0.0, 0.5), kind(0.1, 0.9, 0.3, 0.5)], [2.0; 2]);
    let without = area(GroundTextures { bedrock: None, ..TEXTURES });
    let climate = [0.1, 0.1, 0.5];
    assert_eq!(value(&without, [0.0; 3], Point { climate, ..POINT }, &[("Type Table", &table)], "Ground Type")[0], missing);
}

#[test]
fn a_texture_lies_over_the_bare_colour_and_fades_out() {
    let (tree, table) = (area(TEXTURES), table());
    let colors = [[0.5, 0.1, 0.214], [0.02, 0.6, 0.9], [0.05, 0.3, 0.01]];
    let atlas = atlas_picture(|texture, _, _| colors[texture as usize]);
    let pictures = [("Type Table", &table), ("Ground Textures", &atlas)];
    let mix = |a: [f64; 3], b: [f64; 3], part: f64| -> [f64; 3] { std::array::from_fn(|channel| a[channel] * (1.0 - part) + b[channel] * part) };
    let shown = |climate, distance| value(&tree, [0.3, 0.2, 0.1], Point { climate, distance, ..POINT }, &pictures, "Textured Ground");
    for (climate, texture) in [([0.1, 0.1, -0.01], 0), ([0.9, 0.1, -0.01], 1), ([0.9, 0.1, 0.2], 2)] {
        assert_near(shown(climate, 0.01), overlay(colors[texture], BARE));
        // At 175 m half of the texture is gone, and the middle table is there in full.
        assert_near(shown(climate, 0.175), overlay(mix(colors[texture], [GREY; 3], 0.5), FAR));
        assert_near(shown(climate, 0.3), FAR);
    }
    // A type with no texture has the colour of the plain ground, whatever texel it reads: here the close layer is black.
    let black = Picture::one([0.0; 3]);
    let pictures = [("Type Table", &table), ("Ground Textures", &black)];
    let shown = |distance| value(&tree, [0.3, 0.2, 0.1], Point { climate: [0.1, 0.9, -0.01], distance, ..POINT }, &pictures, "Textured Ground");
    assert_near(shown(0.01), [0.0; 3]);
    assert_near(shown(9.0), FAR);
}

/// The mean over all random numbers is the texture with linear filtering in a level and between two of them.
#[test]
fn the_samples_have_the_mean_of_the_filtered_texture() {
    let (tree, table) = (area(TEXTURES), table());
    let texel = |level: u32, [column, row]: [u32; 2]| f64::from((column * 7 + row * 3 + level * 5) % 11) / 11.0;
    let atlas = atlas_picture(|texture, level, place| [texel(level, place), f64::from(texture), f64::from(level)]);
    let pictures = [("Type Table", &table), ("Ground Textures", &atlas)];
    // One repeat of the texture here, in units: a pixel is 0.001 of the distance.
    let [x, y, z] = TEXTURES.origin;
    let repeat = 2.0 * ((x * x + y * y + z * z).sqrt() + z) / TEXTURES.repeats;
    for (at, wanted_level) in [([0.0; 3], 0.0), ([0.0013, 0.0021, 0.0], 0.5), ([-0.0004, 0.0017, 0.001], 1.25), ([0.5, 0.1, 0.0], 9.0)] {
        // 4 texels for a repeat, and 2^level texels for a pixel.
        let distance = repeat / 4.0 * f64::exp2(wanted_level) / 0.001;
        let steps = 24;
        let numbers = |index: usize| (index as f64 + 0.5) / steps as f64;
        let mut sum = [0.0; 3];
        for index in 0..steps * steps * steps {
            let random = [numbers(index % steps), numbers(index / steps % steps), numbers(index / steps / steps)];
            let found = value(&tree, at, Point { climate: [0.1, 0.1, -0.01], random, distance }, &pictures, "Ground Textures");
            assert_eq!(found[1], 0.0, "a texel of another texture");
            sum.iter_mut().zip(found).for_each(|(sum, channel)| *sum += channel / (steps * steps * steps) as f64);
        }
        let [u, v, _] = value(&tree, at, POINT, &[], "Ground Texture UV");
        let filtered = |level: u32| {
            let side = ATLAS.size >> level;
            let [(left, right, across), (top, bottom, down)] = [u, v].map(|axis| {
                let place = axis * f64::from(side) - 0.5;
                let texel = |step: i64| (place.floor() as i64 + step).rem_euclid(side.into()) as u32;
                (texel(0), texel(1), place - place.floor())
            });
            let row = |line| texel(level, [left, line]) * (1.0 - across) + texel(level, [right, line]) * across;
            row(top) * (1.0 - down) + row(bottom) * down
        };
        let level = f64::min(wanted_level, 2.0);
        let (first, part) = (level as u32, level.fract());
        let wanted = filtered(first) * (1.0 - part) + filtered((first + 1).min(2)) * part;
        assert!((sum[0] - wanted).abs() < 0.03 && (sum[2] - level).abs() < 0.03, "{at:?}: {sum:?} is not {wanted} at level {level}");
    }
}
