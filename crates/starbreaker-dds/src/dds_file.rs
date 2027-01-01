//! DDS header parsing, split mip reassembly (full or selected), and colour/alpha decoding.
use std::ops::Range;
use std::path::Path;

use starbreaker_common::SpanReader;

pub use crate::alpha::{AlphaMipFormat, AlphaMipLayout};

use crate::alpha::{
    decode_r8_alpha_mip, infer_alpha_mip_format_from_payload, parse_alpha_tail_mips,
    parse_raw_alpha_tail_mips,
};
use crate::decode::{BlockFormat, decode_block_compressed};
use crate::error::DdsError;
use crate::selected::{NumberedSiblings, SelectedDds};
use crate::sibling::ReadSibling;
use crate::types::{DDS_MAGIC, DdsHeader, DdsHeaderDxt10, DdsPixelFormat, DxgiFormat};

/// CryEngine extends the DDS header: `reserved1[1]` holds the image flags
/// (`CImageExtensionHelper::EIF_*`), `reserved1[2]` the average brightness
/// of the image as an `f32` (`fAvgBrightness`), and `reserved2[2]`
/// (`dwTextureStage`) the `'CRYF'` marker that makes them valid.
const CRY_IMAGE_FLAGS_INDEX: usize = 1;
const CRY_AVG_BRIGHTNESS_INDEX: usize = 2;
const CRY_MARKER_INDEX: usize = 2;
const CRY_MARKER: u32 = u32::from_le_bytes(*b"FYRC");
/// `EIF_SRGBRead`: the texture is read through an sRGB format.
const CRY_IMAGE_FLAG_SRGB_READ: u32 = 0x800;
/// DXGI `*_UNORM_SRGB` formats: R8G8B8A8, BC1, BC2, BC3, B8G8R8A8, B8G8R8X8, BC7.
const DXGI_SRGB_FORMATS: [u32; 7] = [29, 72, 75, 78, 91, 93, 99];

/// A parsed DDS texture with separated mip levels.
pub struct DdsFile {
    pub header: DdsHeader,
    pub dxt10_header: Option<DdsHeaderDxt10>,
    /// Mip levels, index 0 = largest (full resolution).
    pub mip_data: Vec<Vec<u8>>,
    /// Alpha channel mip levels (empty if none). Same ordering as mip_data.
    pub alpha_mip_data: Vec<Vec<u8>>,
    /// Legacy summary format declared by an alpha tail DDS header, if present.
    pub alpha_mip_format: Option<AlphaMipFormat>,
    /// Encoding for each alpha/smoothness mip when known from headers or raw-tail splitting.
    /// `None` means the payload has no header and must be inferred from mip dimensions.
    pub alpha_mip_formats: Vec<Option<AlphaMipFormat>>,
    /// Source layout for each alpha/smoothness mip, parallel to alpha_mip_data.
    pub alpha_mip_layouts: Vec<AlphaMipLayout>,
}

impl DdsFile {
    /// Parse only the DDS headers, ignoring pixel data.
    /// Works for any format, even unsupported ones.
    pub fn headers_only(data: &[u8]) -> Result<Self, DdsError> {
        let mut reader = SpanReader::new(data);
        let magic = reader.read_bytes(4)?;
        if magic != DDS_MAGIC {
            return Err(DdsError::InvalidMagic);
        }
        let header = *reader.read_type::<DdsHeader>()?;
        let dxt10_header = if header.pixel_format.four_cc == *b"DX10" {
            Some(*reader.read_type::<DdsHeaderDxt10>()?)
        } else {
            None
        };
        Ok(Self {
            header,
            dxt10_header,
            mip_data: Vec::new(),
            alpha_mip_data: Vec::new(),
            alpha_mip_format: None,
            alpha_mip_formats: Vec::new(),
            alpha_mip_layouts: Vec::new(),
        })
    }

    /// Parse a complete (already merged) DDS file from bytes.
    pub fn from_bytes(data: &[u8]) -> Result<Self, DdsError> {
        let mut reader = SpanReader::new(data);

        // Read and validate magic
        let magic = reader.read_bytes(4)?;
        if magic != DDS_MAGIC {
            return Err(DdsError::InvalidMagic);
        }

        // Read main header
        let header = *reader.read_type::<DdsHeader>()?;

        // Read optional DX10 header
        let dxt10_header = if header.pixel_format.four_cc == *b"DX10" {
            Some(*reader.read_type::<DdsHeaderDxt10>()?)
        } else {
            None
        };

        let mip_count = std::cmp::max(1, header.mipmap_count) as usize;

        // Determine number of faces (cubemaps have 6 faces)
        let faces = face_count(&header, dxt10_header.as_ref());

        // Calculate sizes for each mip level (per face)
        let mip_sizes: Vec<usize> = (0..mip_count)
            .map(|level| {
                compute_mip_size(
                    &header.pixel_format,
                    dxt10_header.as_ref(),
                    header.width,
                    header.height,
                    level,
                )
            })
            .collect();

        let remaining = reader.read_bytes(reader.remaining())?;

        let mip_data = if faces == 1 {
            let mut mip_data = Vec::with_capacity(mip_count);
            let mut offset = 0;
            for &size in &mip_sizes {
                if offset + size > remaining.len() {
                    break;
                }
                mip_data.push(remaining[offset..offset + size].to_vec());
                offset += size;
            }
            mip_data
        } else {
            // Unlike the flat case, a short cube body gives no mips at all
            // (see `face_major_cube_mips`); callers report the missing image.
            face_major_cube_mips(remaining, &mip_sizes, faces)
        };

        Ok(Self {
            header,
            dxt10_header,
            mip_data,
            alpha_mip_data: Vec::new(),
            alpha_mip_format: None,
            alpha_mip_formats: Vec::new(),
            alpha_mip_layouts: Vec::new(),
        })
    }

    /// Parse a split CryEngine DDS file and merge sibling chunks.
    ///
    /// `base_data` is the content of the `.dds` file (header + smallest mip data).
    /// `reader` provides access to sibling files (`.1`, `.2`, ..., `.7`, `.a`, `.1a`, etc.).
    pub fn from_split(base_data: &[u8], reader: &dyn ReadSibling) -> Result<Self, DdsError> {
        Self::assemble_split(base_data, reader, None, None, None)
    }

