//! The images that the surface of a body reads, as linear float EXR files.
//!
//! [`values_exr`] keeps the two channels of a global map with no rounding to 8 bits, [`height_exr`] the 16 bits of a height map.
//! [`read_map`] is for the maps that the exporter reads itself: those of the clouds.
//! [`table_exr`] and [`color_exr`] make the colours of a table level, of the tint gradient of a gas
//! giant and of the image of a star linear: the game does that before it filters a texture, and Cycles filters an 8-bit
//! sRGB image first (WOR-4650).

use starbreaker_dds::DdsFile;
use starbreaker_p4k::MappedP4k;

use super::clouds::Map;
use super::{ColorMip, planet_error};
use crate::Error;
use crate::decomposed::rgb_to_exr;
use crate::pipeline::P4kSiblingReader;
use crate::pipeline::palette::srgb_to_linear;

/// The global map at the P4k path `path`, a climate map or a cloud map: red and green are its two
/// values, blue is 0.
pub(super) fn values_exr(p4k: &MappedP4k, path: &str) -> Result<Vec<u8>, Error> {
    let (values, [width, height]) = map_values(p4k, path)?;
    let rgb: Vec<f32> = values.into_iter().flat_map(|[x, y]| [x, y, 0.0]).collect();
    exr(width, height, &rgb).ok_or_else(|| planet_error(path, "the map could not be written as EXR"))
}

/// The two values of each texel of the climate map or the cloud map at `path`, 0 to 1, and its width and height.
pub(super) fn map_values(p4k: &MappedP4k, path: &str) -> Result<(Vec<[f32; 2]>, [u32; 2]), Error> {
    let image = read_dds(p4k, path)?;
    if image.is_srgb() {
        return Err(planet_error(path, "the map is a colour image; its values must be linear"));
    }
    let values = image.decode_bc5_to_float_rg(0).map_err(|error| planet_error(path, error))?
        .ok_or_else(|| planet_error(path, "the map is not BC5 with two unsigned channels"))?;
    Ok((values.as_chunks::<2>().0.to_vec(), image.dimensions(0).into()))
}

/// The height map at the P4k path `path`, 0 to 1 in red, and its width and height.
pub(super) fn height_exr(p4k: &MappedP4k, path: &str) -> Result<(Vec<u8>, [u32; 2]), Error> {
    let (values, [width, height]) = height_values(p4k, path)?;
    let rgb: Vec<f32> = values.into_iter().flat_map(|height| [f32::from(height) / f32::from(u16::MAX), 0.0, 0.0]).collect();
    let file = exr(width, height, &rgb).ok_or_else(|| planet_error(path, "the height map could not be written as EXR"))?;
    Ok((file, [width, height]))
}

/// The texels of the height map at `path` as the file has them, and its width and height.
pub(super) fn height_values(p4k: &MappedP4k, path: &str) -> Result<(Vec<u16>, [u32; 2]), Error> {
    let image = read_dds(p4k, path)?;
    let values = heights(&image).ok_or_else(|| planet_error(path, "the height map is not one channel of 16 bits"))?;
    Ok((values, image.dimensions(0).into()))
}

/// The heights of an image with one channel of 16 bits.
fn heights(image: &DdsFile) -> Option<Vec<u16>> {
    let format = image.header.pixel_format;
    let has_one_channel = format.four_cc == [0; 4] && (format.rgb_bit_count, format.r_bit_mask) == (16, 0xffff);
    let values = image.mip_data.first().filter(|_| has_one_channel)?.as_chunks::<2>().0;
    Some(values.iter().map(|value| u16::from_le_bytes(*value)).collect())
}

/// The image at the P4k path `path` as linear RGB, with all its rows. A gradient or a pattern that the game stores
/// linear stays as it is.
pub(super) fn color_exr(p4k: &MappedP4k, path: &str) -> Result<Vec<u8>, Error> {
    let image = read_dds(p4k, path)?;
    let texels = image.decode_rgba(0).map_err(|error| planet_error(path, error))?;
    let (width, height) = image.dimensions(0);
    exr(width, height, &colors(texels.as_chunks::<4>().0, image.is_srgb()))
        .ok_or_else(|| planet_error(path, "the image could not be written as EXR"))
}

