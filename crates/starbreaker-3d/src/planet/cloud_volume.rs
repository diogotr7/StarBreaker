//! The noise volumes of the clouds: [`Volume::load`] reads a 3D DDS image with one or two channels and all
//! its levels, [`Volume::at`] samples it as the game does, repeated on all sides.

use starbreaker_dds::decode::{BlockFormat, decode_bc5_to_float_rg, decode_block_compressed};
use starbreaker_dds::types::DxgiFormat;
use starbreaker_dds::{DdsFile, ReadSibling, resolve_format};
use starbreaker_p4k::MappedP4k;

use super::planet_error;
use crate::Error;
use crate::pipeline::P4kSiblingReader;

/// A 3D image with its smaller copies.
pub(super) struct Volume {
    levels: Vec<Level>,
}

struct Level {
    size: [usize; 3],
    /// Slice by slice, row by row. An image with one channel has it two times.
    texels: Vec<[f32; 2]>,
}

impl Volume {
    /// The volume at the P4k path `path`. The large levels are in numbered files beside it.
    pub(super) fn load(p4k: &MappedP4k, path: &str) -> Result<Self, Error> {
        let failed = |reason: String| planet_error(path, reason);
        let entry = p4k.entry_case_insensitive(path).ok_or_else(|| failed("not in the game data".into()))?;
        let base = p4k.read(entry).map_err(|error| failed(error.to_string()))?;
        let siblings = P4kSiblingReader { p4k, base_path: path.to_owned() };
        let mut parts: Vec<_> = (1..).map_while(|number| siblings.read_sibling(&format!(".{number}"))).collect();
        parts.reverse();
        Self::from_parts(&base, &parts.concat()).map_err(failed)
    }

    /// `base` has the header and the last levels, `large` the levels before them, the largest first.
    fn from_parts(base: &[u8], large: &[u8]) -> Result<Self, String> {
        let head = DdsFile::headers_only(base).map_err(|error| error.to_string())?;
        let header = head.header;
        let format = resolve_format(&header.pixel_format, head.dxt10_header.as_ref()).map_err(|error| error.to_string())?;
        if !matches!(format, DxgiFormat::BC4Unorm | DxgiFormat::BC5Unorm) || header.depth < 2 {
            return Err("the noise is not a BC4 or BC5 volume".into());
        }
        let start = if head.dxt10_header.is_some() { 148 } else { 128 };
        let body = [large, &base[start..]].concat();
        let mut rest = body.as_slice();
        let mut levels = Vec::new();
        for level in 0..header.mipmap_count.max(1) {
            let [width, height, depth] = [header.width, header.height, header.depth].map(|size| (size >> level).max(1));
            let slice = (width.div_ceil(4) * height.div_ceil(4)) as usize * format.block_size();
            let data = rest.split_off(..slice * depth as usize).ok_or_else(|| format!("level {level} of the noise is cut off"))?;
            let mut texels = Vec::with_capacity((width * height * depth) as usize);
            for slice in data.chunks_exact(slice) {
                if format == DxgiFormat::BC5Unorm {
                    texels.extend_from_slice(decode_bc5_to_float_rg(slice, width, height, false).as_chunks::<2>().0);
                } else {
                    let pixels = decode_block_compressed(slice, width, height, BlockFormat::BC4, false).map_err(|error| error.to_string())?;
                    texels.extend(pixels.as_chunks::<4>().0.iter().map(|pixel| [f32::from(pixel[0]) / 255.0; 2]));
                }
            }
            levels.push(Level { size: [width, height, depth].map(|size| size as usize), texels });
        }
        Ok(Self { levels })
    }

    /// The side and the texels of each level, slice by slice and row by row. `None` if a level is no cube.
    pub(super) fn cubes(&self) -> Option<Vec<(usize, &[[f32; 2]])>> {
        self.levels.iter().map(|level| (level.size == [level.size[0]; 3]).then_some((level.size[0], level.texels.as_slice()))).collect()
    }

    /// A volume with this value everywhere.
    #[cfg(test)]
    pub(super) fn even(value: [f32; 2]) -> Self {
        Self::cube(1, vec![value])
    }

    /// A volume with one level of `side` texels on each side.
    #[cfg(test)]
    pub(super) fn cube(side: usize, texels: Vec<[f32; 2]>) -> Self {
        Self::from_cubes(vec![(side, texels)])
    }