    /// Assemble split mip chains while reading only the numbered siblings in
    /// the selected colour and alpha ranges. The selector receives the final
    /// chain lengths, including the tails. Levels retain their original indices.
    ///
    /// If a retained sibling disagrees with its metadata, retry with the full reader.
    pub fn from_split_selected(
        base_data: &[u8],
        reader: &dyn ReadSibling,
        select: impl FnOnce(usize, usize) -> (Range<usize>, Range<usize>),
    ) -> Result<SelectedDds, DdsError> {
        let colour = NumberedSiblings::probe(reader, "");
        let alpha = NumberedSiblings::probe(reader, "a");
        let alpha_tail = match reader.sibling_len(".a") {
            Some(len) => match reader.read_sibling(".a") {
                Some(bytes) if bytes.len() == len => Some(bytes),
                _ => return Self::from_split(base_data, reader).map(SelectedDds::complete),
            },
            None => None,
        };
        let mut dds =
            Self::assemble_split(base_data, reader, Some(&colour), Some(&alpha), alpha_tail)?;
        let (colour_levels, alpha_levels) = select(dds.mip_count(), dds.alpha_mip_data.len());
        let Some(omitted_colour) = colour.fill(reader, colour_levels, &mut dds.mip_data) else {
            return Self::from_split(base_data, reader).map(SelectedDds::complete);
        };
        let Some(omitted_alpha) = alpha.fill(reader, alpha_levels, &mut dds.alpha_mip_data) else {
            return Self::from_split(base_data, reader).map(SelectedDds::complete);
        };
        Ok(SelectedDds::new(dds, omitted_colour, omitted_alpha))
    }

    fn assemble_split(
        base_data: &[u8],
        reader: &dyn ReadSibling,
        indexed_colour: Option<&NumberedSiblings>,
        indexed_alpha: Option<&NumberedSiblings>,
        alpha_tail: Option<Vec<u8>>,
    ) -> Result<Self, DdsError> {
        let mut r = SpanReader::new(base_data);

        // Read and validate magic
        let magic = r.read_bytes(4)?;
        if magic != DDS_MAGIC {
            return Err(DdsError::InvalidMagic);
        }

        // Read main header
        let header = *r.read_type::<DdsHeader>()?;

        // Read optional DX10 header
        let dxt10_header = if header.pixel_format.four_cc == *b"DX10" {
            Some(*r.read_type::<DdsHeaderDxt10>()?)
        } else {
            None
        };

        let mip_count = std::cmp::max(1, header.mipmap_count) as usize;

        // Remaining bytes in the base file are the smallest mip level(s)
        let small_mip_bytes = r.read_bytes(r.remaining())?;

        // Calculate sizes for each mip level
        let mip_sizes: Vec<usize> = (0..mip_count)
            .map(|level| {
                compute_mip_size(
                    &header.pixel_format,
                    dxt10_header.as_ref(),
                    header.width,
                    header.height,
                    level,
                )
            })
            .collect();

        let mut mip_data = NumberedSiblings::initial_mips(reader, "", indexed_colour);

        // The highest-numbered readable colour file is mip 0.
        let largest_len = match indexed_colour {
            Some(index) => index.largest_len(),
            None => mip_data.first().map(Vec::len),
        };
        let faces = if let Some(len) = largest_len {
            let largest_mip_size = mip_sizes[0];
            if largest_mip_size > 0 && len.is_multiple_of(largest_mip_size) {
                len / largest_mip_size
            } else {
                1
            }
        } else {
            face_count(&header, dxt10_header.as_ref())
        };

        // Append the base file mips after the numbered siblings.
        let num_sibling_mips = mip_data.len();

        if faces > 1 && mip_data.is_empty() {
            // Not split at all: a whole merged cube, face-major like any DDS.
            mip_data = face_major_cube_mips(small_mip_bytes, &mip_sizes, faces);
        } else if faces <= 1 {
            // Flat texture: each mip has one face.
            let mut offset = 0;
            for &size in mip_sizes.iter().skip(num_sibling_mips) {
                if offset + size > small_mip_bytes.len() {
                    break;
                }
                mip_data.push(small_mip_bytes[offset..offset + size].to_vec());
                offset += size;
            }
        } else {
            // Cubemap: each mip holds data for all faces.
            let mut offset = 0;
            for &per_face_size in mip_sizes.iter().skip(num_sibling_mips) {
                let total_size = per_face_size * faces;
                if offset + total_size > small_mip_bytes.len() {
                    // Try without face multiplier as fallback
                    if offset + per_face_size <= small_mip_bytes.len() {
                        mip_data.push(small_mip_bytes[offset..offset + per_face_size].to_vec());
                        offset += per_face_size;
                    } else {
                        break;
                    }
                } else {
                    mip_data.push(small_mip_bytes[offset..offset + total_size].to_vec());
                    offset += total_size;
                }
            }
        }

        let mut alpha_mip_data = NumberedSiblings::initial_mips(reader, "a", indexed_alpha);
        let mut alpha_mip_formats = vec![None; alpha_mip_data.len()];
        let mut alpha_mip_layouts = vec![AlphaMipLayout::NumberedSibling; alpha_mip_data.len()];
        let mut alpha_mip_format = None;
        let alpha_tail = if indexed_alpha.is_some() {
            alpha_tail
        } else {
            reader.read_sibling(".a")
        };
        if let Some(data) = alpha_tail {
            let numbered_alpha_mips = alpha_mip_data.len();
            let tail_mips = parse_alpha_tail_mips(
                &data,
                numbered_alpha_mips,
                mip_count,
                header.width,
                header.height,
            );
            if tail_mips.mips.is_empty() {
                let raw_tail_mips = parse_raw_alpha_tail_mips(
                    &data,
                    numbered_alpha_mips,
                    mip_count,
                    header.width,
                    header.height,
                );
                if raw_tail_mips.mips.is_empty() {
                    alpha_mip_data.push(data);
                    alpha_mip_formats.push(None);
                    alpha_mip_layouts.push(AlphaMipLayout::RawSinglePayload);
                } else {
                    alpha_mip_format = raw_tail_mips.format;
                    alpha_mip_formats.extend(std::iter::repeat_n(
                        raw_tail_mips.format,
                        raw_tail_mips.mips.len(),
                    ));
                    alpha_mip_layouts.extend(std::iter::repeat_n(
                        AlphaMipLayout::RawTailSplit,
                        raw_tail_mips.mips.len(),
                    ));
                    alpha_mip_data.extend(raw_tail_mips.mips);
                }
            } else {
                alpha_mip_format = tail_mips.format;
                alpha_mip_formats
                    .extend(std::iter::repeat_n(tail_mips.format, tail_mips.mips.len()));
                alpha_mip_layouts.extend(std::iter::repeat_n(
                    AlphaMipLayout::HeaderedTail,
                    tail_mips.mips.len(),
                ));
                alpha_mip_data.extend(tail_mips.mips);
            }
        }

        Ok(Self {
            header,
            dxt10_header,
            mip_data,
            alpha_mip_data,
            alpha_mip_format,
            alpha_mip_formats,
            alpha_mip_layouts,
        })
    }

