//! Parser for IncludedObjects chunks (type 0x0010) found in .soc files.
//!
//! These chunks contain pre-baked geometry references (CGF file paths) with
//! 3×4 f64 transform matrices, plus lossless type-16 projector records.
//! Geometry keeps the legacy recovery scan. Projectors use a separate versioned
//! section walk; uncertain sections carry explicit refusals.

use starbreaker_common::ParseError;
use crate::included_projector::{IncludedProjector, ProjectorRefusal};

#[path = "included_projector_section.rs"]
mod projector_section;

/// A single geometry placement from an IncludedObjects chunk.
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct IncludedObject {
    /// Index into the CGF path list.
    pub cgf_index: u16,
    /// Unknown u16 after the id — might be bone index or flags.
    pub unknown2: u16,
    /// 3×4 column-major transform matrix (f64, truncate to f32 for glTF).
    /// Layout: `[[r00,r10,r20], [r01,r11,r21], [r02,r12,r22], [tx,ty,tz]]`
    pub transform: [[f64; 3]; 4],
    /// Min and max corner of the placed mesh, axis-aligned, in the space of
    /// `transform`. Some containers store all their boxes with one shared shift.
    pub vector1: [f64; 3],
    pub vector2: [f64; 3],
    /// Per-object index into [`IncludedObjects::material_paths`]: the u16 at object
    /// offset +170 of the same trailing block. `None` as for the palette index.
    /// Checked on LIVE by `examples/included_material_census.rs`.
    pub material_index: Option<u16>,
    /// Per-object tint-palette index into [`IncludedObjects::tint_palette_paths`],
    /// decoded from the u16 at object offset +172 (within the `unknown3 == 0`
    /// trailing block). `None` when the object has no trailing block or the index
    /// is `0xFFFF` ("no palette override" — the object keeps its CGF materials).
    pub tint_palette_index: Option<u16>,
}

/// Parsed IncludedObjects chunk data.
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct IncludedObjects {
    /// CGF geometry file paths (e.g., "objects/spaceships/ships/rsi/zeus/interior/...cgf").
    pub cgf_paths: Vec<String>,
    /// Material file paths.
    pub material_paths: Vec<String>,
    /// Tint palette paths.
    pub tint_palette_paths: Vec<String>,
    /// Placed geometry objects with transforms.
    pub objects: Vec<IncludedObject>,
    /// Authored projected decals, in source record order.
    pub projectors: Vec<IncludedProjector>,
    /// Refused records or sections, independent of geometry recovery.
    pub projector_refusals: Vec<ProjectorRefusal>,
}

const CHUNK_STR_LEN: usize = 256;

