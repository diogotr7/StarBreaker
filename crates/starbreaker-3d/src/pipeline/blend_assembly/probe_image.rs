//! The equirectangular image of a probe cube: [`Cube::read`] and [`Cube::equirect`], the port of
//! `cube_to_equirect` in the add-on's `env_probe_utils.py`, which has the reasons.
//!
//! The image has half floats, as the cube of the export, and ZIP blocks. Blender packs the add-on's
//! own image with 32-bit floats and no compression, which is four times the size.

use std::f64::consts::PI;
use std::io::Cursor;

use exr::prelude::{Blocks, Compression, Encoding, LineOrder};

use crate::decomposed::rgb_to_exr;

/// The six faces of a cube in the order +X, -X, +Y, -Y, +Z, -Z, each from the top row down.
pub(super) struct Cube {
    edge: usize,
    pixels: Vec<[f32; 3]>,
}

/// The direction of a texel, and the part of the sphere that it covers.
type Texel = ([f64; 3], f64);

impl Cube {
    /// Read a cube file of the export (`dds_faces_stacked_y`).
    pub(super) fn read(file: &[u8]) -> Result<Self, String> {
        use exr::prelude::{read, ReadChannels, ReadLayers};
        let layer = read().no_deep_data().largest_resolution_level().all_channels().first_valid_layer().all_attributes();
        let layer = layer.from_buffered(Cursor::new(file)).map_err(|error| error.to_string())?.layer_data;
        let (edge, height) = (layer.size.width(), layer.size.height());
        if edge == 0 || height != 6 * edge {
            return Err(format!("{edge} by {height} pixels are no stacked cube"));
        }
        let mut pixels = vec![[0.0; 3]; edge * height];
        for (index, name) in ["R", "G", "B"].into_iter().enumerate() {
            let channel = layer.channel_data.list.iter().find(|channel| channel.name.eq(name)).ok_or_else(|| format!("no channel {name}"))?;
            for (pixel, value) in pixels.iter_mut().zip(channel.sample_data.values_as_f32()) {
                pixel[index] = value;
            }
        }
        Ok(Self { edge, pixels })
    }

    /// Four faces side by side, two high: the size at which the image keeps the pixels of the cube.
    pub(super) fn full_size(&self) -> [usize; 2] {
        [4 * self.edge, 2 * self.edge]
    }

    /// The image as an EXR file. Each pixel is the mean of the texels in it, by the part of the sphere
    /// that they cover. A pixel with no texel has the nearest one.
    pub(super) fn equirect(&self, [width, height]: [usize; 2]) -> Result<Vec<u8>, String> {
        let mut sums = vec![([0.0; 3], 0.0); width * height];
        for ((direction, weight), pixel) in self.texels().zip(&self.pixels) {
            let [x, y, z] = direction;
            let u = 0.5 - y.atan2(x) / (2.0 * PI);
            let v = 0.5 + z.clamp(-1.0, 1.0).asin() / PI;
            let cell = |part: f64, count: usize| ((part * count as f64) as usize).min(count - 1);
            let (sum, total) = &mut sums[cell(v, height) * width + cell(u, width)];
            for (sum, value) in sum.iter_mut().zip(pixel) {
                *sum += weight * f64::from(*value);
            }
            *total += weight;
        }
        let mut pixels = Vec::with_capacity(3 * width * height);
        // The first row of the file is the top one.
        for row in (0..height).rev() {
            for column in 0..width {
                let (sum, total) = sums[row * width + column];
                let mean = || sum.map(|sum| (sum / total) as f32);
                pixels.extend(if total > 0.0 { mean() } else { self.nearest(equirect_direction(column, row, width, height)) });
            }
        }
        let encoding = Encoding { compression: Compression::ZIP16, blocks: Blocks::ScanLines, line_order: LineOrder::Increasing };
        rgb_to_exr(width as u32, height as u32, &pixels, true, encoding).ok_or_else(|| "the image cannot be encoded".to_string())
    }