    /// Serialize back to a complete DDS file (magic + header + optional DX10 + mip data).
    pub fn to_dds(&self) -> Vec<u8> {
        let total_mip_bytes: usize = self.mip_data.iter().map(|m| m.len()).sum();
        let header_bytes = 4 + 124 + if self.dxt10_header.is_some() { 20 } else { 0 };
        let mut out = Vec::with_capacity(header_bytes + total_mip_bytes);

        out.extend_from_slice(&DDS_MAGIC);
        out.extend_from_slice(zerocopy::IntoBytes::as_bytes(&self.header));
        if let Some(ref dx10) = self.dxt10_header {
            out.extend_from_slice(zerocopy::IntoBytes::as_bytes(dx10));
        }

        let faces = face_count(&self.header, self.dxt10_header.as_ref());
        if faces > 1 {
            // A cube file is face-major: each face's whole mip chain in turn.
            // `mip_data[m]` holds the faces of mip `m` back to back.
            for face in 0..faces {
                for mip in &self.mip_data {
                    let per_face = mip.len() / faces;
                    out.extend_from_slice(&mip[face * per_face..(face + 1) * per_face]);
                }
            }
        } else {
            for mip in &self.mip_data {
                out.extend_from_slice(mip);
            }
        }

        out
    }

    /// Decode a specific mip level to RGBA8 pixels.
    ///
    /// Returns a `Vec<u8>` with 4 bytes per pixel (R, G, B, A).
    pub fn decode_rgba(&self, mip_level: usize) -> Result<Vec<u8>, DdsError> {
        if mip_level >= self.mip_data.len() {
            return Err(DdsError::MipOutOfRange {
                level: mip_level,
                max: self.mip_data.len().saturating_sub(1),
            });
        }

        let (w, h) = self.dimensions(mip_level);
        self.decode_pixels(&self.mip_data[mip_level], w, h)
    }

    /// The bytes of one picture at a mip level.
    pub(crate) fn mip_size(&self, mip_level: usize) -> usize {
        let header = &self.header;
        compute_mip_size(&header.pixel_format, self.dxt10_header.as_ref(), header.width, header.height, mip_level)
    }

    /// `data` in the format of the file, as RGBA8 pixels of a picture of `w` by `h`.
    pub(crate) fn decode_pixels(&self, data: &[u8], w: u32, h: u32) -> Result<Vec<u8>, DdsError> {
        let pf = &self.header.pixel_format;

        // Uncompressed: FourCC is zero and rgb_bit_count is set
        if pf.four_cc == [0; 4] && self.dxt10_header.is_none() && pf.rgb_bit_count > 0 {
            return decode_uncompressed(data, w, h, pf);
        }

        // DX10 header with an uncompressed DXGI format (e.g. R8_UNORM)
        if let Some(ref dx10) = self.dxt10_header {
            if let Some(rgba) = decode_dxgi_uncompressed(data, w, h, dx10.dxgi_format)? {
                return Ok(rgba);
            }
        }

        let format = resolve_format(pf, self.dxt10_header.as_ref())?;
        let is_snorm = matches!(format, DxgiFormat::BC4Snorm | DxgiFormat::BC5Snorm);
        let block_format = dxgi_to_block_format(format)?;

        decode_block_compressed(data, w, h, block_format, is_snorm)
    }

    /// Resolve the encoding used by an alpha/smoothness mip.
    ///
    /// Headered alpha tails declare this explicitly. Raw sibling payloads do not,
    /// so use the payload size when it unambiguously identifies an R8 mip and
    /// otherwise keep CryEngine's BC4 default.
    pub fn alpha_mip_format_for_mip(&self, mip_level: usize) -> Option<AlphaMipFormat> {
        if mip_level >= self.alpha_mip_data.len() {
            return None;
        }
        if mip_level < self.alpha_mip_formats.len() {
            if let Some(format) = self.alpha_mip_formats[mip_level] {
                return Some(format);
            }
        } else if let Some(format) = self.alpha_mip_format {
            return Some(format);
        }
        let (w, h) = self.dimensions(mip_level);
        infer_alpha_mip_format_from_payload(&self.alpha_mip_data[mip_level], w, h)
            .or(Some(AlphaMipFormat::Bc4Unorm))
    }

    /// Return how a specific alpha/smoothness mip was sourced from split DDS siblings.
    pub fn alpha_mip_layout_for_mip(&self, mip_level: usize) -> Option<AlphaMipLayout> {
        self.alpha_mip_layouts.get(mip_level).copied()
    }

    /// Decode an alpha sibling mip to a single-channel grayscale buffer.
    ///
    /// Alpha mips are stored in separate `.7a`, `.6a`, ..., `.a` sibling files
    /// and contain per-pixel smoothness data (EFTT_SMOOTHNESS) as BC4 or raw R8.
    /// Returns a `Vec<u8>` with 1 byte per pixel (smoothness value).
    pub fn decode_alpha_mip(&self, mip_level: usize) -> Result<Vec<u8>, DdsError> {
        if mip_level >= self.alpha_mip_data.len() {
            return Err(DdsError::MipOutOfRange {
                level: mip_level,
                max: self.alpha_mip_data.len().saturating_sub(1),
            });
        }
        let (w, h) = self.dimensions(mip_level);
        let data = &self.alpha_mip_data[mip_level];
        match self
            .alpha_mip_format_for_mip(mip_level)
            .unwrap_or(AlphaMipFormat::Bc4Unorm)
        {
            AlphaMipFormat::Bc4Unorm | AlphaMipFormat::Bc4Snorm => {
                let is_snorm =
                    self.alpha_mip_format_for_mip(mip_level) == Some(AlphaMipFormat::Bc4Snorm);
                let rgba = crate::decode::decode_block_compressed(
                    data,
                    w,
                    h,
                    crate::decode::BlockFormat::BC4,
                    is_snorm,
                )?;
                Ok(rgba.iter().step_by(4).copied().collect())
            }
            AlphaMipFormat::R8Unorm => decode_r8_alpha_mip(data, w, h),
        }
    }