impl IncludedObjects {
    /// Parse the observed little-endian version-1 IncludedObjects chunk layout.
    /// Callers with chunk headers must check version and byte order first.
    pub fn from_bytes(data: &[u8]) -> Result<Self, ParseError> {
        let mut off = 4; // skip 4-byte padding

        // CGF paths
        let num_cgfs = read_u32(data, &mut off)? as usize;
        if num_cgfs > data.len().saturating_sub(off) / CHUNK_STR_LEN {
            return Err(truncated(off, num_cgfs.saturating_mul(CHUNK_STR_LEN), data.len()));
        }
        let mut cgf_paths = Vec::with_capacity(num_cgfs);
        for _ in 0..num_cgfs {
            cgf_paths.push(read_fixed_string(data, &mut off)?);
        }

        // Material + tint palette counts: two u16 packed in 4 bytes
        let num_materials = read_u16(data, &mut off)? as usize;
        let num_palettes = read_u16(data, &mut off)? as usize;

        let mut material_paths = Vec::with_capacity(num_materials);
        for _ in 0..num_materials {
            material_paths.push(read_fixed_string(data, &mut off)?);
        }

        let mut tint_palette_paths = Vec::with_capacity(num_palettes);
        for _ in 0..num_palettes {
            tint_palette_paths.push(read_fixed_string(data, &mut off)?);
        }

        // Internal render-node serialization version, then a float AABB.
        if off + 28 > data.len() {
            return Err(truncated(off, 28, data.len()));
        }
        let serialization_version = read_u32(data, &mut off)?;
        off += 24;

        // Objects section: byte count, not object count
        let len_objects_bytes = read_u32(data, &mut off)? as usize;
        let objects_end = off.checked_add(len_objects_bytes)
            .filter(|&end| end <= data.len())
            .ok_or_else(|| truncated(off, len_objects_bytes, data.len()))?;
        // Every read below is bounded by the declared section, not the file.
        let data = &data[..objects_end];
        let mut objects = Vec::new();
        let section_start = off;

        while off < objects_end {
            if objects_end - off < 4 {
                break; // legacy cursor ignores an incomplete trailing word
            }
            let obj_type = u32::from_le_bytes(
                data[off..off + 4]
                    .try_into()
                    .map_err(|_| truncated(off, 4, data.len()))?,
            );

            match obj_type {
                0x0000_0001 => {
                    // Legacy minimum-stride extraction; the independent walk uses
                    // complete versioned record sizes.
                    let base_size = 168;
                    if off + base_size > data.len() {
                        break; // a partial recovered tag must not discard prior meshes
                    }

                    // vector1 at +4, vector2 at +28 (each 3×f64 = 24 bytes)
                    let mut vector1 = [0.0f64; 3];
                    let mut vector2 = [0.0f64; 3];
                    for i in 0..3 {
                        vector1[i] = read_f64_at(data, off + 4 + i * 8)?;
                        vector2[i] = read_f64_at(data, off + 28 + i * 8)?;
                    }

                    let id = read_u16_at(data, off + 60)?;
                    let unknown2 = read_u16_at(data, off + 62)?;

                    // 3×4 f64 transform at offset +64 (after type+vectors+unknown+id+unknown2)
                    // Data is row-major: [r00,r01,r02,tx, r10,r11,r12,ty, r20,r21,r22,tz]
                    // We store column-major: transform[col][row]
                    let mat_off = off + 64;
                    let mut transform = [[0.0f64; 3]; 4];
                    for row in 0..3 {
                        for (col, col_data) in transform.iter_mut().enumerate() {
                            let idx = mat_off + (row * 4 + col) * 8;
                            col_data[row] = read_f64_at(data, idx)?;
                        }
                    }

                    let unknown3 = read_u64_at(data, off + 160)?;
                    // Legacy geometry cursor, retained for export compatibility.
                    // This minimum stride plus recovery is NOT projector framing.
                    let actual_size = if unknown3 == 0 {
                        base_size + 16
                    } else {
                        base_size
                    };

                    // Preserve the legacy geometry scan through trailing zero words.
                    let mut end = off + actual_size;
                    while end + 4 <= objects_end {
                        let next_type =
                            u32::from_le_bytes(data[end..end + 4].try_into().expect("bounded geometry scan word"));
                        if next_type == 0 {
                            end += 4;
                        } else {
                            break;
                        }
                    }

                    // Read the unknown1 field at +52 (u64)
                    let unknown1 = read_u64_at(data, off + 52)?;

                    // If unknown3==0, there are 16 extra bytes — read them
                    let extra = if unknown3 == 0 && off + 184 <= data.len() {
                        let e1 = read_u64_at(data, off + 168)?;
                        let e2 = read_u64_at(data, off + 176)?;
                        format!(", extra=[{e1:#x}, {e2:#x}]")
                    } else {
                        String::new()
                    };

                    log::debug!(
                        "IncludedObjects: Type1 at offset {off}, cgf_index={id}, unknown1={unknown1:#x}, unknown2={unknown2:#x}, unknown3={unknown3:#x}{extra}"
                    );

                    // The per-object material and tint-palette indices live in
                    // the trailing block that is only present when
                    // unknown3 == 0: a u16 at object offset +170 and one at
                    // +172. 0xFFFF means "no override".
                    let trailing_index = |at: usize| -> Result<Option<u16>, ParseError> {
                        if unknown3 != 0 || off + 184 > data.len() {
                            return Ok(None);
                        }
                        let raw = read_u16_at(data, off + at)?;
                        Ok((raw != 0xFFFF).then_some(raw))
                    };
                    let material_index = trailing_index(170)?;
                    let tint_palette_index = trailing_index(172)?;

                    objects.push(IncludedObject {
                        cgf_index: id,
                        unknown2,
                        transform,
                        vector1,
                        vector2,
                        material_index,
                        tint_palette_index,
                    });
                    off = end;
                }
                0x0000_0007 => {
                    // Type7: 152 bytes total (4 type + 148 unknown)
                    log::debug!("IncludedObjects: skipping Type7 object at offset {off}");
                    off += 152;
                }
                0x0000_0010 => {
                    let end = off + IncludedProjector::BYTE_LEN;
                    // Match the legacy geometry cursor, without decoding at a
                    // recovered boundary. The independent walk below owns that.
                    off = end;
                }
                _ => off += 4, // legacy geometry recovery only
            }

        }

        let (projectors, projector_refusals) = projector_section::decode(
            data, section_start, serialization_version, &material_paths,
        );

        Ok(IncludedObjects {
            cgf_paths,
            material_paths,
            tint_palette_paths,
            objects,
            projectors,
            projector_refusals,
        })
    }
}

