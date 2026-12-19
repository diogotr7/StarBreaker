//! DBA (Animation Database) parsing with full, endpoint-only and
//! metadata-only inspection modes.
//!
//! DBA files pack multiple animation clips; block-level parsing is shared
//! with CAF via [`super::caf::parse_animation_blocks_mode`]. The metadata
//! chunk is a table of [`AnimInfo`] clip headers plus clip names; entry `i`
//! names block `i`, and an undecodable block leaves a gap instead of
//! shifting the rest.
//!
//! - [`parse_dba`]: every clip, keyframes decoded.
//! - [`parse_dba_clip_infos`]: the clip names and headers only (fps, end
//!   frame, flags such as additive), no block decoded; strict about a
//!   truncated metadata chunk, where [`parse_dba`] stays lenient.

use super::anim_info::{ANIM_INFO_SIZE, AnimInfo};
use super::caf::parse_animation_blocks_mode;
use super::chunk_types;
use super::{AnimationClip, AnimationDatabase, BoneChannel};
use crate::error::Error;
use starbreaker_chunks::ChunkFile;

/// Parse a `.dba` file from raw bytes.
pub fn parse_dba(data: &[u8]) -> Result<AnimationDatabase, Error> {
    parse_dba_mode(data, false)
}

pub(super) fn parse_dba_mode(data: &[u8], endpoints: bool) -> Result<AnimationDatabase, Error> {
    let chunk_file = ChunkFile::from_bytes(data)?;
    let ivo = match &chunk_file {
        ChunkFile::Ivo(ivo) => ivo,
        ChunkFile::CrCh(_) => return Err(Error::UnsupportedFormat),
    };

    let db_data_chunk = ivo
        .chunks()
        .iter()
        .find(|c| c.chunk_type == chunk_types::DBA_DATA)
        .ok_or_else(|| Error::Other("No DBA data chunk found".into()))?;
    let db_meta_chunk = ivo.chunks().iter().find(|c| c.chunk_type == chunk_types::DBA_META);

    // Use file data from chunk offset (not bounded chunk_data) because DBA
    // controller offsets can reference keyframe data that extends past the
    // IVO chunk boundary.
    let data_offset = db_data_chunk.offset as usize;
    let data_bytes = ivo
        .file_data()
        .get(data_offset..)
        .ok_or_else(|| Error::Other(format!("DBA data chunk offset out of range: {data_offset}")))?;
    let meta_entries = db_meta_chunk
        .map(|c| parse_dba_metadata(ivo.chunk_data(c)))
        .unwrap_or_default();

    let mut blocks = parse_animation_blocks_mode(data_bytes, endpoints)?;
    if !meta_entries.is_empty() && blocks.len() > meta_entries.len() {
        log::warn!(
            "DBA parse produced {} blocks but metadata lists {}; truncating to metadata count",
            blocks.len(),
            meta_entries.len()
        );
        blocks.truncate(meta_entries.len());
    }

    let clips = match_dba_metadata_to_blocks(blocks, &meta_entries);

    Ok(AnimationDatabase { clips })
}