    /// The two channels of an unsigned BC5 mip as floats from 0 to 1, 2 per pixel, with no
    /// rounding to 8 bits. Returns `None` when the texture has another format.
    pub fn decode_bc5_to_float_rg(&self, mip_level: usize) -> Result<Option<Vec<f32>>, DdsError> {
        self.decode_bc5_floats(mip_level, DxgiFormat::BC5Unorm)
    }

    /// The same for a signed BC5 mip, such as a normal map: floats from -1 to 1.
    pub fn decode_signed_bc5_to_float_rg(&self, mip_level: usize) -> Result<Option<Vec<f32>>, DdsError> {
        self.decode_bc5_floats(mip_level, DxgiFormat::BC5Snorm)
    }

    /// The channel of an unsigned BC4 mip as floats from 0 to 1, 1 per pixel, with no rounding to 8 bits. Returns
    /// `None` when the texture has another format.
    pub fn decode_bc4_to_float(&self, mip_level: usize) -> Result<Option<Vec<f32>>, DdsError> {
        let mip = self.block_mip(mip_level, DxgiFormat::BC4Unorm)?;
        Ok(mip.map(|(data, w, h)| crate::decode::decode_bc4_to_float(data, w, h)))
    }

    fn decode_bc5_floats(&self, mip_level: usize, wanted: DxgiFormat) -> Result<Option<Vec<f32>>, DdsError> {
        let mip = self.block_mip(mip_level, wanted)?;
        Ok(mip.map(|(data, w, h)| crate::decode::decode_bc5_to_float_rg(data, w, h, wanted == DxgiFormat::BC5Snorm)))
    }

    /// The bytes, the width and the height of a mip that has all its blocks, or `None` when the texture is not `wanted`.
    fn block_mip(&self, mip_level: usize, wanted: DxgiFormat) -> Result<Option<(&[u8], u32, u32)>, DdsError> {
        if !resolve_format(&self.header.pixel_format, self.dxt10_header.as_ref()).is_ok_and(|format| format == wanted) {
            return Ok(None);
        }
        let data = self.mip_data.get(mip_level).ok_or(DdsError::MipOutOfRange {
            level: mip_level,
            max: self.mip_data.len().saturating_sub(1),
        })?;
        let (w, h) = self.dimensions(mip_level);
        let expected = w.div_ceil(4) as usize * h.div_ceil(4) as usize * wanted.block_size();
        if data.len() < expected {
            return Err(DdsError::UnsupportedFormat(format!(
                "{wanted:?} mip {mip_level} has {} bytes; {w}x{h} needs {expected}",
                data.len()
            )));
        }
        Ok(Some((data, w, h)))
    }

    /// Decode a BC6H gobo (projector texture) to float RGB preserving HDR values.
    ///
    /// This is specifically for exporting gobos to EXR format for Blender.
    /// Unlike `decode_rgba`, this does NOT tone-map or clamp values,
    /// so floating-point values >1.0 (common in HDR gobos) are preserved.
    ///
    /// Returns `None` if the DDS is not a BC6H format.
    /// Returns `Some((width, height, rgb_floats))` where rgb_floats is in row-major order
    /// with 3 floats per pixel (R, G, B).
    pub fn decode_bc6h_to_float_rgb(
        &self,
        mip_level: usize,
    ) -> Result<Option<(u32, u32, Vec<f32>)>, DdsError> {
        if mip_level >= self.mip_data.len() {
            return Err(DdsError::MipOutOfRange {
                level: mip_level,
                max: self.mip_data.len().saturating_sub(1),
            });
        }

        let pf = &self.header.pixel_format;
        let (w, h) = self.dimensions(mip_level);
        let data = &self.mip_data[mip_level];

        // Check if this is a BC6H format (requires DX10 header)
        let format = match resolve_format(pf, self.dxt10_header.as_ref()) {
            Ok(fmt) => fmt,
            Err(_) => return Ok(None), // Not a recognized format, return None
        };

        // Only handle BC6H; all other formats return None
        if !matches!(format, DxgiFormat::BC6hUf16) {
            return Ok(None);
        }

        // Decode BC6H to float RGB
        let float_rgb = crate::decode::decode_bc6h_to_float_rgb(data, w, h)?;
        Ok(Some((w, h, float_rgb)))
    }

    /// Decode one mip of a BC6H cubemap to float RGB with the six faces stacked
    /// top to bottom in DDS face order (+X, -X, +Y, -Y, +Z, -Z), each face in
    /// its stored row order. Returns `(face_size, rgb)`; `None` when the texture
    /// is not a six-face BC6H cube.
    pub fn decode_bc6h_cube_faces(
        &self,
        mip_level: usize,
    ) -> Result<Option<(u32, Vec<f32>)>, DdsError> {
        if face_count(&self.header, self.dxt10_header.as_ref()) != 6 {
            return Ok(None);
        }
        if !matches!(
            resolve_format(&self.header.pixel_format, self.dxt10_header.as_ref()),
            Ok(DxgiFormat::BC6hUf16)
        ) {
            return Ok(None);
        }
        let data = self.mip_data.get(mip_level).ok_or(DdsError::MipOutOfRange {
            level: mip_level,
            max: self.mip_data.len().saturating_sub(1),
        })?;
        let (w, h) = self.dimensions(mip_level);
        let face_bytes = data.len() / 6;
        let mut rgb = Vec::with_capacity(w as usize * h as usize * 3 * 6);
        for face in data.chunks_exact(face_bytes) {
            rgb.extend(crate::decode::decode_bc6h_to_float_rgb(face, w, h)?);
        }
        Ok(Some((w, rgb)))
    }

    /// Check if this DDS has alpha/smoothness mip data.
    pub fn has_alpha_mips(&self) -> bool {
        !self.alpha_mip_data.is_empty()
    }