fn read_u32(data: &[u8], off: &mut usize) -> Result<u32, ParseError> {
    let bytes: [u8; 4] = data
        .get(*off..*off + 4)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| truncated(*off, 4, data.len()))?;
    *off += 4;
    Ok(u32::from_le_bytes(bytes))
}

fn read_u16(data: &[u8], off: &mut usize) -> Result<u16, ParseError> {
    let bytes: [u8; 2] = data
        .get(*off..*off + 2)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| truncated(*off, 2, data.len()))?;
    *off += 2;
    Ok(u16::from_le_bytes(bytes))
}

pub(crate) fn read_f64_at(data: &[u8], idx: usize) -> Result<f64, ParseError> {
    let bytes: [u8; 8] = data
        .get(idx..idx + 8)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| truncated(idx, 8, data.len()))?;
    Ok(f64::from_le_bytes(bytes))
}

fn read_u64_at(data: &[u8], idx: usize) -> Result<u64, ParseError> {
    let bytes: [u8; 8] = data
        .get(idx..idx + 8)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| truncated(idx, 8, data.len()))?;
    Ok(u64::from_le_bytes(bytes))
}

pub(crate) fn read_u16_at(data: &[u8], idx: usize) -> Result<u16, ParseError> {
    let bytes: [u8; 2] = data
        .get(idx..idx + 2)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| truncated(idx, 2, data.len()))?;
    Ok(u16::from_le_bytes(bytes))
}

fn read_fixed_string(data: &[u8], off: &mut usize) -> Result<String, ParseError> {
    if *off + CHUNK_STR_LEN > data.len() {
        return Err(truncated(*off, CHUNK_STR_LEN, data.len()));
    }
    let bytes = &data[*off..*off + CHUNK_STR_LEN];
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(CHUNK_STR_LEN);
    *off += CHUNK_STR_LEN;
    Ok(String::from_utf8_lossy(&bytes[..end]).into_owned())
}