fn match_dba_metadata_to_blocks(
    blocks: Vec<Option<Vec<BoneChannel>>>,
    meta_entries: &[(String, AnimInfo)],
) -> Vec<AnimationClip> {
    if blocks.is_empty() {
        return Vec::new();
    }
    if meta_entries.is_empty() {
        return blocks
            .into_iter()
            .enumerate()
            .filter_map(|(i, channels)| Some((i, channels?)))
            .map(|(i, channels)| AnimationClip {
                name: format!("anim_{i}"),
                fps: 30.0,
                channels,
                start_rotation: None,
                start_position: None,
            })
            .collect();
    }

    // Authoritative mapping: DBA metadata entries are 1:1 index-aligned with
    // animation blocks. Verified empirically on Scorpius.dba (2026-04-27): all
    // 55 metadata entries match their corresponding block by num_controllers,
    // including the wings_deploy and rsi_scorpius_lg_deploy_r blocks that
    // earlier heuristic matchers misassigned. See
    // docs/StarBreaker/animation-research.md "Phase 27 — DBA metadata layout
    // corrected" for the byte-level decoding evidence.
    //
    // Mismatches in num_controllers between metadata and block at the same
    // index indicate either a parser bug or a corrupt DBA. Log a warning and
    // fall back to a positional name so the clip is still exported.
    //
    // A block that failed to decode (`None`) yields no clip, and the blocks
    // after it keep their index, so they keep their own metadata entry.
    let mut clips: Vec<AnimationClip> = Vec::with_capacity(blocks.len());
    for (i, channels) in blocks.into_iter().enumerate() {
        let Some(channels) = channels else { continue };
        let (name, fps, start_rotation, start_position) = match meta_entries.get(i) {
            Some((name, meta)) => {
                if (meta.num_controllers as usize) != channels.len() {
                    log::warn!(
                        "[anim] DBA metadata[{i}] '{name}' nctrl={} disagrees with block channels={}; \
                         keeping index-aligned name but parser may have decoded entry size incorrectly",
                        meta.num_controllers,
                        channels.len()
                    );
                }
                let clip_name = if name.trim().is_empty() {
                    format!("anim_{i}")
                } else {
                    name.clone()
                };
                let fps = if meta.fps == 0 { 30.0 } else { meta.fps as f32 };
                (clip_name, fps, Some(meta.start_rotation), Some(meta.start_position))
            }
            None => (format!("anim_{i}"), 30.0, None, None),
        };
        clips.push(AnimationClip {
            name,
            fps,
            channels,
            start_rotation,
            start_position,
        });
    }
    clips
}

// ── DBA metadata parsing ────────────────────────────────────────────────────

/// Byte offset of the first [`AnimInfo`] record in the metadata chunk: a u32
/// clip count, then a u32 that is 0 in every file inspected (not decoded).
const META_RECORDS_OFFSET: usize = 8;

/// The metadata chunk's records for [`parse_dba`], which keeps decoding the
/// keyframe blocks without them: each record with its clip name (empty when
/// the names table ends early); empty, with a warning, when the record table
/// does not fit the chunk.
fn parse_dba_metadata(data: &[u8]) -> Vec<(String, AnimInfo)> {
    read_dba_metadata(data, false).unwrap_or_else(|e| {
        log::warn!("DBA metadata: {e}");
        Vec::new()
    })
}

/// The metadata chunk's records, each with its clip name. An error when the
/// record table does not fit the chunk; when `strict`, also when the names
/// table ends early or a name has no NUL or is not UTF-8 (otherwise such a
/// name is empty or runs to the chunk end).
fn read_dba_metadata(data: &[u8], strict: bool) -> Result<Vec<(String, AnimInfo)>, String> {
    let Some(head) = data.get(..4) else {
        return Err(format!("chunk of {} bytes has no clip count", data.len()));
    };
    let count = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
    // Layout (v0x902; WOR-2076, checked byte for byte against the loose
    // `.caf` `IvoAnimInfo` chunk): count, a zero word, `count` 48-byte
    // [`AnimInfo`] records (the clip header a `.caf` carries as its own
    // chunk), then the NUL-terminated clip names. Record `i` names block `i`
    // of the data chunk (see match_dba_metadata_to_blocks).
    let records_end = match count
        .checked_mul(ANIM_INFO_SIZE)
        .and_then(|bytes| bytes.checked_add(META_RECORDS_OFFSET))
    {
        Some(end) => end,
        None => return Err(format!("record span overflow: count={count}")),
    };
    if records_end > data.len() {
        return Err(format!(
            "{count} records × {ANIM_INFO_SIZE} bytes end at {records_end}, past chunk size {}",
            data.len()
        ));
    }
    let records = data[META_RECORDS_OFFSET..records_end]
        .chunks_exact(ANIM_INFO_SIZE)
        .filter_map(AnimInfo::parse);

    let mut pos = records_end;
    while pos < data.len() && data[pos] == 0 {
        pos += 1;
    }
    let mut names = Vec::with_capacity(count);
    for i in 0..count {
        if pos >= data.len() {
            if strict {
                return Err(format!("names table ends after {i} of {count} names"));
            }
            names.push(String::new());
            continue;
        }
        let end = match data[pos..].iter().position(|&b| b == 0) {
            Some(end) => end,
            None if strict => return Err(format!("name {i} at {pos} has no NUL terminator")),
            None => data.len() - pos,
        };
        let name = match std::str::from_utf8(&data[pos..pos + end]) {
            Ok(name) => name,
            Err(e) if strict => return Err(format!("name {i} at {pos} is not UTF-8: {e}")),
            Err(_) => "",
        };
        names.push(name.to_string());
        pos += end + 1;
    }

    Ok(names.into_iter().zip(records).collect())
}