    /// Save a specific mip level as a PNG file.
    pub fn save_png(&self, path: &Path, mip_level: usize) -> Result<(), DdsError> {
        let rgba = self.decode_rgba(mip_level)?;
        let (w, h) = self.dimensions(mip_level);

        let img = image::RgbaImage::from_raw(w, h, rgba)
            .ok_or_else(|| DdsError::Image("failed to create image from raw pixels".to_string()))?;

        img.save(path).map_err(|e| DdsError::Image(e.to_string()))?;

        Ok(())
    }

    /// Get the dimensions (width, height) of a specific mip level.
    pub fn dimensions(&self, mip_level: usize) -> (u32, u32) {
        let w = std::cmp::max(1, self.header.width >> mip_level);
        let h = std::cmp::max(1, self.header.height >> mip_level);
        (w, h)
    }

    /// Whether the color channels are stored sRGB-encoded, i.e. the engine
    /// creates the texture with an sRGB format and the sampler decodes it.
    ///
    /// The resource compiler decides this per texture, not per slot: bright
    /// textures are converted to linear before compression and carry no flag
    /// (their header average brightness equals the mean of the stored values),
    /// the others keep sRGB values and are flagged (their header average is the
    /// mean of the linearized values). A `_diff`, `_spec` or `_blend` texture
    /// can be either, so consumers must not derive the encoding from the slot.
    pub fn is_srgb(&self) -> bool {
        if let Some(dx10) = &self.dxt10_header {
            let format = { dx10.dxgi_format };
            if DXGI_SRGB_FORMATS.contains(&format) {
                return true;
            }
        }
        let image_flags = { self.header.reserved1 }[CRY_IMAGE_FLAGS_INDEX];
        let marker = { self.header.reserved2 }[CRY_MARKER_INDEX];
        marker == CRY_MARKER && image_flags & CRY_IMAGE_FLAG_SRGB_READ != 0
    }

    /// The file stores red only (R8, BC4, or an uncompressed format with no
    /// other mask). A sampler gives 0 for its green and blue, but
    /// [`Self::decode_rgba`] repeats the red in them.
    pub fn is_one_channel(&self) -> bool {
        let pf = &self.header.pixel_format;
        match &self.dxt10_header {
            Some(dx10) if { dx10.dxgi_format } == DXGI_R8_UNORM => true,
            None if { pf.four_cc } == [0; 4] => {
                let [red, others] = [pf.r_bit_mask, pf.g_bit_mask | pf.b_bit_mask | pf.a_bit_mask];
                red != 0 && others == 0
            }
            dx10 => matches!(resolve_format(pf, dx10.as_ref()), Ok(DxgiFormat::BC4Unorm | DxgiFormat::BC4Snorm)),
        }
    }

    /// The average brightness that the resource compiler wrote in the
    /// CryEngine header (`fAvgBrightness`), or `None` for a file without the
    /// `'CRYF'` marker or with a value that is not a finite number. The
    /// engine bakes it into the specular of a layer that has a spec map
    /// (WOR-2129).
    pub fn average_brightness(&self) -> Option<f32> {
        let marker = { self.header.reserved2 }[CRY_MARKER_INDEX];
        let value = f32::from_bits({ self.header.reserved1 }[CRY_AVG_BRIGHTNESS_INDEX]);
        (marker == CRY_MARKER && value.is_finite()).then_some(value)
    }

    /// Number of mip levels present.
    pub fn mip_count(&self) -> usize {
        self.mip_data.len()
    }

    /// Returns `true` if this is a cubemap texture.
    pub fn is_cubemap(&self) -> bool {
        // Check DX10 misc_flag bit 2 (D3D11_RESOURCE_MISC_TEXTURECUBE = 0x4)
        if let Some(ref dx10) = self.dxt10_header
            && dx10.misc_flag & 0x4 != 0
        {
            return true;
        }
        // Check cubemap_flags in base header (DDSCAPS2_CUBEMAP = 0x200)
        self.header.cubemap_flags & 0x200 != 0
    }
}

/// Calculate the byte size for a single mip level.
/// Works for both block-compressed and uncompressed formats.
fn compute_mip_size(
    pf: &DdsPixelFormat,
    dxt10: Option<&DdsHeaderDxt10>,
    width: u32,
    height: u32,
    mip_level: usize,
) -> usize {
    let w = std::cmp::max(1, width >> mip_level);
    let h = std::cmp::max(1, height >> mip_level);

    // BC2 has no decoder enum variant, but its DX10 mip layout is still exact.
    if dxt10.is_some_and(|dx| matches!(dx.dxgi_format, 74 | 75)) {
        return (w.div_ceil(4) as usize) * (h.div_ceil(4) as usize) * 16;
    }

    // Try block-compressed first
    if let Ok(format) = resolve_format(pf, dxt10) {
        let block_size = format.block_size();
        let blocks_w = w.div_ceil(4) as usize;
        let blocks_h = h.div_ceil(4) as usize;
        return blocks_w * blocks_h * block_size;
    }

    // DX10 uncompressed formats — bytes per pixel from DXGI format
    if let Some(dx10) = dxt10 {
        if let Some(bpp) = dxgi_uncompressed_bpp(dx10.dxgi_format) {
            return (w as usize) * (h as usize) * bpp;
        }
    }

    // Legacy half-float RGBA (FourCC 113): the header need not set rgb_bit_count.
    if dxt10.is_none() && u32::from_le_bytes(pf.four_cc) == crate::float::D3DFMT_A16B16G16R16F {
        return (w as usize) * (h as usize) * crate::float::BYTES_PER_PIXEL;
    }

    // Legacy uncompressed: use rgb_bit_count
    let bpp = { pf.rgb_bit_count } as usize;
    let byte_pp = if bpp > 0 { bpp / 8 } else { 4 }; // default to 32-bit
    (w as usize) * (h as usize) * byte_pp
}

