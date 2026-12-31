//! The images of the ground textures of an area, for its package: [`AreaTextures::of`].
//!
//! The package has the colour textures that the points of the area have, and no others, in one image with their smaller levels as the game has them
//! ([`TextureAtlas`] says where). A second image is the table of the game that gives each climate its texture, with the numbers of that image.
//! A ring around the area can have a type that the area has not. It then keeps its mean colour.

use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder};
use rayon::prelude::*;
use serde_json::{Value as Json, json};
use starbreaker_nodes::{self as nodes, GROUND_CLIMATE, GROUND_COLOR_BARE, NO_TEXTURE, TextureAtlas};
use starbreaker_p4k::MappedP4k;

use super::textures::{TEXTURE_FADE, TextureTypes, texture_repeats};
use crate::Error;
use crate::decomposed::normalize_source_path;
use crate::planet::images::read_dds;
use crate::planet::{Planet, planet_error};

/// The texels across of the level that the game has in memory in a frame at high settings: byte for byte that of the files, which also have 2048 (WOR-4945).
const TEXTURE_SIZE: u32 = 1024;

/// The textures of an area as files.
pub(in crate::planet) struct AreaTextures {
    pub atlas: TextureAtlas,
    /// The PNG files of the textures and of the table.
    pub image: Vec<u8>,
    pub table: Vec<u8>,
    table_size: u32,
    bedrock: Option<u32>,
    /// The files of the game, in the order of the image.
    sources: Vec<String>,
    repeats: f64,
}

impl AreaTextures {
    /// The textures of the points with these [`GroundColors::soil`](super::GroundColors::soil), for a tech v4 body. `None` when there is no point.
    pub(in crate::planet) fn of(p4k: &MappedP4k, planet: &Planet, soils: &[[f32; 3]]) -> Result<Option<Self>, Error> {
        let types = TextureTypes::load(p4k, planet)?;
        let used = used_types(&types, soils);
        let sources: Vec<&String> = types.files.iter().zip(&used).filter(|(_, used)| **used).map(|(file, _)| file).collect();
        if sources.is_empty() {
            return Ok(None);
        }
        let textures = sources.par_iter().map(|file| read_levels(p4k, file)).collect::<Result<Vec<_>, Error>>()?;
        let numbers = numbers(&used);
        let table: Vec<u8> = types.table.iter().map(|place| numbers[usize::from(*place)]).collect();
        let (atlas, texels) = draw(&textures);
        let bad = |what| planet_error(&planet.container, format!("the {what} of the ground textures could not be written as PNG"));
        let [width, height] = atlas.dimensions();
        let table_size = types.size() as u32;
        let bedrock = numbers[usize::from(types.bedrock)];
        Ok(Some(Self {
            atlas,
            image: png(&texels, [width, height], ExtendedColorType::Rgb8).ok_or_else(|| bad("image"))?,
            table: png(&table, [table_size; 2], ExtendedColorType::L8).ok_or_else(|| bad("table"))?,
            table_size,
            bedrock: (bedrock != NO_TEXTURE).then_some(bedrock.into()),
            sources: sources.into_iter().map(|file| normalize_source_path(p4k, file)).collect(),
            repeats: texture_repeats(planet.radius.into()),
        }))
    }

    /// For the material. `origin` is that of the scene from the centre of the body, in its axes and in units of the scene.
    pub(in crate::planet) fn nodes<'a>(&self, image: &'a str, table: &'a str, origin: [f64; 3]) -> nodes::GroundTextures<'a> {
        nodes::GroundTextures { image, atlas: self.atlas, table, table_size: self.table_size, bedrock: self.bedrock, origin, repeats: self.repeats }
    }

    /// The record `area.textures`.
    pub(in crate::planet) fn record(&self, image: &str, table: &str) -> Json {
        let TextureAtlas { size, levels, textures } = self.atlas;
        let types: Vec<Json> = self.sources.iter().zip(0..textures)
            .map(|(source, texture)| json!({ "source": source, "places": (0..levels).map(|level| self.atlas.place(texture, level).0).collect::<Vec<_>>() }))
            .collect();
        json!({
            "image": image,
            "size": size,
            "levels": levels,
            "types": types,
            "table": { "image": table, "size": self.table_size, "none": NO_TEXTURE },
            "bedrock": self.bedrock,
            "repeats": self.repeats,
            "fade": TEXTURE_FADE,
            "layers": { "under": GROUND_COLOR_BARE, "climate": GROUND_CLIMATE },
        })
    }
}