    /// The texels in the order of the pixels.
    fn texels(&self) -> impl Iterator<Item = Texel> + '_ {
        let edge = self.edge as f64;
        let place = move |index: usize| (index as f64 + 0.5) / edge * 2.0 - 1.0;
        (0..self.pixels.len()).map(move |index| {
            let (x, y) = (place(index % self.edge), place(index / self.edge % self.edge));
            // The orientation of the faces in Direct3D.
            let direction = match index / (self.edge * self.edge) {
                0 => [1.0, -y, -x],
                1 => [-1.0, -y, x],
                2 => [x, 1.0, y],
                3 => [x, -1.0, -y],
                4 => [x, -y, 1.0],
                _ => [-x, -y, -1.0],
            };
            let length = direction.iter().map(|part: &f64| part * part).sum::<f64>().sqrt();
            (direction.map(|part| part / length), (2.0 / edge).powi(2) / length.powi(3))
        })
    }

    fn nearest(&self, direction: [f64; 3]) -> [f32; 3] {
        let size = direction.map(f64::abs);
        let axis = (1..3).fold(0, |largest, axis| if size[axis] > size[largest] { axis } else { largest });
        let [x, y, z] = direction.map(|part| part / size[axis]);
        let is_negative = direction[axis] < 0.0;
        let (column, row) = match (axis, is_negative) {
            (0, false) => (-z, -y),
            (0, true) => (z, -y),
            (1, false) => (x, z),
            (1, true) => (x, -z),
            (2, false) => (x, -y),
            _ => (-x, -y),
        };
        let cell = |place: f64| (((place + 1.0) * 0.5 * self.edge as f64) as usize).min(self.edge - 1);
        self.pixels[((2 * axis + usize::from(is_negative)) * self.edge + cell(row)) * self.edge + cell(column)]
    }
}

/// The direction of the centre of a pixel, with the rows from the bottom up, in the mapping of
/// Blender's Environment Texture.
fn equirect_direction(column: usize, row: usize, width: usize, height: usize) -> [f64; 3] {
    let azimuth = (0.5 - (column as f64 + 0.5) / width as f64) * 2.0 * PI;
    let elevation = ((row as f64 + 0.5) / height as f64 - 0.5) * PI;
    [elevation.cos() * azimuth.cos(), elevation.cos() * azimuth.sin(), elevation.sin()]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cube whose faces have the colours 1 to 6.
    pub(crate) fn cube(edge: usize) -> Cube {
        Cube { edge, pixels: (0..6 * edge * edge).map(|index| [(index / (edge * edge) + 1) as f32; 3]).collect() }
    }

    fn pixel(file: &[u8], width: usize, column: usize, row: usize) -> f32 {
        use exr::prelude::{read, ReadChannels, ReadLayers};
        let image = read().no_deep_data().largest_resolution_level().all_channels().first_valid_layer().all_attributes().from_buffered(Cursor::new(file)).unwrap();
        let red = image.layer_data.channel_data.list.iter().find(|channel| channel.name.eq("R")).unwrap();
        red.sample_data.values_as_f32().nth(row * width + column).unwrap()
    }

    /// Blender's mapping: the middle of the image is +X, a quarter to the left is +Y, the top is +Z.
    /// The small image has the mean of many texels in a pixel, the large one has pixels with no texel.
    #[test]
    fn each_face_is_at_its_place_in_the_image() {
        for (edge, [width, height]) in [(16, [16, 8]), (4, [64, 32])] {
            let file = cube(edge).equirect([width, height]).unwrap();
            let (middle, quarter) = (height / 2, width / 4);
            for (column, row, face) in [
                (width / 2, middle, 1.0), (0, middle, 2.0), (quarter, middle, 3.0), (3 * quarter, middle, 4.0), (0, 0, 5.0), (0, height - 1, 6.0),
            ] {
                assert_eq!(pixel(&file, width, column, row), face, "{width} by {height}: column {column}, row {row}");
            }
        }
    }

    /// The image keeps the light of the cube, at any size.
    #[test]
    fn the_texels_cover_the_sphere_one_time() {
        let total: f64 = cube(32).texels().map(|(_, weight)| weight).sum();
        assert!((total - 4.0 * PI).abs() < 4e-3, "{total}");
    }

    #[test]
    fn a_file_that_is_no_stacked_cube_is_an_error() {
        let file = crate::decomposed::float_rgb_to_exr(2, 2, &[1.0; 12], true).unwrap();
        assert_eq!(Cube::read(&file).err().unwrap(), "2 by 2 pixels are no stacked cube");
        assert!(Cube::read(b"no image").is_err());
    }
}