/// Split a merged cube body, stored face-major (each face's whole mip chain in
/// turn, the D3D layout), into per-mip buffers with the faces of that mip
/// concatenated in face order, the layout `DdsFile::mip_data` uses.
///
/// A body shorter than `faces` whole chains yields no mips at all: a cube
/// with a missing face cannot be cut into whole mips.
fn face_major_cube_mips(body: &[u8], mip_sizes: &[usize], faces: usize) -> Vec<Vec<u8>> {
    let chain: usize = mip_sizes.iter().sum();
    if chain == 0 || body.len() / chain < faces {
        return Vec::new();
    }
    let mut start = 0;
    mip_sizes
        .iter()
        .map(|&size| {
            let mut level_data = Vec::with_capacity(size * faces);
            for face in 0..faces {
                let at = face * chain + start;
                level_data.extend_from_slice(&body[at..at + size]);
            }
            start += size;
            level_data
        })
        .collect()
}

/// Determine number of faces (1 for regular textures, 6 for cubemaps).
fn face_count(header: &DdsHeader, dxt10: Option<&DdsHeaderDxt10>) -> usize {
    if let Some(dx10) = dxt10
        && dx10.misc_flag & 0x4 != 0
    {
        return 6;
    }
    // DDSCAPS2_CUBEMAP = 0x200
    if header.cubemap_flags & 0x200 != 0 {
        // Count set face bits
        let mut faces = 0;
        for bit in [0x400, 0x800, 0x1000, 0x2000, 0x4000, 0x8000] {
            if header.cubemap_flags & bit != 0 {
                faces += 1;
            }
        }
        if faces == 0 { 6 } else { faces }
    } else {
        1
    }
}

/// Resolve the DXGI format from the DDS headers.
pub fn resolve_format(
    pf: &DdsPixelFormat,
    dxt10: Option<&DdsHeaderDxt10>,
) -> Result<DxgiFormat, DdsError> {
    if let Some(dx10) = dxt10 {
        let dxgi_fmt = { dx10.dxgi_format };
        DxgiFormat::from_dxgi(dxgi_fmt)
            .ok_or_else(|| DdsError::UnsupportedFormat(format!("DXGI format {dxgi_fmt}")))
    } else {
        let four_cc = { pf.four_cc };
        DxgiFormat::from_four_cc(&four_cc).ok_or_else(|| {
            let cc = String::from_utf8_lossy(&four_cc);
            let flags = { pf.flags };
            let bpp = { pf.rgb_bit_count };
            let rm = { pf.r_bit_mask };
            let gm = { pf.g_bit_mask };
            let bm = { pf.b_bit_mask };
            let am = { pf.a_bit_mask };
            DdsError::UnsupportedFormat(format!(
                "FourCC '{cc}' (flags=0x{flags:08X}, bpp={bpp}, rmask=0x{rm:08X}, gmask=0x{gm:08X}, bmask=0x{bm:08X}, amask=0x{am:08X})"
            ))
        })
    }
}

/// Map a DxgiFormat to the decode module's BlockFormat.
fn dxgi_to_block_format(format: DxgiFormat) -> Result<BlockFormat, DdsError> {
    match format {
        DxgiFormat::BC1Unorm | DxgiFormat::BC1UnormSrgb => Ok(BlockFormat::BC1),
        DxgiFormat::BC3Unorm | DxgiFormat::BC3UnormSrgb => Ok(BlockFormat::BC3),
        DxgiFormat::BC4Unorm | DxgiFormat::BC4Snorm => Ok(BlockFormat::BC4),
        DxgiFormat::BC5Unorm | DxgiFormat::BC5Snorm => Ok(BlockFormat::BC5),
        DxgiFormat::BC6hUf16 => Ok(BlockFormat::BC6H),
        DxgiFormat::BC7Unorm | DxgiFormat::BC7UnormSrgb => Ok(BlockFormat::BC7),
    }
}

/// Decode uncompressed pixel data using the DDS pixel format bit masks.
fn decode_uncompressed(
    data: &[u8],
    width: u32,
    height: u32,
    pf: &DdsPixelFormat,
) -> Result<Vec<u8>, DdsError> {
    let bpp = pf.rgb_bit_count as usize;
    let byte_pp = bpp / 8;
    if byte_pp == 0 || bpp % 8 != 0 {
        return Err(DdsError::UnsupportedFormat(format!(
            "uncompressed {bpp}-bit (non-byte-aligned)"
        )));
    }

    let pixel_count = (width as usize) * (height as usize);
    let expected = pixel_count * byte_pp;
    if data.len() < expected {
        return Err(DdsError::Decode(format!(
            "uncompressed data too short: need {expected}, have {}",
            data.len()
        )));
    }

    let r_shift = pf.r_bit_mask.trailing_zeros();
    let g_shift = pf.g_bit_mask.trailing_zeros();
    let b_shift = pf.b_bit_mask.trailing_zeros();
    let has_alpha = pf.a_bit_mask != 0;
    let a_shift = pf.a_bit_mask.trailing_zeros();

    let mut out = vec![255u8; pixel_count * 4];

    for i in 0..pixel_count {
        let off = i * byte_pp;
        let mut raw = 0u32;
        for b in 0..byte_pp {
            raw |= (data[off + b] as u32) << (b * 8);
        }

        // A channel with no mask (a luminance or an alpha-only image) has
        // a shift of 32. It takes the low byte: the one channel of the image
        // shows in each colour channel. This is what a release build did
        // before (its shift wraps to 0); a debug build stopped here.
        let channel = |shift: u32| (raw.checked_shr(shift).unwrap_or(raw) & 0xFF) as u8;
        out[i * 4] = channel(r_shift);
        out[i * 4 + 1] = channel(g_shift);
        out[i * 4 + 2] = channel(b_shift);
        if has_alpha {
            out[i * 4 + 3] = channel(a_shift);
        }
    }

    Ok(out)
}

