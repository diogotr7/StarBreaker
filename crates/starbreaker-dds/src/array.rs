//! A texture that is an array of pictures of one size (the `arraySize` of the
//! DX10 header), for example the pictures of a tree from each direction:
//! [`DdsFile::array_size`] and [`DdsFile::decode_array_rgba`].
//!
//! In a split file a numbered sibling has one mip of all pictures, one after
//! the other.

use crate::dds_file::DdsFile;
use crate::error::DdsError;

impl DdsFile {
    /// The number of pictures of a texture array; 1 for a texture that is no
    /// array, and for a cube map.
    pub fn array_size(&self) -> u32 {
        self.dxt10_header.as_ref().filter(|_| !self.is_cubemap()).map_or(1, |dx10| dx10.array_size)
    }

    /// Each picture of the array at the largest mip, as RGBA8 pixels. An error
    /// if the file does not have the bytes of all pictures.
    pub fn decode_array_rgba(&self) -> Result<Vec<Vec<u8>>, DdsError> {
        let count = self.array_size() as usize;
        let data = self.mip_data.first().ok_or(DdsError::MipOutOfRange { level: 0, max: 0 })?;
        let (size, (width, height)) = (self.mip_size(0), self.dimensions(0));
        if size == 0 || data.len() != size * count {
            return Err(DdsError::Image(format!("{} bytes for an array of {count} pictures of {size} bytes", data.len())));
        }
        data.chunks_exact(size).map(|picture| self.decode_pixels(picture, width, height)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sibling::ReadSibling;

    struct Siblings(Vec<(&'static str, Vec<u8>)>);

    impl ReadSibling for Siblings {
        fn read_sibling(&self, suffix: &str) -> Option<Vec<u8>> {
            self.0.iter().find(|(name, _)| *name == suffix).map(|(_, bytes)| bytes.clone())
        }
    }

    /// A 4 x 4 BC4 array of `count` pictures with one mip, with no pixels.
    fn header(count: u32) -> Vec<u8> {
        let mut words = [0u32; 1 + 31 + 5];
        words[0] = u32::from_le_bytes(*b"DDS ");
        (words[1], words[3], words[4], words[7]) = (124, 4, 4, 1);
        (words[19], words[20], words[21]) = (32, 4, u32::from_le_bytes(*b"DX10"));
        (words[32], words[33], words[35]) = (80, 3, count);
        words.iter().flat_map(|word| word.to_le_bytes()).collect()
    }

    /// A BC4 block of one value.
    fn block(value: u8) -> [u8; 8] {
        [value, value, 0, 0, 0, 0, 0, 0]
    }

    #[test]
    fn each_picture_of_an_array_is_decoded_in_its_order() {
        let values = [10u8, 90, 200];
        let siblings = Siblings(vec![(".1", values.iter().flat_map(|v| block(*v)).collect())]);
        let dds = DdsFile::from_split(&header(3), &siblings).unwrap();
        assert_eq!(dds.array_size(), 3);
        let pictures = dds.decode_array_rgba().unwrap();
        assert_eq!(pictures.iter().map(|p| (p.len(), p[0])).collect::<Vec<_>>(), values.map(|v| (4 * 4 * 4, v)));
    }

    #[test]
    fn an_array_without_all_its_pictures_is_an_error() {
        let siblings = Siblings(vec![(".1", block(10).to_vec())]);
        let dds = DdsFile::from_split(&header(3), &siblings).unwrap();
        assert!(dds.decode_array_rgba().is_err());
    }
}
