//! The images that the surface of a body reads, as linear float EXR files.
//!
//! [`climate_exr`] keeps the two channels of the climate map with no rounding to 8 bits.
//! [`table_exr`] makes the colours of one table level linear: the game does that before it filters
//! a texture, and Cycles filters an 8-bit sRGB image first (WOR-4650).

use starbreaker_dds::DdsFile;
use starbreaker_p4k::MappedP4k;

use super::{ColorMip, planet_error};
use crate::Error;
use crate::decomposed::rgb_to_exr;
use crate::pipeline::P4kSiblingReader;
use crate::pipeline::palette::srgb_to_linear;

/// The climate map at the P4k path `path`: red and green are its two values, blue is 0.
pub(super) fn climate_exr(p4k: &MappedP4k, path: &str) -> Result<Vec<u8>, Error> {
    let entry = p4k.entry_case_insensitive(path).ok_or_else(|| planet_error(path, "not in the game data"))?;
    let bytes = p4k.read(entry).map_err(|error| planet_error(path, error))?;
    let siblings = P4kSiblingReader { p4k, base_path: path.to_owned() };
    let image = DdsFile::from_split(&bytes, &siblings).map_err(|error| planet_error(path, error))?;
    if image.is_srgb() {
        return Err(planet_error(path, "the climate map is a colour image; its values must be linear"));
    }
    let values = image.decode_bc5_to_float_rg(0).map_err(|error| planet_error(path, error))?
        .ok_or_else(|| planet_error(path, "the climate map is not BC5 with two unsigned channels"))?;
    let rgb: Vec<f32> = values.as_chunks::<2>().0.iter().flat_map(|[x, y]| [*x, *y, 0.0]).collect();
    let (width, height) = image.dimensions(0);
    exr(width, height, &rgb).ok_or_else(|| planet_error(path, "the climate map could not be written as EXR"))
}

/// The colours of `level` as linear RGB, row by row as in the game. The gloss is not in the image:
/// the far pass does not read it.
pub(super) fn table_exr(level: &ColorMip) -> Option<Vec<u8>> {
    exr(level.size as u32, level.size as u32, &linear_colors(level))
}

fn linear_colors(level: &ColorMip) -> Vec<f32> {
    level.texels.iter().flat_map(|[red, green, blue, _]| [red, green, blue].map(|byte| srgb_to_linear(f32::from(*byte) / 255.0))).collect()
}

fn exr(width: u32, height: u32, rgb: &[f32]) -> Option<Vec<u8>> {
    rgb_to_exr(width, height, rgb, false, exr::prelude::Encoding::SMALL_LOSSLESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RGB, row by row from the top.
    fn read(file: Vec<u8>) -> Vec<f32> {
        use exr::prelude::*;
        let image = exr::prelude::read().no_deep_data().largest_resolution_level().all_channels().first_valid_layer().all_attributes()
            .from_buffered(std::io::Cursor::new(file)).unwrap();
        let channel = |name: &str| {
            let channel = image.layer_data.channel_data.list.iter().find(|channel| channel.name.to_string() == name).unwrap();
            let FlatSamples::F32(samples) = &channel.sample_data else { panic!("{name} is not 32-bit float") };
            samples.clone()
        };
        let [red, green, blue] = ["R", "G", "B"].map(channel);
        (0..red.len()).flat_map(|pixel| [red[pixel], green[pixel], blue[pixel]]).collect()
    }

    #[test]
    fn a_table_keeps_its_rows_and_is_linear() {
        let level = ColorMip { size: 2, texels: vec![[0, 10, 255, 9], [128, 0, 0, 9], [0, 188, 0, 9], [255, 255, 255, 0]] };
        // sRGB to linear by hand: 10 is on the straight part (10 / 255 / 12.92).
        let wanted = [0.0, 0.003_035_27, 1.0, 0.215_860_5, 0.0, 0.0, 0.0, 0.502_886_5, 0.0, 1.0, 1.0, 1.0];
        assert!(linear_colors(&level).iter().zip(wanted).all(|(got, wanted): (&f32, f32)| (got - wanted).abs() < 1e-6));

        // The file has the same rows from its top, not rounded.
        let image = read(table_exr(&level).unwrap());
        assert_eq!(image, linear_colors(&level));
    }
}
