//! The mip levels of an image as PNG files: the port of `runtime/mip_chain.py` at the tag
//! `last-material-builder`, which has the reasons.
//!
//! [`mip_pngs`] must give the bytes of that file, which are in `tests/fixtures/mips.json`: the same
//! image is then the same file.

use image::{DynamicImage, ImageFormat, RgbaImage};

/// The most bytes in one stored block of a zlib stream.
const STORED_BLOCK: usize = 0xFFFF;
const CHANNELS: usize = 4;

/// The texels of a PNG file, if its channels are bytes. Blender keeps other files as floats.
pub fn read_png(file: &[u8]) -> Result<RgbaImage, String> {
    let image = image::load_from_memory_with_format(file, ImageFormat::Png).map_err(|error| error.to_string())?;
    match image {
        DynamicImage::ImageLuma8(_) | DynamicImage::ImageLumaA8(_) | DynamicImage::ImageRgb8(_) | DynamicImage::ImageRgba8(_) => Ok(image.to_rgba8()),
        other => Err(format!("its channels are {:?}, not bytes", other.color())),
    }
}

/// The number of levels below level 0, down to one texel on the long side.
pub fn mip_count(width: u32, height: u32) -> u32 {
    width.max(height).ilog2()
}

/// The PNG file of levels 1 to [`mip_count`].
pub fn mip_pngs(image: &RgbaImage) -> Vec<Vec<u8>> {
    let mut level = Level::new(image);
    (0..mip_count(image.width(), image.height()))
        .map(|_| {
            level = level.next();
            level.png()
        })
        .collect()
}

/// The means of the bytes of level 0. The first row is the bottom one, as in Blender: a side
/// with an odd count drops its last row or column.
struct Level {
    width: usize,
    height: usize,
    values: Vec<f32>,
}

impl Level {
    fn new(image: &RgbaImage) -> Self {
        let (width, height) = (image.width() as usize, image.height() as usize);
        let rows = image.as_raw().chunks_exact(width * CHANNELS).rev();
        Self { width, height, values: rows.flatten().map(|byte| f32::from(*byte)).collect() }
    }

    fn next(&self) -> Self {
        let rows = if self.height > 1 { self.halved_rows() } else { Self { values: self.values.clone(), ..*self } };
        if rows.width > 1 { rows.halved_columns() } else { rows }
    }

    fn halved_rows(&self) -> Self {
        let row = self.width * CHANNELS;
        let pairs = self.values.chunks_exact(2 * row).map(|pair| pair.split_at(row));
        let values = pairs.flat_map(|(a, b)| a.iter().zip(b).map(|(a, b)| 0.5 * (a + b))).collect();
        Self { width: self.width, height: self.height / 2, values }
    }

    fn halved_columns(&self) -> Self {
        let rows = self.values.chunks_exact(self.width * CHANNELS);
        let pairs = rows.flat_map(|row| row.chunks_exact(2 * CHANNELS));
        let values = pairs.flat_map(|pair| (0..CHANNELS).map(move |c| 0.5 * (pair[c] + pair[c + CHANNELS]))).collect();
        Self { width: self.width / 2, height: self.height, values }
    }

    /// A PNG file with no compression and no row filter, rounded to bytes.
    fn png(&self) -> Vec<u8> {
        let mut data = Vec::with_capacity(self.height * (1 + self.width * CHANNELS));
        for row in self.values.chunks_exact(self.width * CHANNELS).rev() {
            data.push(0);
            data.extend(row.iter().map(|value| (value + 0.5).floor() as u8));
        }
        let mut stream = vec![0x78, 0x01];
        let last = data.len().div_ceil(STORED_BLOCK) - 1;
        for (index, block) in data.chunks(STORED_BLOCK).enumerate() {
            let size = block.len() as u16;
            stream.push(u8::from(index == last));
            stream.extend(size.to_le_bytes());
            stream.extend((!size).to_le_bytes());
            stream.extend(block);
        }
        stream.extend(adler32(&data).to_be_bytes());

        // 8 bits, RGBA, no interlace.
        let header = [&(self.width as u32).to_be_bytes()[..], &(self.height as u32).to_be_bytes(), &[8, 6, 0, 0, 0]].concat();
        let mut file = b"\x89PNG\r\n\x1a\n".to_vec();
        for (kind, body) in [(b"IHDR", header), (b"IDAT", stream), (b"IEND", Vec::new())] {
            file.extend((body.len() as u32).to_be_bytes());
            let start = file.len();
            file.extend(kind);
            file.extend(body);
            let checksum = crc32fast::hash(&file[start..]);
            file.extend(checksum.to_be_bytes());
        }
        file
    }
}

fn adler32(data: &[u8]) -> u32 {
    const MODULUS: u32 = 65521;
    let (mut a, mut b) = (1, 0);
    for block in data.chunks(5552) {
        // The most bytes for which `b` stays below 2^32.
        for byte in block {
            a += u32::from(*byte);
            b += a;
        }
        (a, b) = (a % MODULUS, b % MODULUS);
    }
    b << 16 | a
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `blender_addon/tests/test_graph_plan_parity.py` at the tag `last-material-builder` wrote the
    /// file.
    #[test]
    fn the_files_are_the_ones_of_the_add_on() {
        let bytes = |text: &str| -> Vec<u8> {
            text.as_bytes().chunks(2).map(|pair| u8::from_str_radix(str::from_utf8(pair).unwrap(), 16).unwrap()).collect()
        };
        let cases: Vec<Vec<String>> = serde_json::from_str(include_str!("../tests/fixtures/mips.json")).unwrap();
        for case in cases {
            let image = read_png(&bytes(&case[0])).unwrap();
            let want: Vec<_> = case[1..].iter().map(|file| bytes(file)).collect();
            assert_eq!(mip_pngs(&image), want, "{} x {}", image.width(), image.height());
        }
    }

    #[test]
    fn a_long_file_has_more_than_one_block() {
        let image = RgbaImage::from_fn(300, 260, |x, y| image::Rgba([x as u8, y as u8, (x * y) as u8, 255]));
        let level = read_png(&mip_pngs(&image)[0]).unwrap();
        assert_eq!(level.dimensions(), (150, 130));
        // Texels 100 to 101 and, from the top, 60 to 61.
        assert_eq!(level.get_pixel(50, 30).0, [101, 61, ((100 * 60 % 256 + 100 * 61 % 256 + 101 * 60 % 256 + 101 * 61 % 256) as f32 / 4.0).round() as u8, 255]);
    }
}