/// Decode uncompressed pixel data identified by a DXGI format value in a DX10 header.
///
/// Returns `Ok(Some(rgba))` if the format is a known uncompressed type,
/// `Ok(None)` if the format is not uncompressed (caller should try block-compressed),
/// or `Err` if the data is invalid for the format.
fn decode_dxgi_uncompressed(
    data: &[u8],
    width: u32,
    height: u32,
    dxgi_format: u32,
) -> Result<Option<Vec<u8>>, DdsError> {
    let pixel_count = (width as usize) * (height as usize);
    match dxgi_format {
        // DXGI_FORMAT_R8_UNORM (61) — single-channel 8-bit grayscale
        61 => {
            if data.len() < pixel_count {
                return Err(DdsError::Decode(format!(
                    "R8_UNORM data too short: need {pixel_count}, have {}",
                    data.len()
                )));
            }
            let mut out = vec![255u8; pixel_count * 4];
            for i in 0..pixel_count {
                let v = data[i];
                out[i * 4] = v;
                out[i * 4 + 1] = v;
                out[i * 4 + 2] = v;
                // alpha stays 255
            }
            Ok(Some(out))
        }
        // DXGI_FORMAT_R8G8_UNORM (49) — two-channel 8-bit
        49 => {
            let expected = pixel_count * 2;
            if data.len() < expected {
                return Err(DdsError::Decode(format!(
                    "R8G8_UNORM data too short: need {expected}, have {}",
                    data.len()
                )));
            }
            let mut out = vec![255u8; pixel_count * 4];
            for i in 0..pixel_count {
                out[i * 4] = data[i * 2];
                out[i * 4 + 1] = data[i * 2 + 1];
                out[i * 4 + 2] = 0;
                // alpha stays 255
            }
            Ok(Some(out))
        }
        // DXGI_FORMAT_R8G8B8A8_UNORM (28) / R8G8B8A8_UNORM_SRGB (29)
        28 | 29 => {
            let expected = pixel_count * 4;
            if data.len() < expected {
                return Err(DdsError::Decode(format!(
                    "R8G8B8A8_UNORM data too short: need {expected}, have {}",
                    data.len()
                )));
            }
            Ok(Some(data[..expected].to_vec()))
        }
        // DXGI_FORMAT_B8G8R8A8_UNORM (87) / B8G8R8A8_UNORM_SRGB (91)
        87 | 91 => {
            let expected = pixel_count * 4;
            if data.len() < expected {
                return Err(DdsError::Decode(format!(
                    "B8G8R8A8_UNORM data too short: need {expected}, have {}",
                    data.len()
                )));
            }
            let mut out = Vec::with_capacity(expected);
            for i in 0..pixel_count {
                let off = i * 4;
                out.push(data[off + 2]); // R
                out.push(data[off + 1]); // G
                out.push(data[off]); // B
                out.push(data[off + 3]); // A
            }
            Ok(Some(out))
        }
        _ => Ok(None),
    }
}

/// `DXGI_FORMAT_R8_UNORM`, which [`DxgiFormat`] (the block formats) does not have.
const DXGI_R8_UNORM: u32 = 61;

