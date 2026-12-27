//! The engine's per-clip header, `IvoAnimInfo` (48 bytes): a loose `.caf`
//! carries one as its own chunk ([`super::chunk_types::ANIM_INFO`]), and a
//! `.dba`'s metadata chunk is a table of them (see [`super::dba`]).
//!
//! - [`AnimInfo::parse`]: one 48-byte record.
//! - [`AnimInfo::additive`] / [`AnimInfo::frames`] / [`AnimInfo::duration`]:
//!   what the record says about its clip.
//! - [`caf_anim_info`]: the record of a `.caf` file, without decoding its
//!   keyframes.
//! - [`AimInfo::from_bytes`]: timing and flags from a loose `.aim` file's
//!   separate 16-byte header.
//!
//! ## Layout (little endian)
//! ```text
//! +0x00 u32      flags        (FLAG_ADDITIVE = bit 0, FLAG_CYCLE = bit 1)
//! +0x04 u16      fps
//! +0x06 u16      number of controllers (bones) of the clip's block
//! +0x08 u32      0x0009_0000 in every file inspected (not decoded)
//! +0x0C u32      0 in every file inspected (not decoded)
//! +0x10 u32      end frame: the last frame index (frames = end + 1)
//! +0x14 f32 x 4  start rotation (xyzw quaternion, CryEngine space)
//! +0x24 f32 x 3  start position (xyz, CryEngine space)
//! ```
//!
//! ## The additive flag (WOR-2076)
//! Bit 0 of `flags` marks an additive clip (one the engine layers on top of
//! a base pose, as a difference). The header has no other candidate: +0x08
//! and +0x0C read the same in every file inspected. Evidence
//! (Data.p4k 4.x, the player clip catalogues of `character clips`), against
//! the animators' `_add` name suffix:
//! - every clip of `male_v7/handsignals.dba` (24) and `female_v2/handsignals.dba`
//!   (27) is `_add` and reads flags 3; the loose idle
//!   `pu_char_customizer/pu_char_custom_idle_m_01.caf` reads 2. All clips of
//!   22 male / 15 female `.dba` files with `_add` clips agree.
//! - male: 1421 of 1480 `_add` clips have bit 0, and 324 of 37 078 other
//!   clips (female: 1283 of 1325, 327 of 19 618). The flagged clips without
//!   the suffix are layered by nature (breathing, idle fidgets, weapon fire
//!   and hit reactions); in `weapons/pistol/locomotion/stand.dba` the suffix
//!   and bit 0 agree on 13 of 14 clips, `lean_right` (3) differing from its
//!   twin `lean_left` (2).
//!
//! So the suffix is a naming habit that bit 0 mostly follows; the code reads
//! the bit, never the name. Bit 1 is set on looping clips (idles, sprints).

use super::chunk_types;
use crate::error::Error;
use starbreaker_chunks::{ChunkFile, IvoChunkFile};

/// Size of one record.
pub const ANIM_INFO_SIZE: usize = 48;
/// `flags` bit: the clip is additive.
pub const FLAG_ADDITIVE: u32 = 1;
/// `flags` bit: the clip loops.
pub const FLAG_CYCLE: u32 = 2;

/// One `IvoAnimInfo` record (see the module docs).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AnimInfo {
    pub flags: u32,
    pub fps: u16,
    pub num_controllers: u16,
    pub end_frame: u32,
    pub start_rotation: [f32; 4],
    pub start_position: [f32; 3],
}

impl AnimInfo {
    /// The record at the start of `data`, or `None` when it is shorter than
    /// [`ANIM_INFO_SIZE`].
    pub fn parse(data: &[u8]) -> Option<Self> {
        let b = data.get(..ANIM_INFO_SIZE)?;
        let u32_at = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
        let f32_at = |o: usize| f32::from_bits(u32_at(o));
        Some(Self {
            flags: u32_at(0x00),
            fps: u16::from_le_bytes([b[4], b[5]]),
            num_controllers: u16::from_le_bytes([b[6], b[7]]),
            end_frame: u32_at(0x10),
            start_rotation: [f32_at(0x14), f32_at(0x18), f32_at(0x1C), f32_at(0x20)],
            start_position: [f32_at(0x24), f32_at(0x28), f32_at(0x2C)],
        })
    }

    /// The data marks the clip additive ([`FLAG_ADDITIVE`]).
    pub fn additive(&self) -> bool {
        self.flags & FLAG_ADDITIVE != 0
    }