    #[cfg(test)]
    pub(super) fn from_cubes(levels: Vec<(usize, Vec<[f32; 2]>)>) -> Self {
        let level = |(side, texels): (usize, Vec<_>)| {
            assert_eq!(texels.len(), side.pow(3));
            Level { size: [side; 3], texels }
        };
        Self { levels: levels.into_iter().map(level).collect() }
    }

    /// Texels along one side of the largest level.
    pub(super) fn width(&self) -> usize {
        self.levels[0].size[0]
    }

    /// The two channels at `place`, 1 for one repeat, between two levels.
    pub(super) fn at(&self, place: [f64; 3], level: f64) -> [f64; 2] {
        let level = level.clamp(0.0, (self.levels.len() - 1) as f64);
        let (first, between) = (level as usize, level.fract());
        let near = self.levels[first].at(place);
        if between == 0.0 {
            return near;
        }
        let far = self.levels[first + 1].at(place);
        [0, 1].map(|channel| near[channel] + (far[channel] - near[channel]) * between)
    }
}

impl Level {
    fn at(&self, place: [f64; 3]) -> [f64; 2] {
        let [x, y, z] = [0, 1, 2].map(|axis| {
            let size = self.size[axis];
            let at = place[axis] * size as f64 - 0.5;
            let first = at.floor();
            let index = (first as i64).rem_euclid(size as i64) as usize;
            [(index, 1.0 - (at - first)), ((index + 1) % size, at - first)]
        });
        let mut sum = [0.0; 2];
        for (z, in_z) in z {
            for (y, in_y) in y {
                for (x, in_x) in x {
                    let texel = self.texels[(z * self.size[1] + y) * self.size[0] + x];
                    let weight = in_x * in_y * in_z;
                    sum = [0, 1].map(|channel| sum[channel] + f64::from(texel[channel]) * weight);
                }
            }
        }
        sum
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 4 x 4 x 2 with BC4: the first slice is `first`, the second `second`. Then a level of 2 x 2 x 1.
    fn file(first: u8, second: u8, small: u8) -> Vec<u8> {
        let mut file = vec![0u8; 128];
        for (place, value) in [(0, 0x2053_4444), (4, 124), (12, 4), (16, 4), (24, 2), (28, 2), (76, 32), (80, 4), (84, u32::from_le_bytes(*b"ATI1"))] {
            file[place..place + 4].copy_from_slice(&u32::to_le_bytes(value));
        }
        for value in [first, second, small] {
            // Both ends of the block have the value, and each texel is the first end.
            file.extend([value, value, 0, 0, 0, 0, 0, 0]);
        }
        file
    }

    #[test]
    fn a_volume_is_filtered_in_depth_and_between_levels_and_repeats() {
        let volume = Volume::from_parts(&file(0, 255, 51), &[]).unwrap();
        let near = |place, level, wanted: f64| {
            let got = volume.at(place, level);
            assert!(got.iter().all(|got| (got - wanted).abs() < 1e-6), "{got:?}, not {wanted}");
        };
        assert_eq!(volume.width(), 4);
        near([0.1, 0.7, 0.25], 0.0, 0.0);
        near([0.1, 0.7, 0.75], 0.0, 1.0);
        near([0.1, 0.7, 0.5], 0.0, 0.5);
        near([-3.9, 5.7, 1.0], 0.0, 0.5);
        near([0.1, 0.7, 0.75], 0.5, 0.6);
        near([0.1, 0.7, 0.75], 9.0, 0.2);
        // The first level can be in another file.
        let (base, large) = (file(0, 255, 51), 128..144);
        let split = Volume::from_parts(&[&base[..128], &base[144..]].concat(), &base[large]).unwrap();
        assert_eq!(split.at([0.3; 3], 0.3), volume.at([0.3; 3], 0.3));
    }

    #[test]
    fn a_file_that_is_no_volume_or_is_cut_off_is_refused() {
        let mut flat = file(0, 1, 2);
        flat[24] = 0;
        assert!(Volume::from_parts(&flat, &[]).is_err_and(|error| error.contains("volume")));
        let file = file(0, 1, 2);
        assert!(Volume::from_parts(&file[..150], &[]).is_err_and(|error| error.contains("cut off")));
    }
}