/// Bytes per pixel for known uncompressed DXGI formats.
/// Returns `None` for block-compressed or unknown formats.
fn dxgi_uncompressed_bpp(dxgi_format: u32) -> Option<usize> {
    match dxgi_format {
        61 => Some(1),      // R8_UNORM
        49 => Some(2),      // R8G8_UNORM
        28 | 29 => Some(4), // R8G8B8A8_UNORM / SRGB
        87 | 91 => Some(4), // B8G8R8A8_UNORM / SRGB
        10 => Some(crate::float::BYTES_PER_PIXEL), // R16G16B16A16_FLOAT
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zerocopy::IntoBytes;

    /// A header-only DDS: `image_flags` in the CryEngine flags word, optionally
    /// the `'CRYF'` marker and a DX10 header with `dxgi_format`.
    fn header_bytes(image_flags: u32, marker: bool, dxgi_format: Option<u32>) -> Vec<u8> {
        let mut reserved1 = [0u32; 11];
        reserved1[CRY_IMAGE_FLAGS_INDEX] = image_flags;
        let mut reserved2 = [0u32; 3];
        if marker {
            reserved2[CRY_MARKER_INDEX] = CRY_MARKER;
        }
        let header = DdsHeader {
            size: 124,
            flags: 0,
            height: 4,
            width: 4,
            pitch_or_linear_size: 0,
            depth: 0,
            mipmap_count: 1,
            reserved1,
            pixel_format: DdsPixelFormat {
                size: 32,
                flags: 4,
                four_cc: if dxgi_format.is_some() {
                    *b"DX10"
                } else {
                    *b"DXT1"
                },
                rgb_bit_count: 0,
                r_bit_mask: 0,
                g_bit_mask: 0,
                b_bit_mask: 0,
                a_bit_mask: 0,
            },
            surface_flags: 0,
            cubemap_flags: 0,
            reserved2,
        };
        let mut bytes = DDS_MAGIC.to_vec();
        bytes.extend_from_slice(header.as_bytes());
        if let Some(dxgi_format) = dxgi_format {
            let dx10 = DdsHeaderDxt10 {
                dxgi_format,
                resource_dimension: 3,
                misc_flag: 0,
                array_size: 1,
                misc_flags2: 0,
            };
            bytes.extend_from_slice(dx10.as_bytes());
        }
        bytes
    }

    /// A merged (non-split) cube DDS stores each face's whole mip chain in turn
    /// (face-major, the D3D layout; the Clipper `*_cm.dds` probes decode
    /// byte-exact against OpenImageIO only that way). `mip_data[m]` must hold the
    /// six faces of mip `m` in face order.
    /// Face/mip marker byte for the cube fixture.
    fn cube_mark(face: u8, mip: u8) -> u8 {
        face * 16 + mip
    }

    /// An 8x8 BC6H cube with two mips, laid out face-major; every byte of a
    /// face's mip is `cube_mark(face, mip)`.
    fn face_major_cube_bytes() -> Vec<u8> {
        let mut bytes = DDS_MAGIC.to_vec();
        let header = DdsHeader {
            size: 124,
            flags: 0,
            height: 8,
            width: 8,
            pitch_or_linear_size: 0,
            depth: 0,
            mipmap_count: 2,
            reserved1: [0; 11],
            pixel_format: DdsPixelFormat {
                size: 32,
                flags: 4,
                four_cc: *b"DX10",
                rgb_bit_count: 0,
                r_bit_mask: 0,
                g_bit_mask: 0,
                b_bit_mask: 0,
                a_bit_mask: 0,
            },
            surface_flags: 0,
            cubemap_flags: 0,
            reserved2: [0; 3],
        };
        bytes.extend_from_slice(header.as_bytes());
        let dx10 = DdsHeaderDxt10 {
            dxgi_format: 95, // BC6H UF16: 16 bytes per 4x4 block
            resource_dimension: 3,
            misc_flag: 0x4,
            array_size: 1,
            misc_flags2: 0,
        };
        bytes.extend_from_slice(dx10.as_bytes());
        // Mip 0 is 8x8 (4 blocks, 64 bytes), mip 1 is 4x4 (1 block, 16 bytes).
        for face in 0..6u8 {
            bytes.extend(std::iter::repeat_n(cube_mark(face, 0), 64));
            bytes.extend(std::iter::repeat_n(cube_mark(face, 1), 16));
        }
        bytes
    }

    /// `mip_data[m]` of the fixture cube must hold the six faces of mip `m`.
    fn assert_cube_mips(dds: &DdsFile) {
        assert_eq!(dds.mip_count(), 2);
        for (mip, size) in [(0u8, 64usize), (1, 16)] {
            let expected: Vec<u8> = (0..6u8)
                .flat_map(|face| std::iter::repeat_n(cube_mark(face, mip), size))
                .collect();
            assert_eq!(dds.mip_data[mip as usize], expected, "mip {mip}");
        }
    }

    #[test]
    fn merged_cube_is_read_face_major() {
        assert_cube_mips(&DdsFile::from_bytes(&face_major_cube_bytes()).unwrap());
    }

    /// `to_dds` writes a cube face-major too, so a written cube reads back the
    /// same (and matches what other DDS tools expect).
    #[test]
    fn cube_survives_to_dds_round_trip() {
        let bytes = face_major_cube_bytes();
        let written = DdsFile::from_bytes(&bytes).unwrap().to_dds();
        assert_eq!(written, bytes);
        assert_cube_mips(&DdsFile::from_bytes(&written).unwrap());
    }

    struct NoSiblings;
    impl ReadSibling for NoSiblings {
        fn read_sibling(&self, _suffix: &str) -> Option<Vec<u8>> {
            None
        }
    }

    /// A cube with no `.1`..`.8` siblings is a whole merged file: `from_split`
    /// must read it face-major, the same as `from_bytes`.
    #[test]
    fn unsplit_cube_through_from_split_is_read_face_major() {
        assert_cube_mips(&DdsFile::from_split(&face_major_cube_bytes(), &NoSiblings).unwrap());
    }

    fn is_srgb(image_flags: u32, marker: bool, dxgi_format: Option<u32>) -> bool {
        DdsFile::headers_only(&header_bytes(image_flags, marker, dxgi_format))
            .unwrap()
            .is_srgb()
    }

    #[test]
    fn the_average_brightness_is_the_float_after_the_cry_image_flags() {
        let with_average = |marker: bool, bits: u32| {
            let mut bytes = header_bytes(0, marker, None);
            // Magic (4) + size, flags, height, width, pitch, depth, mips (7 x 4) + reserved1[2].
            let at = 4 + 7 * 4 + CRY_AVG_BRIGHTNESS_INDEX * 4;
            bytes[at..at + 4].copy_from_slice(&bits.to_le_bytes());
            DdsFile::headers_only(&bytes).unwrap().average_brightness()
        };
        assert_eq!(with_average(true, 0.0293f32.to_bits()), Some(0.0293));
        assert_eq!(with_average(false, 0.0293f32.to_bits()), None, "no CRYF marker");
        assert_eq!(with_average(true, f32::NAN.to_bits()), None);
    }

    #[test]
    fn a_file_with_red_only_is_one_channel() {
        let dxgi = |format| DdsFile::headers_only(&header_bytes(0, true, Some(format))).unwrap().is_one_channel();
        assert!([61, 80, 81].into_iter().all(dxgi), "R8, BC4");
        assert!(![49, 28, 87, 71, 77, 83, 98].into_iter().any(dxgi), "R8G8, RGBA8, BGRA8, BC1, BC3, BC5, BC7");
        let masks = |[r, g, b, a]: [u32; 4]| {
            let mut file = DdsFile::headers_only(&header_bytes(0, true, None)).unwrap();
            let pf = &mut file.header.pixel_format;
            pf.four_cc = [0; 4];
            (pf.r_bit_mask, pf.g_bit_mask, pf.b_bit_mask, pf.a_bit_mask) = (r, g, b, a);
            file.is_one_channel()
        };
        assert!(masks([0xff, 0, 0, 0]));
        assert!(!masks([0xff_0000, 0xff00, 0xff, 0]));
        assert!(!masks([0, 0, 0, 0xff]), "alpha only");
        assert!(!DdsFile::headers_only(&header_bytes(0, true, None)).unwrap().is_one_channel(), "DXT1");
    }

    #[test]
    fn srgb_comes_from_the_cry_image_flag_or_the_dxgi_format() {
        // Split-mip flag only: stored linear (the resource compiler converted it).
        assert!(!is_srgb(0x0020_0000, true, None));
        // EIF_SRGBRead on a legacy FourCC texture.
        assert!(is_srgb(0x0020_0800, true, None));
        // The flag word means nothing without the CryEngine marker.
        assert!(!is_srgb(0x0020_0800, false, None));
        // BC7_UNORM vs BC7_UNORM_SRGB, BC5_SNORM normal maps.
        assert!(!is_srgb(0x0020_0000, true, Some(98)));
        assert!(is_srgb(0, false, Some(99)));
        assert!(!is_srgb(0x0020_0400, true, Some(84)));
    }

    /// An image with one 8-bit channel has no mask for the others. A shift by
    /// the 32 "trailing zeros" of an empty mask stopped a debug build.
    #[test]
    fn an_uncompressed_image_with_one_channel_decodes() {
        let pf = |a_bit_mask, r_bit_mask| DdsPixelFormat {
            size: 32,
            flags: 0,
            four_cc: [0; 4],
            rgb_bit_count: 8,
            r_bit_mask,
            g_bit_mask: 0,
            b_bit_mask: 0,
            a_bit_mask,
        };
        // Alpha only: the byte is the alpha, and (as before, in a release
        // build) the colour channels show the same byte.
        let alpha = decode_uncompressed(&[10, 200], 2, 1, &pf(0xFF, 0)).unwrap();
        assert_eq!(alpha, [10, 10, 10, 10, 200, 200, 200, 200]);
        // Luminance: one colour mask, no alpha.
        let luminance = decode_uncompressed(&[10, 200], 2, 1, &pf(0, 0xFF)).unwrap();
        assert_eq!(luminance, [10, 10, 10, 255, 200, 200, 200, 255]);
    }
}