    /// Number of frames: the end frame is the last frame's index.
    pub fn frames(&self) -> u32 {
        self.end_frame + 1
    }

    /// Length in seconds (first to last frame), or `None` when the record
    /// has no frame rate.
    pub fn duration(&self) -> Option<f64> {
        (self.fps > 0).then(|| f64::from(self.end_frame) / f64::from(self.fps))
    }
}

/// The `IvoAnimInfo` record of a `.caf` file (its keyframes stay undecoded).
pub fn caf_anim_info(data: &[u8]) -> Result<AnimInfo, Error> {
    let ChunkFile::Ivo(ivo) = ChunkFile::from_bytes(data)? else {
        return Err(Error::UnsupportedFormat);
    };
    let chunk = ivo
        .chunks()
        .iter()
        .find(|c| c.chunk_type == chunk_types::ANIM_INFO)
        .ok_or_else(|| Error::Other("CAF has no IvoAnimInfo chunk".into()))?;
    AnimInfo::parse(ivo.chunk_data(chunk)).ok_or_else(|| Error::Other("CAF IvoAnimInfo chunk is short".into()))
}

/// Loose AIM clips have their own 16-byte header. The last frame is at
/// +0x0C, with no start transform. For example, the female
/// `aimposes/cockpit_mobiglas_aimposes.aim` in LIVE 4.10.2 gives 30 fps
/// and last frame 20, which agrees with its last controller key.
pub(crate) struct AimInfo {
    pub flags: u32,
    pub fps: u16,
    pub frames: u32,
}

impl AimInfo {
    pub(super) fn from_ivo(ivo: &IvoChunkFile<'_>) -> Result<Self, Error> {
        let chunk = ivo
            .chunks()
            .iter()
            .find(|c| c.chunk_type == chunk_types::AIM_INFO)
            .ok_or_else(|| Error::Other("AIM has no animation info chunk".into()))?;
        let bytes = ivo
            .chunk_data(chunk)
            .get(..16)
            .ok_or_else(|| Error::Other("AIM animation info chunk is short".into()))?;
        let fps = u16::from_le_bytes(bytes[4..6].try_into().unwrap());
        let frames = u32::from_le_bytes(bytes[12..16].try_into().unwrap())
            .checked_add(1)
            .ok_or_else(|| Error::Other("AIM end frame is out of range".into()))?;
        Ok(Self {
            flags: u32::from_le_bytes(bytes[..4].try_into().unwrap()),
            fps: if fps == 0 { 30 } else { fps },
            frames,
        })
    }

    pub(crate) fn from_bytes(data: &[u8]) -> Result<Self, Error> {
        let ChunkFile::Ivo(ivo) = ChunkFile::from_bytes(data)? else {
            return Err(Error::UnsupportedFormat);
        };
        Self::from_ivo(&ivo)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The record of `pu_char_custom_idle_m_01.caf` (Data.p4k 4.x), byte for byte.
    const IDLE: [u8; 48] = [
        0x02, 0x00, 0x00, 0x00, 0x1e, 0x00, 0x92, 0x00, 0x00, 0x00, 0x09, 0x00, 0x00, 0x00, 0x00, 0x00, //
        0x2b, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x80, 0x00, 0x00, 0x00, 0x80, 0x00, 0x00, 0x00, 0x80, //
        0x00, 0x00, 0x80, 0x3f, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x0a, 0xd7, 0xa3, 0x22,
    ];

    #[test]
    fn a_record_reads_its_fields() {
        let info = AnimInfo::parse(&IDLE).unwrap();
        assert_eq!((info.flags, info.fps, info.num_controllers, info.end_frame), (2, 30, 146, 299));
        assert_eq!(info.start_rotation[3], 1.0);
        assert!(!info.additive(), "flags 2: cyclic, not additive");
        assert_eq!(info.frames(), 300);
        assert!((info.duration().unwrap() - 299.0 / 30.0).abs() < 1e-9);
        assert!(AnimInfo::parse(&IDLE[..47]).is_none());
    }

    #[test]
    fn bit_zero_is_additive() {
        let mut bytes = IDLE;
        bytes[0] = 3;
        assert!(AnimInfo::parse(&bytes).unwrap().additive());
        bytes[4] = 0;
        assert_eq!(AnimInfo::parse(&bytes).unwrap().duration(), None);
    }
}