/// Which of the types some of the points have.
fn used_types(types: &TextureTypes, soils: &[[f32; 3]]) -> Vec<bool> {
    let nothing = || vec![false; types.files.len()];
    let either = |a: Vec<bool>, b: Vec<bool>| a.into_iter().zip(b).map(|(a, b)| a || b).collect();
    soils.par_iter()
        .fold(nothing, |mut used, soil| {
            used[usize::from(types.of_point(*soil))] = true;
            used
        })
        .reduce(nothing, either)
}

/// The number of each type in the image, or [`NO_TEXTURE`].
fn numbers(used: &[bool]) -> Vec<u8> {
    let mut next = 0;
    used.iter().map(|used| if *used { next += 1; next - 1 } else { NO_TEXTURE }).collect()
}

/// The levels of a texture from [`TEXTURE_SIZE`] on, as sRGB texels.
fn read_levels(p4k: &MappedP4k, path: &str) -> Result<Vec<Vec<u8>>, Error> {
    let image = read_dds(p4k, path)?;
    let first = (0..image.mip_count()).find(|level| image.dimensions(*level) == (TEXTURE_SIZE, TEXTURE_SIZE))
        .ok_or_else(|| planet_error(path, format!("the ground texture has no level of {TEXTURE_SIZE} x {TEXTURE_SIZE}")))?;
    (first..image.mip_count())
        .map(|level| {
            let rgba = image.decode_rgba(level).map_err(|error| planet_error(path, error))?;
            Ok(rgba.as_chunks::<4>().0.iter().flat_map(|[red, green, blue, _]| [*red, *green, *blue]).collect())
        })
        .collect()
}

/// One image with the levels that all textures have. The rest of it is black, and the material reads none of it.
fn draw(textures: &[Vec<Vec<u8>>]) -> (TextureAtlas, Vec<u8>) {
    let levels = textures.iter().map(Vec::len).min().unwrap_or(0) as u32;
    let size = textures.first().and_then(|levels| levels.first()).map_or(0, |level| (level.len() / 3).isqrt() as u32);
    let atlas = TextureAtlas { size, levels, textures: textures.len() as u32 };
    let [width, height] = atlas.dimensions();
    let mut texels = vec![0; 3 * width as usize * height as usize];
    for (texture, images) in textures.iter().enumerate() {
        for (level, image) in images.iter().enumerate().take(levels as usize) {
            let ([left, top], side) = atlas.place(texture as u32, level as u32);
            for (row, line) in image.chunks_exact(3 * side as usize).enumerate() {
                let start = 3 * ((top as usize + row) * width as usize + left as usize);
                texels[start..start + line.len()].copy_from_slice(line);
            }
        }
    }
    (atlas, texels)
}