fn truncated(offset: usize, need: usize, have: usize) -> ParseError {
    ParseError::Truncated {
        offset,
        need,
        have: have.saturating_sub(offset),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a minimal IncludedObjects chunk with 1 CGF, 0 materials, 0 palettes, 1 Type1 object.
    fn make_test_chunk(unknown3: u64, pal_index: u16) -> Vec<u8> {
        let mut buf = Vec::new();

        // 4 bytes padding
        buf.extend_from_slice(&[0u8; 4]);

        // num_cgfs = 1
        buf.extend_from_slice(&1u32.to_le_bytes());

        // CGF path: "test.cgf" padded to 256 bytes
        let mut path = b"test.cgf".to_vec();
        path.resize(256, 0);
        buf.extend_from_slice(&path);

        // num_materials = 0 (u16), num_palettes = 0 (u16)
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());

        // 28 unknown bytes
        buf.extend_from_slice(&[0u8; 28]);

        // Build a Type1 object
        let mut obj = Vec::new();
        obj.extend_from_slice(&1u32.to_le_bytes()); // object_type = 1
        obj.extend_from_slice(&[0u8; 48]); // vector1 + vector2 (6 × f64)
        obj.extend_from_slice(&[0u8; 8]); // unknown1
        obj.extend_from_slice(&0u16.to_le_bytes()); // id = 0
        obj.extend_from_slice(&0u16.to_le_bytes()); // unknown2

        // 3×4 row-major transform with non-identity rotation + translation:
        // Row 0: [0.0, -1.0, 0.0, 5.0]   (90° rotation around Z)
        // Row 1: [1.0,  0.0, 0.0, 10.0]
        // Row 2: [0.0,  0.0, 1.0, 15.0]
        for &val in &[
            0.0, -1.0, 0.0, 5.0, 1.0, 0.0, 0.0, 10.0, 0.0, 0.0, 1.0, 15.0f64,
        ] {
            obj.extend_from_slice(&val.to_le_bytes());
        }

        obj.extend_from_slice(&unknown3.to_le_bytes());
        if unknown3 == 0 {
            // extra 16 bytes; the per-object tint-palette index is the u16 at +4
            // (object offset +172).
            let mut extra = [0u8; 16];
            extra[4..6].copy_from_slice(&pal_index.to_le_bytes());
            obj.extend_from_slice(&extra);
        }

        // Objects section: byte count
        buf.extend_from_slice(&(obj.len() as u32).to_le_bytes());
        buf.extend_from_slice(&obj);

        buf
    }

    #[test]
    fn parse_single_object_184_byte_variant() {
        let data = make_test_chunk(0, 0xFFFF); // unknown3 == 0 → 184 bytes
        let io = IncludedObjects::from_bytes(&data).unwrap();

        assert_eq!(io.cgf_paths.len(), 1);
        assert_eq!(io.cgf_paths[0], "test.cgf");
        assert_eq!(io.material_paths.len(), 0);
        assert_eq!(io.tint_palette_paths.len(), 0);
        assert_eq!(io.objects.len(), 1);
        assert_eq!(io.objects[0].cgf_index, 0);

        // Verify column-major storage of a 90° Z rotation + translation:
        // Row-major input: [[0,-1,0,5], [1,0,0,10], [0,0,1,15]]
        // Column 0 (first rotation col): [0, 1, 0]
        // Column 3 (translation): [5, 10, 15]
        let t = &io.objects[0].transform;
        assert!(
            (t[0][0] - 0.0).abs() < 1e-10,
            "col0 row0: expected 0, got {}",
            t[0][0]
        );
        assert!(
            (t[0][1] - 1.0).abs() < 1e-10,
            "col0 row1: expected 1, got {}",
            t[0][1]
        );
        assert!(
            (t[0][2] - 0.0).abs() < 1e-10,
            "col0 row2: expected 0, got {}",
            t[0][2]
        );
        assert!(
            (t[1][0] - -1.0).abs() < 1e-10,
            "col1 row0: expected -1, got {}",
            t[1][0]
        );
        assert!((t[3][0] - 5.0).abs() < 1e-10, "tx");
        assert!((t[3][1] - 10.0).abs() < 1e-10, "ty");
        assert!((t[3][2] - 15.0).abs() < 1e-10, "tz");
    }

    #[test]
    fn parse_single_object_168_byte_variant() {
        let data = make_test_chunk(42, 0xFFFF); // unknown3 != 0 → 168 bytes
        let io = IncludedObjects::from_bytes(&data).unwrap();

        assert_eq!(io.objects.len(), 1);
        assert_eq!(io.objects[0].cgf_index, 0);
        // 168-byte variant has no trailing block → no palette index.
        assert_eq!(io.objects[0].tint_palette_index, None);

        let t = &io.objects[0].transform;
        assert!((t[3][0] - 5.0).abs() < 1e-10);
        // Verify rotation is correct too (not just translation)
        assert!(
            (t[0][1] - 1.0).abs() < 1e-10,
            "col0 row1 should be 1.0 for 90° Z rotation"
        );
    }

    #[test]
    fn parse_per_object_tint_palette_index() {
        // The per-object palette index is the u16 at object offset +172.
        let data = make_test_chunk(0, 4);
        let io = IncludedObjects::from_bytes(&data).unwrap();
        assert_eq!(io.objects[0].tint_palette_index, Some(4));
    }

    #[test]
    fn parse_per_object_material_index() {
        // The per-object material index is the u16 at object offset +170.
        let mut data = make_test_chunk(0, 4);
        let object = data.len() - 184;
        for (raw, expected) in [(3u16, Some(3)), (0xFFFF, None)] {
            data[object + 170..object + 172].copy_from_slice(&raw.to_le_bytes());
            let io = IncludedObjects::from_bytes(&data).unwrap();
            assert_eq!(io.objects[0].material_index, expected);
            assert_eq!(io.objects[0].tint_palette_index, Some(4));
        }
    }

    #[test]
    fn tint_palette_index_ffff_means_no_override() {
        let data = make_test_chunk(0, 0xFFFF);
        let io = IncludedObjects::from_bytes(&data).unwrap();
        assert_eq!(io.objects[0].tint_palette_index, None);
    }

    #[test]
    fn parse_empty_chunk() {
        let mut buf = vec![0u8; 4]; // padding
        buf.extend_from_slice(&0u32.to_le_bytes()); // 0 cgfs
        buf.extend_from_slice(&0u16.to_le_bytes()); // 0 materials
        buf.extend_from_slice(&0u16.to_le_bytes()); // 0 palettes
        buf.extend_from_slice(&[0u8; 28]); // unknown
        buf.extend_from_slice(&0u32.to_le_bytes()); // 0 bytes of objects

        let io = IncludedObjects::from_bytes(&buf).unwrap();
        assert!(io.cgf_paths.is_empty());
        assert!(io.objects.is_empty());
    }
}

#[cfg(test)]
#[path = "included_projector_tests.rs"]
pub(crate) mod projector_tests;
