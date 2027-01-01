//! The images are read here as a material reads them, and must give what the rule reads from the game data.

use super::*;

/// A volume with levels of these sides and a value of 8 bits in each texel, as in the image.
fn volume(sides: &[usize]) -> Volume {
    let value = |seed: usize| ((seed * 2_654_435_761) >> 7 & 0xff) as f32 / 255.0;
    Volume::from_cubes(sides.iter().map(|&side| (side, (0..side.pow(3)).map(|texel| [value(texel + side), value(2 * texel + 7 * side + 1)]).collect())).collect())
}

/// One filtered read of the image: the two slices of the cell, mixed by the depth.
fn read(atlas: &Atlas, image: &Map, [x, y, z]: [f64; 3], level: usize) -> [f64; 2] {
    let [side, top] = atlas.levels[level];
    let [x, y, z] = [x, y, z].map(|place| place.rem_euclid(1.0) * side as f64);
    let depth = z - 0.5;
    let slice = (depth.floor() as i64).rem_euclid(side as i64) as usize;
    let cell = [slice % Atlas::ACROSS * (side + 2), top + slice / Atlas::ACROSS * (side + 2)];
    let at = [0, 1].map(|axis| (cell[axis] as f64 + 1.0 + [x, y][axis]) / atlas.size[axis] as f64);
    let [red, green, blue, alpha] = image.at(at);
    let part = depth - depth.floor();
    [red + (blue - red) * part, green + (alpha - green) * part]
}

fn image(size: [usize; 2], texels: &[u8]) -> Map {
    Map { size, texels: texels.as_chunks::<4>().0.iter().map(|texel| texel.map(|value| f32::from(value) / 255.0)).collect(), repeats: false }
}

#[test]
fn a_read_from_the_image_of_a_noise_is_that_of_the_volume() {
    // The first level has more than one row of slices.
    let volume = volume(&[20, 10, 5, 2, 1]);
    let atlas = Atlas::of(&volume).unwrap();
    assert_eq!((atlas.size, atlas.levels.as_slice()), ([352, 44 + 12 + 7 + 4 + 3], [[20, 0], [10, 44], [5, 56], [2, 63], [1, 67]].as_slice()));
    let image = image(atlas.size, &atlas.texels);
    for level in 0..atlas.levels.len() {
        // Places in all cells, on their edges and outside of the first repeat.
        for step in 0..4000 {
            let place = [0.137, 0.291, 0.0173].map(|part| part * f64::from(step) - 3.0);
            let (got, wanted) = (read(&atlas, &image, place, level), volume.at(place, level as f64));
            assert!((0..2).all(|channel| (got[channel] - wanted[channel]).abs() < 1e-5), "{got:?}, not {wanted:?} at {place:?}, level {level}");
        }
        for corner in [[0.0; 3], [1.0; 3], [0.0, 0.5, 1.0]] {
            let (got, wanted) = (read(&atlas, &image, corner, level), volume.at(corner, level as f64));
            assert!((0..2).all(|channel| (got[channel] - wanted[channel]).abs() < 1e-5), "{got:?}, not {wanted:?} at {corner:?}, level {level}");
        }
    }
}

#[test]
fn the_png_has_the_texels_and_says_that_they_are_linear() {
    let texels: Vec<u8> = (0..24).map(|value| value * 10).collect();
    let file = png([3, 2], texels.clone()).unwrap();
    assert!(crate::pipeline::has_png_color_encoding(&file) && !crate::pipeline::is_srgb_png(&file));
    // Also where the alpha is 0 or small: it is a number, not an opacity.
    assert_eq!(image::load_from_memory(&file).unwrap().into_rgba8().into_raw(), texels);
}