fn png(texels: &[u8], [width, height]: [u32; 2], color: ExtendedColorType) -> Option<Vec<u8>> {
    let mut file = Vec::new();
    PngEncoder::new(&mut file).write_image(texels, width, height, color).ok()?;
    Some(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::planet::ground::textures::{GroundTextures, Overlay};
    use crate::planet::ground::{TABLE_LEVEL, color_map};
    use crate::planet::images::colors;

    /// The textured ground has the mean colour of `Ground Colour Close`, which a type without a texture still shows. For each type of the body, with the
    /// colour under it at the climates that have it. An overlay is not linear, so the levels have other means: this takes the mean of those that a camera
    /// sees to 50 m, where the texture starts to fade.
    #[test]
    fn a_texture_has_the_mean_colour_of_the_ground_without_it() {
        let Some(path) = std::env::var_os("STARBREAKER_TEST_P4K").map(std::path::PathBuf::from).or_else(|| starbreaker_common::discover::find_p4k().ok().map(|p| p.path)) else {
            eprintln!("Data.p4k not found, skipping");
            return;
        };
        let p4k = MappedP4k::open(path).unwrap();
        let planet = crate::planet::find_planet(&p4k, "stanton4").unwrap();
        let (near, textures) = (color_map(&planet.near_colors), GroundTextures::load(&p4k, &planet).unwrap());
        let types = TextureTypes::load(&p4k, &planet).unwrap();
        let size = types.size();
        let srgb = |color: [f64; 3]| color.map(|channel| 255.0 * f64::from(starbreaker_gfx::uimesh_look::linear_to_srgb(channel as f32)));
        let mut worst: f64 = 0.0;
        for (place, file) in types.files.iter().enumerate() {
            let climates = types.table.iter().enumerate().filter(|(_, kind)| usize::from(**kind) == place)
                .map(|(entry, _)| [entry % size, entry / size].map(|at| (at as f64 + 0.5) / size as f64));
            let (mut sum, mut count) = ([0.0; 3], 0.0);
            for climate in climates {
                let [red, green, blue, _] = near.read(climate, TABLE_LEVEL);
                sum.iter_mut().zip([red, green, blue]).for_each(|(sum, channel)| *sum += channel);
                count += 1.0;
            }
            if count == 0.0 {
                continue; // only on bedrock
            }
            let under = sum.map(|sum| sum / count);
            let climate = types.table.iter().position(|kind| usize::from(*kind) == place).unwrap();
            let before = srgb(textures.soil([climate % size, climate / size].map(|at| (at as f64 + 0.5) / size as f64)).over(under));
            let levels = read_levels(&p4k, file).unwrap();
            // A pixel of the scene camera is as large as a texel at 7 m, and at two times that for each level.
            let apart: Vec<[f64; 3]> = levels[..4].par_iter()
                .map(|level| {
                    let rgba: Vec<[u8; 4]> = level.as_chunks::<3>().0.iter().map(|[red, green, blue]| [*red, *green, *blue, 255]).collect();
                    let now = srgb(Overlay::of(colors(&rgba, true).as_chunks::<3>().0).over(under));
                    std::array::from_fn(|channel| now[channel] - before[channel])
                })
                .collect();
            let mean: [f64; 3] = std::array::from_fn(|channel| apart.iter().map(|apart| apart[channel]).sum::<f64>() / apart.len() as f64);
            println!("{file}: before {before:.0?}, now {mean:.1?} apart, the levels are {apart:.1?} apart");
            worst = mean.iter().fold(worst, |worst, apart| worst.max(apart.abs()));
        }
        assert!(worst < 3.0, "{worst}");
    }

    fn types() -> TextureTypes {
        TextureTypes { table: vec![1, 2, 2, 3], files: ["rock", "moss", "sand", "snow"].map(str::to_owned).into(), bedrock: 0 }
    }

    #[test]
    fn an_area_has_the_types_of_its_points_and_no_others() {
        let types = types();
        // The humidity goes to the right and the temperature down. The third number is 0 or more on bedrock.
        for (soil, wanted) in [([0.1, 0.1, -0.01], 1), ([0.9, 0.1, -0.01], 2), ([0.1, 0.9, -0.5], 2), ([1.0, 1.0, -0.01], 3), ([0.1, 0.1, 0.0], 0), ([1.0, 1.0, 0.7], 0)] {
            assert_eq!(types.of_point(soil), wanted, "{soil:?}");
        }
        assert_eq!(used_types(&types, &[[0.9, 0.1, -0.01], [1.0, 1.0, -0.01]]), [false, false, true, true]);
        assert_eq!(numbers(&[false, true, false, true]), [NO_TEXTURE, 0, NO_TEXTURE, 1]);
    }

    #[test]
    fn each_level_of_a_texture_is_at_its_place() {
        // Levels of 4, 2 and 1 texels; the second texture has one level less.
        let texture = |value: u8, levels: u32| -> Vec<Vec<u8>> { (0..levels).map(|level| (0..(4_u8 >> level).pow(2)).flat_map(|texel| [value, level as u8, texel]).collect()).collect() };
        let (atlas, texels) = draw(&[texture(10, 3), texture(20, 2)]);
        assert_eq!(atlas, TextureAtlas { size: 4, levels: 2, textures: 2 });
        let [width, height] = atlas.dimensions();
        assert_eq!(texels.len() as u32, 3 * width * height);
        for (texture, value) in [(0, 10), (1, 20)] {
            for level in 0..2 {
                let ([left, top], side) = atlas.place(texture, level);
                for texel in 0..side * side {
                    let at = 3 * ((top + texel / side) * width + left + texel % side) as usize;
                    assert_eq!(texels[at..at + 3], [value, level as u8, texel as u8]);
                }
            }
        }
    }
}