/// The image at the P4k path `path` with linear values. The game `repeats` a global map.
pub(super) fn read_map(p4k: &MappedP4k, path: &str, repeats: bool) -> Result<Map, Error> {
    let image = read_dds(p4k, path)?;
    let (width, height) = image.dimensions(0);
    let texels = image.decode_rgba(0).map_err(|error| planet_error(path, error))?;
    let texels = texels.as_chunks::<4>().0;
    let colors = colors(texels, image.is_srgb());
    let texels = colors.as_chunks::<3>().0.iter().zip(texels).map(|([red, green, blue], texel)| [*red, *green, *blue, f32::from(texel[3]) / 255.0]).collect();
    Ok(Map { size: [width as usize, height as usize], texels, repeats })
}

pub(super) fn read_dds(p4k: &MappedP4k, path: &str) -> Result<DdsFile, Error> {
    let entry = p4k.entry_case_insensitive(path).ok_or_else(|| planet_error(path, "not in the game data"))?;
    let bytes = p4k.read(entry).map_err(|error| planet_error(path, error))?;
    let siblings = P4kSiblingReader { p4k, base_path: path.to_owned() };
    DdsFile::from_split(&bytes, &siblings).map_err(|error| planet_error(path, error))
}

/// The colours of `level` as linear RGB, row by row as in the game. The gloss is not in the image:
/// the far pass does not read it.
pub(super) fn table_exr(level: &ColorMip) -> Option<Vec<u8>> {
    exr(level.size as u32, level.size as u32, &colors(&level.texels, true))
}

/// The linear RGB of 8-bit texels.
pub(super) fn colors(texels: &[[u8; 4]], srgb: bool) -> Vec<f32> {
    let linear = |byte: u8| if srgb { srgb_to_linear(f32::from(byte) / 255.0) } else { f32::from(byte) / 255.0 };
    texels.iter().flat_map(|[red, green, blue, _]| [*red, *green, *blue].map(linear)).collect()
}

/// An EXR file with RGB as 32-bit floats, row by row from the top.
pub(super) fn exr(width: u32, height: u32, rgb: &[f32]) -> Option<Vec<u8>> {
    rgb_to_exr(width, height, rgb, false, exr::prelude::Encoding::SMALL_LOSSLESS)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// RGB, row by row from the top.
    pub(in crate::planet) fn read(file: Vec<u8>) -> Vec<f32> {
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
    fn a_height_map_has_16_bits() {
        // The header of `stanton4_elev.dds`, 3 x 1 here.
        let mut file = vec![0u8; 128];
        for (place, value) in [(0, 0x2053_4444), (4, 124), (12, 1), (16, 3), (28, 1), (76, 32), (80, 0x40), (88, 16), (92, 0xffff)] {
            file[place..place + 4].copy_from_slice(&u32::to_le_bytes(value));
        }
        file.extend([0x00, 0x40, 0xff, 0xff, 0x01, 0x00]);
        assert_eq!(heights(&DdsFile::from_bytes(&file).unwrap()).unwrap(), [16384, 65535, 1]);
        file[88] = 8;
        assert_eq!(heights(&DdsFile::from_bytes(&file).unwrap()), None);
    }

    #[test]
    fn a_table_keeps_its_rows_and_is_linear() {
        let level = ColorMip { size: 2, texels: vec![[0, 10, 255, 9], [128, 0, 0, 9], [0, 188, 0, 9], [255, 255, 255, 0]] };
        // sRGB to linear by hand: 10 is on the straight part (10 / 255 / 12.92).
        let wanted = [0.0, 0.003_035_27, 1.0, 0.215_860_5, 0.0, 0.0, 0.0, 0.502_886_5, 0.0, 1.0, 1.0, 1.0];
        assert!(colors(&level.texels, true).iter().zip(wanted).all(|(got, wanted): (&f32, f32)| (got - wanted).abs() < 1e-6));

        // The file has the same rows from its top, not rounded.
        let image = read(table_exr(&level).unwrap());
        assert_eq!(image, colors(&level.texels, true));
        assert_eq!(colors(&[[0, 51, 255, 9]], false), [0.0, 0.2, 1.0], "an image that is linear stays as it is");
    }
}