/// One clip of a `.dba` as its metadata lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct DbaClipInfo {
    /// The clip path the metadata names (`animations/.../x.caf`).
    pub name: String,
    pub info: AnimInfo,
}

/// The clips a `.dba` lists, in block order, from its metadata chunk alone:
/// no keyframe block is decoded. An error when the file is not an IVO
/// `.dba`, has no metadata chunk, or the chunk is truncated (record table
/// past its end, a missing or unterminated name): a broken file never
/// silently drops its clips.
pub fn parse_dba_clip_infos(data: &[u8]) -> Result<Vec<DbaClipInfo>, Error> {
    let ChunkFile::Ivo(ivo) = ChunkFile::from_bytes(data)? else {
        return Err(Error::UnsupportedFormat);
    };
    let meta = ivo
        .chunks()
        .iter()
        .find(|c| c.chunk_type == chunk_types::DBA_META)
        .ok_or_else(|| Error::Other("No DBA metadata chunk found".into()))?;
    Ok(read_dba_metadata(ivo.chunk_data(meta), true)
        .map_err(|e| Error::Other(format!("DBA metadata: {e}")))?
        .into_iter()
        .map(|(name, info)| DbaClipInfo { name, info })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::{AnimInfo, match_dba_metadata_to_blocks, parse_dba_metadata, read_dba_metadata};

    #[test]
    fn block_after_an_undecodable_one_keeps_its_own_metadata_entry() {
        let entry = |name: &str, fps| {
            (
                name.to_string(),
                AnimInfo {
                    flags: 0,
                    fps,
                    num_controllers: 0,
                    end_frame: 0,
                    start_rotation: [0.0, 0.0, 0.0, 1.0],
                    start_position: [0.0, 0.0, 0.0],
                },
            )
        };
        let meta = [entry("synthetic/first.caf", 24), entry("synthetic/second.caf", 60)];
        let clips = match_dba_metadata_to_blocks(vec![None, Some(Vec::new())], &meta);
        assert_eq!(clips.len(), 1);
        assert_eq!(clips[0].name, "synthetic/second.caf");
        assert_eq!(clips[0].fps, 60.0);
    }

    #[test]
    fn parse_dba_metadata_returns_empty_when_entry_span_overflows() {
        let data = u32::MAX.to_le_bytes().to_vec();
        let entries = parse_dba_metadata(&data);
        assert!(entries.is_empty());
    }

    #[test]
    fn parse_dba_metadata_returns_empty_when_entries_exceed_chunk_size() {
        let mut data = Vec::new();
        data.extend_from_slice(&1u32.to_le_bytes());
        data.resize(8, 0);

        let entries = parse_dba_metadata(&data);
        assert!(entries.is_empty());
    }

    /// A metadata chunk of `count` zeroed records followed by `names`.
    fn chunk(count: u32, names: &[u8]) -> Vec<u8> {
        let mut data = count.to_le_bytes().to_vec();
        data.resize(8 + count as usize * 48, 0);
        data.extend_from_slice(names);
        data
    }

    #[test]
    fn strict_metadata_reads_records_and_names() {
        let entries = read_dba_metadata(&chunk(2, b"a.caf\0b.caf\0"), true).unwrap();
        let names: Vec<_> = entries.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["a.caf", "b.caf"]);
    }

    #[test]
    fn strict_metadata_refuses_a_table_past_the_chunk() {
        let mut data = chunk(2, b"");
        data.truncate(8 + 48);
        assert!(read_dba_metadata(&data, true).is_err());
        assert!(read_dba_metadata(&u32::MAX.to_le_bytes(), true).is_err());
    }

    #[test]
    fn strict_metadata_refuses_names_that_end_early() {
        assert!(read_dba_metadata(&chunk(2, b"a.caf\0"), true).is_err());
        assert!(read_dba_metadata(&chunk(1, b"a.caf"), true).is_err());
        // The lenient reader (`parse_dba`) keeps the records with empty names, as before.
        let lenient = parse_dba_metadata(&chunk(2, b"a.caf\0"));
        assert_eq!(lenient.len(), 2);
        assert_eq!(lenient[1].0, "");
    }
}
