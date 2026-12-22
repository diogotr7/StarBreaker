//! P4K entry metadata, indexed lookup, and ZIP directory parsing.

use std::cmp::Ordering;
use std::io::{Read, Seek, SeekFrom};

use hashbrown::HashTable;
use rustc_hash::FxHasher;
use starbreaker_common::SpanReader;
use std::hash::{Hash, Hasher};

use crate::crypto;
use crate::embedded::{checked_end, payload_offset};
use crate::error::P4kError;
use crate::types::*;

/// A single entry in a P4k archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct P4kEntry {
    pub name: String,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub compression_method: u16,
    pub is_encrypted: bool,
    pub offset: u64,
    pub crc32: u32,
    /// Raw ZIP "last mod" timestamp: lower 16 bits = DOS time (h:m:s/2),
    /// upper 16 bits = DOS date (year-1980, month, day). Use
    /// [`Self::last_modified_unix`] to get Unix seconds.
    pub last_modified: u32,
    pub has_local_header: bool,
}

impl P4kEntry {
    /// Decode the ZIP DOS `last_modified` field into Unix seconds since the
    /// epoch. Returns 0 if the timestamp is unset or the encoded date is
    /// invalid (e.g. month 0).
    pub fn last_modified_unix(&self) -> i64 {
        if self.last_modified == 0 {
            return 0;
        }
        let time = self.last_modified & 0xFFFF;
        let date = (self.last_modified >> 16) & 0xFFFF;
        let year = ((date >> 9) & 0x7F) + 1980;
        let month = (date >> 5) & 0x0F;
        let day = date & 0x1F;
        let hour = (time >> 11) & 0x1F;
        let minute = (time >> 5) & 0x3F;
        let second = (time & 0x1F) * 2;
        if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
            return 0;
        }
        let days = days_from_civil(year as i32, month, day);
        days * 86_400 + (hour as i64) * 3600 + (minute as i64) * 60 + (second as i64)
    }
}

/// Howard Hinnant's days-from-civil algorithm. Returns days since 1970-01-01,
/// negative for earlier dates. Proleptic Gregorian, no time-zone or leap-second
/// awareness — fine for ZIP DOS dates which are local-time-naive.
fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = (y - era * 400) as u32;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era as i64 * 146_097 + doe as i64 - 719_468
}

/// An item returned by `list_dir` — either a file entry or a subdirectory name.
pub enum DirEntry<'a> {
    File(&'a P4kEntry),
    Directory(String),
}

/// A P4k archive backed by a borrowed byte slice.
pub struct P4kArchive<'a> {
    data: &'a [u8],
    entries: Vec<P4kEntry>,
    path_index: HashTable<u32>,
    sorted_index: Vec<u32>,
    lowercase_names: Vec<String>,
    sorted_lower_index: Vec<u32>,
}

impl<'a> P4kArchive<'a> {
    /// Parse a P4k archive from a byte slice.
    pub fn from_bytes(data: &'a [u8]) -> Result<Self, P4kError> {
        let (entries, path_index, sorted_index, lowercase_names, sorted_lower_index) =
            match parse_central_directory(data, None) {
                Ok(parsed) => parsed,
                Err(P4kError::EocdNotFound) => parse_local_file_entries(data)?,
                Err(err) => return Err(err),
            };
        Ok(P4kArchive {
            data,
            entries,
            path_index,
            sorted_index,
            lowercase_names,
            sorted_lower_index,
        })
    }

    /// Read and decompress an entry's data.
    pub fn read(&self, entry: &P4kEntry) -> Result<Vec<u8>, P4kError> {
        Self::read_from_data(self.data, entry)
    }

    /// Collect all unique parent directory paths from the entry list.
    ///
    /// Useful for pre-creating directories in bulk before parallel extraction,
    /// avoiding per-file `create_dir_all` overhead on NTFS.
    pub fn unique_directories(entries: &[P4kEntry]) -> Vec<&str> {
        let mut dirs = rustc_hash::FxHashSet::default();
        for entry in entries {
            // Walk up from the entry's parent to the root, collecting all
            // intermediate directories.
            let mut path = entry.name.as_str();
            while let Some(pos) = path.rfind('\\') {
                path = &path[..pos];
                if !dirs.insert(path) {
                    break; // already seen this and all its ancestors
                }
            }
        }
        let mut sorted: Vec<&str> = dirs.into_iter().collect();
        sorted.sort_unstable();
        sorted
    }

    /// Read and decompress an entry from raw archive data.
    ///
    /// This is a static method so both `P4kArchive` and `MappedP4k` can use it.
    pub fn read_from_data(data: &[u8], entry: &P4kEntry) -> Result<Vec<u8>, P4kError> {
        let offset = entry.offset as usize;
        if offset >= data.len() {
            return Err(P4kError::Parse(starbreaker_common::ParseError::Truncated {
                offset,
                need: size_of::<LocalFileHeader>(),
                have: 0,
            }));
        }

        let mut reader = SpanReader::new_at(data, offset);
        if entry.has_local_header {
            let local_header = reader.read_type::<LocalFileHeader>()?;
            let sig = local_header.signature;
            if sig != LOCAL_FILE_SIGNATURE && sig != LOCAL_FILE_CIG_SIGNATURE {
                return Err(P4kError::InvalidSignature {
                    expected: LOCAL_FILE_SIGNATURE,
                    got: sig,
                });
            }

            // Skip the file name and extra field to reach the raw data
            let skip =
                local_header.file_name_length as usize + local_header.extra_field_length as usize;
            reader.advance(skip)?;
        }

        let raw = reader.read_bytes(entry.compressed_size as usize)?;

        let hint = entry.uncompressed_size as usize;
        match (entry.is_encrypted, entry.compression_method) {
            (true, 100) => {
                let decrypted = crypto::decrypt(raw)?;
                zstd_decompress(&decrypted, hint)
            }
            (false, 100) => zstd_decompress(raw, hint),
            (false, 8) => deflate_decompress(raw, hint),
            (false, 0) => Ok(raw.to_vec()),
            (true, method) => Err(P4kError::EncryptedNonZstd(method)),
            (_, method) => Err(P4kError::UnsupportedCompression(method)),
        }
    }

    /// Read and decompress an entry using positional reads on a borrowed
    /// `&File`.
    ///
    /// Passes the offset explicitly so concurrent callers don't coordinate
    /// on a cursor — the same `&File` handle is safe to share across threads.
    /// Checks the file extent before allocating the compressed buffer.
    pub fn read_from_file_at(file: &std::fs::File, entry: &P4kEntry) -> Result<Vec<u8>, P4kError> {
        use crate::posread::pread_exact;

        let data_offset = payload_offset(file, entry, file.metadata()?.len(), false)?;
        let size = usize::try_from(entry.compressed_size)
            .map_err(|_| P4kError::ArchiveBounds("compressed size exceeds address space"))?;
        let mut raw = vec![0u8; size];
        pread_exact(file, &mut raw, data_offset)?;

        let hint = entry.uncompressed_size as usize;
        match (entry.is_encrypted, entry.compression_method) {
            (true, 100) => {
                let decrypted = crypto::decrypt(&raw)?;
                zstd_decompress(&decrypted, hint)
            }
            (false, 100) => zstd_decompress(&raw, hint),
            (false, 8) => deflate_decompress(&raw, hint),
            (false, 0) => Ok(raw),
            (true, method) => Err(P4kError::EncryptedNonZstd(method)),
            (_, method) => Err(P4kError::UnsupportedCompression(method)),
        }
    }

    /// Get all entries.
    pub fn entries(&self) -> &[P4kEntry] {
        &self.entries
    }

    /// Look up an entry by path.
    pub fn entry(&self, path: &str) -> Option<&P4kEntry> {
        let h = hash_path(path);
        let i = *self
            .path_index
            .find(h, |&j| self.entries[j as usize].name == path)?;
        Some(&self.entries[i as usize])
    }

    /// Returns entry indices whose lowercased name contains every
    /// whitespace-separated token in `query`. Order is unspecified;
    /// callers sort.
    pub fn search(&self, query: &str) -> Vec<u32> {
        use rayon::prelude::*;
        let tokens: smallvec::SmallVec<[String; 4]> = query
            .split_ascii_whitespace()
            .map(str::to_ascii_lowercase)
            .collect();
        if tokens.is_empty() {
            return Vec::new();
        }

        self.lowercase_names
            .par_iter()
            .enumerate()
            .filter_map(|(i, name)| {
                tokens
                    .iter()
                    .all(|t| name.contains(t.as_str()))
                    .then_some(i as u32)
            })
            .collect()
    }

    /// Look up an entry by path, case-insensitively.
    ///
    /// Allocates nothing per call: lowercases the needle on the fly during
    /// the binary search and uses `eq_ignore_ascii_case` for the equality
    /// check.
    pub fn entry_case_insensitive(&self, path: &str) -> Option<&P4kEntry> {
        let pos = self.sorted_lower_index.partition_point(|&i| {
            cmp_lower_against(&self.lowercase_names[i as usize], path) == Ordering::Less
        });
        let idx = *self.sorted_lower_index.get(pos)? as usize;
        if self.lowercase_names[idx].eq_ignore_ascii_case(path) {
            Some(&self.entries[idx])
        } else {
            None
        }
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the archive is empty.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// List immediate children (files and subdirectories) under a directory path.
    ///
    /// `dir_path` should NOT have a trailing backslash (e.g., `"Data\\Objects"`).
    /// Returns files whose parent directory matches, and unique subdirectory names.
    pub fn list_dir(&self, dir_path: &str) -> Vec<DirEntry<'_>> {
        let prefix = if dir_path.is_empty() {
            String::new()
        } else {
            format!("{dir_path}\\")
        };

        // Binary search to find the first entry with our prefix
        let start = self
            .sorted_index
            .partition_point(|&idx| self.entries[idx as usize].name.as_str() < prefix.as_str());

        let mut result = Vec::new();
        let mut seen_dirs = rustc_hash::FxHashSet::default();

        for &idx in &self.sorted_index[start..] {
            let name = &self.entries[idx as usize].name;

            // Stop once we're past the prefix
            if !name.starts_with(&prefix) {
                break;
            }

            // Get the remainder after the prefix
            let rest = &name[prefix.len()..];

            if let Some(slash_pos) = rest.find('\\') {
                // Has a subdirectory — collect the directory name
                let subdir = &rest[..slash_pos];
                if seen_dirs.insert(subdir.to_string()) {
                    result.push(DirEntry::Directory(subdir.to_string()));
                }
            } else {
                // Direct child file
                result.push(DirEntry::File(&self.entries[idx as usize]));
            }
        }

        result
    }
}

/// Compare a fully-lowercased haystack against a possibly-mixed-case needle,
/// lowercasing the needle byte-by-byte without allocating.
///
/// Used for binary search over `sorted_lower_index`. Correct because
/// `to_ascii_lowercase` is a no-op on non-ASCII bytes, matching the order
/// produced by the materialised `lowercase_names` vec.
#[inline]
pub(crate) fn cmp_lower_against(haystack_lower: &str, needle_mixed: &str) -> Ordering {
    let h = haystack_lower.as_bytes();
    let n = needle_mixed.as_bytes();
    let len = h.len().min(n.len());
    for i in 0..len {
        let nb = n[i].to_ascii_lowercase();
        match h[i].cmp(&nb) {
            Ordering::Equal => continue,
            ord => return ord,
        }
    }
    h.len().cmp(&n.len())
}

// ── Internal parsing ─────────────────────────────────────────────────────────

/// Hash a path with FxHash for use as the key in `path_index`.
#[inline]
pub(crate) fn hash_path(s: &str) -> u64 {
    let mut h = FxHasher::default();
    s.hash(&mut h);
    h.finish()
}

/// Parsed central directory:
/// - entries
/// - path_index (exact case)
/// - sorted_index (case-sensitive, for prefix scans)
/// - lowercase_names (parallel to entries)
/// - sorted_lower_index (sorted by lowercase_names[i])
pub(crate) type CentralDirectory = (
    Vec<P4kEntry>,
    HashTable<u32>, // path_index (exact case, keyed by entry index)
    Vec<u32>,       // sorted_index (case-sensitive, for prefix scans)
    Vec<String>,    // lowercase_names (parallel to entries)
    Vec<u32>,       // sorted_lower_index (sorted by lowercase_names[i])
);

// LIVE uses about 464 MiB of ZIP64 directory data. Leave room for growth
// while bounding the host read independently of the archive's physical size.
const MAX_HOST_ZIP_DIRECTORY_BYTES: u64 = 640 * 1024 * 1024;

/// Location of the central directory within an archive.
pub(crate) struct CdLocation {
    pub total_entries: u64,
    pub cd_offset: u64,
    pub cd_size: u64,
    pub is_zip64: bool,
    pub footer_offset: u64,
}

impl CdLocation {
    fn check_host_budget(&self) -> Result<(), P4kError> {
        if self.total_entries > crate::MAX_HOST_ENTRIES {
            return Err(P4kError::ResourceLimit("host ZIP entry count"));
        }
        if self.cd_size > MAX_HOST_ZIP_DIRECTORY_BYTES {
            return Err(P4kError::ResourceLimit("host ZIP directory bytes"));
        }
        Ok(())
    }
}

/// Locate the central directory from the tail of an archive.
///
/// `tail_data` is the last N bytes of the file.
/// `tail_file_offset` is the absolute file offset where `tail_data` starts.
pub(crate) fn locate_central_directory(
    tail_data: &[u8],
    tail_file_offset: u64,
) -> Result<CdLocation, P4kError> {
    let (eocd_offset, eocd) = find_eocd(tail_data, tail_file_offset)?;

    let is_zip64 = eocd.is_zip64();

    if is_zip64 {
        let locator_offset = find_zip64_locator(tail_data, eocd_offset)?;
        let mut loc_reader = SpanReader::new(&tail_data[locator_offset..eocd_offset]);
        let locator = loc_reader.read_type::<Zip64Locator>()?;

        if locator.signature != ZIP64_LOCATOR_SIGNATURE {
            return Err(P4kError::InvalidSignature {
                expected: ZIP64_LOCATOR_SIGNATURE,
                got: locator.signature,
            });
        }

        // eocd64_offset is absolute — convert to buffer-relative
        let eocd64_abs = locator.eocd64_offset;
        // CryEngine archives can carry a stale ZIP64 locator. Only accept a
        // complete record before the locator, including on the fallback path.
        let sig = EOCD64_SIGNATURE.to_le_bytes();
        let record = |offset: usize| {
            let available = tail_data[..locator_offset].get(offset..)?;
            let mut reader = SpanReader::new(available);
            let footer = reader.read_type::<Eocd64Record>().ok()?;
            let prefix_size = size_of::<u32>() + size_of::<u64>();
            let declared_size = usize::try_from(footer.size_of_record).ok()?;
            let record_size = prefix_size.checked_add(declared_size)?;
            (footer.signature == EOCD64_SIGNATURE
                && (size_of::<Eocd64Record>()..=available.len()).contains(&record_size))
            .then_some(offset)
        };
        let eocd64_rel = eocd64_abs
            .checked_sub(tail_file_offset)
            .and_then(|offset| usize::try_from(offset).ok())
            .and_then(record)
            .or_else(|| {
                tail_data[..locator_offset]
                    .windows(sig.len())
                    .enumerate()
                    .rev()
                    .find_map(|(offset, bytes)| {
                        if bytes == sig { record(offset) } else { None }
                    })
            })
            .ok_or(P4kError::ArchiveBounds("invalid ZIP64 footer"))?;
        let mut eocd64_reader = SpanReader::new_at(tail_data, eocd64_rel);
        let eocd64 = eocd64_reader.read_type::<Eocd64Record>()?;

        if eocd64.signature != EOCD64_SIGNATURE {
            return Err(P4kError::InvalidSignature {
                expected: EOCD64_SIGNATURE,
                got: eocd64.signature,
            });
        }

        Ok(CdLocation {
            total_entries: eocd64.total_entries,
            cd_offset: eocd64.central_directory_offset,
            cd_size: eocd64.central_directory_size,
            is_zip64: true,
            footer_offset: tail_file_offset + eocd64_rel as u64,
        })
    } else {
        Ok(CdLocation {
            total_entries: eocd.total_entries as u64,
            cd_offset: eocd.central_directory_offset as u64,
            cd_size: eocd.central_directory_size as u64,
            is_zip64: false,
            footer_offset: tail_file_offset + eocd_offset as u64,
        })
    }
}

/// Parse central directory entries from a byte buffer and build indexes.
fn parse_entries(
    cd_data: &[u8],
    total_entries: u64,
    is_zip64: bool,
    progress: Option<&starbreaker_common::Progress>,
) -> Result<(CentralDirectory, bool), P4kError> {
    let mut cd_reader = SpanReader::new(cd_data);
    let max_records = cd_data.len() / size_of::<CentralDirHeader>();
    let capacity = total_entries.min(max_records as u64) as usize;
    let mut entries = Vec::new();
    entries
        .try_reserve_exact(capacity)
        .map_err(|_| P4kError::ResourceLimit("host ZIP entry allocation"))?;

    for i in 0..total_entries {
        // Embedded archives can carry a stale entry count (the CryEngine `.pak`
        // inside Data.p4k reports 8 more entries than its directory holds), so
        // stop cleanly once the directory is exhausted.
        match read_entry(&mut cd_reader, is_zip64) {
            Ok(entry) => entries.push(entry),
            Err(_) if !entries.is_empty() => break,
            Err(e) => return Err(e),
        }
        if i % 10_000 == 0 {
            starbreaker_common::progress::report(
                progress,
                i as f32 / total_entries.max(1) as f32,
                &format!("Parsing entries ({i}/{total_entries})"),
            );
        }
    }

    let complete = entries.len() as u64 == total_entries && cd_reader.remaining() == 0;
    Ok((build_archive_indexes(entries)?, complete))
}

fn build_archive_indexes(entries: Vec<P4kEntry>) -> Result<CentralDirectory, P4kError> {
    // Build path index — HashTable<u32> keyed by entry index, hashing through entries[i].name.
    // Avoids the full-path String key duplication of FxHashMap<String, usize>.
    let mut path_index: HashTable<u32> = HashTable::with_capacity(entries.len());
    for (i, entry) in entries.iter().enumerate() {
        let h = hash_path(&entry.name);
        path_index.insert_unique(h, i as u32, |&j| hash_path(&entries[j as usize].name));
    }

    use rayon::prelude::*;
    // Parallel lowercased view used by search and entry_case_insensitive.
    // par_iter().map().collect() preserves order, so this is identical to the
    // serial map (1.35M String allocations on the live archive).
    let lowercase_names: Vec<String> =
        entries.par_iter().map(|e| e.name.to_ascii_lowercase()).collect();

    // Case-sensitive sorted index for list_dir / list_subdirs. Kept SERIAL and
    // comparator untouched: it has no tiebreak, so for duplicate names the
    // current unstable order is arbitrary-but-stable per build; a parallel sort
    // could pick a different tie order.
    let mut sorted_index: Vec<u32> = (0..entries.len() as u32).collect();
    sorted_index.sort_unstable_by(|&a, &b| entries[a as usize].name.cmp(&entries[b as usize].name));

    // Case-insensitive sorted index for entry_case_insensitive. The comparator
    // ends in a strict total order (`.then_with(|| a.cmp(&b))`), so ANY correct
    // sort — including the parallel unstable one — yields the identical
    // permutation.
    let mut sorted_lower_index: Vec<u32> = (0..entries.len() as u32).collect();
    sorted_lower_index.par_sort_unstable_by(|&a, &b| {
        lowercase_names[a as usize]
            .cmp(&lowercase_names[b as usize])
            .then_with(|| entries[a as usize].name.cmp(&entries[b as usize].name))
            .then_with(|| a.cmp(&b))
    });

    Ok((
        entries,
        path_index,
        sorted_index,
        lowercase_names,
        sorted_lower_index,
    ))
}

fn parse_local_file_entries(data: &[u8]) -> Result<CentralDirectory, P4kError> {
    let mut offset = 0usize;
    let mut entries = Vec::new();

    while offset + size_of::<LocalFileHeader>() <= data.len() {
        let mut reader = SpanReader::new_at(data, offset);
        let header = reader.read_type::<LocalFileHeader>()?;
        if header.signature != LOCAL_FILE_SIGNATURE && header.signature != LOCAL_FILE_CIG_SIGNATURE
        {
            break;
        }

        if header.flags & 0x0008 != 0 {
            return Err(P4kError::Parse(
                starbreaker_common::ParseError::InvalidLayout(
                    "local-header fallback does not support data descriptors".to_string(),
                ),
            ));
        }

        let name_bytes = reader.read_bytes(header.file_name_length as usize)?;
        let mut bytes = name_bytes.to_vec();
        for b in &mut bytes {
            if *b == b'/' {
                *b = b'\\';
            }
        }
        let name = String::from_utf8(bytes).map_err(|_| {
            P4kError::Parse(starbreaker_common::ParseError::InvalidLayout(
                "non-utf8 entry name".to_string(),
            ))
        })?;

        reader.advance(header.extra_field_length as usize)?;
        let data_offset = offset
            + size_of::<LocalFileHeader>()
            + header.file_name_length as usize
            + header.extra_field_length as usize;
        let compressed_size = header.compressed_size as usize;
        let end_offset = data_offset.checked_add(compressed_size).ok_or_else(|| {
            P4kError::Parse(starbreaker_common::ParseError::InvalidLayout(
                "local-header fallback offset overflow".to_string(),
            ))
        })?;
        if end_offset > data.len() {
            return Err(P4kError::Parse(starbreaker_common::ParseError::Truncated {
                offset: data_offset,
                need: compressed_size,
                have: data.len().saturating_sub(data_offset),
            }));
        }

        entries.push(P4kEntry {
            name,
            compressed_size: header.compressed_size as u64,
            uncompressed_size: header.uncompressed_size as u64,
            compression_method: header.compression_method,
            is_encrypted: header.flags & 0x0001 != 0,
            offset: offset as u64,
            crc32: header.crc32,
            last_modified: ((header.last_mod_date as u32) << 16) | header.last_mod_time as u32,
            has_local_header: true,
        });

        offset = end_offset;
    }

    if entries.is_empty() {
        return Err(P4kError::EocdNotFound);
    }

    build_archive_indexes(entries)
}

/// Parse the central directory from raw archive data (in-memory byte slice).
///
/// Returns (entries, path_index, sorted_index, lowercase_names, sorted_lower_index).
pub(crate) fn parse_central_directory(
    data: &[u8],
    progress: Option<&starbreaker_common::Progress>,
) -> Result<CentralDirectory, P4kError> {
    if crate::v2::is_v2(data) {
        let (entries, _) = crate::v2::read_entries(
            &mut std::io::Cursor::new(data),
            data,
            data.len() as u64,
            progress,
        )?;
        return build_archive_indexes(entries);
    }
    let loc = locate_central_directory(data, 0)?;
    loc.check_host_budget()?;
    let end = checked_end(loc.cd_offset, loc.cd_size, loc.footer_offset)?;
    let cd_data = &data[loc.cd_offset as usize..end as usize];
    parse_entries(cd_data, loc.total_entries, loc.is_zip64, progress).map(|(index, _)| index)
}

/// Parse the central directory from a seekable file handle.
///
/// Reads only the EOCD tail and central directory — avoids mapping the entire file.
/// Returns the embedded data limit when the host index is complete.
pub(crate) fn parse_central_directory_from_file(
    file: &mut (impl Read + Seek),
    progress: Option<&starbreaker_common::Progress>,
) -> Result<(CentralDirectory, Option<u64>), P4kError> {
    let file_len = file.seek(SeekFrom::End(0))?;

    // Read the tail of the file to find EOCD/EOCD64 structures.
    // Max EOCD search window: 22 (EOCD) + 65535 (comment) + 56 (EOCD64) + 20 (locator)
    let tail_size = file_len.min(22 + 65535 + 56 + 20) as usize;
    let tail_offset = file_len - tail_size as u64;
    file.seek(SeekFrom::Start(tail_offset))?;
    let mut tail = vec![0u8; tail_size];
    file.read_exact(&mut tail)?;

    if crate::v2::is_v2(&tail) {
        let (entries, data_end) = crate::v2::read_entries(file, &tail, file_len, progress)?;
        return Ok((build_archive_indexes(entries)?, Some(data_end)));
    }

    let loc = locate_central_directory(&tail, tail_offset)?;
    loc.check_host_budget()?;

    // Read the central directory entries
    checked_end(loc.cd_offset, loc.cd_size, loc.footer_offset)?;
    let directory_size = usize::try_from(loc.cd_size)
        .map_err(|_| P4kError::ArchiveBounds("directory exceeds address space"))?;
    file.seek(SeekFrom::Start(loc.cd_offset))?;
    let mut cd_data = Vec::new();
    cd_data
        .try_reserve_exact(directory_size)
        .map_err(|_| P4kError::ResourceLimit("host ZIP directory allocation"))?;
    cd_data.resize(directory_size, 0);
    file.read_exact(&mut cd_data)?;

    let (index, complete) = parse_entries(&cd_data, loc.total_entries, loc.is_zip64, progress)?;
    Ok((index, complete.then_some(loc.cd_offset)))
}

/// Find a complete EOCD whose comment ends at EOF or before CIG ZIP64 padding.
fn find_eocd(data: &[u8], tail_offset: u64) -> Result<(usize, &EocdRecord), P4kError> {
    let record_size = size_of::<EocdRecord>();
    let last_offset = data.len().checked_sub(record_size).ok_or(P4kError::EocdNotFound)?;
    let first_offset = last_offset.saturating_sub(usize::from(u16::MAX));

    // LIVE Data.p4k zero-fills the last 4 KiB block after the ZIP64 comment.
    const CIG_ZIP64_BLOCK_BYTES: usize = 4096;
    let archive_end = tail_offset + data.len() as u64;
    let zero_padding = if archive_end.is_multiple_of(CIG_ZIP64_BLOCK_BYTES as u64) {
        data.iter().rev().take(CIG_ZIP64_BLOCK_BYTES - 1).take_while(|&&byte| byte == 0).count()
    } else {
        0
    };
    let mut padded = None;
    for offset in (first_offset..=last_offset).rev() {
        if !data[offset..].starts_with(&EOCD_MAGIC) {
            continue;
        }
        let eocd = SpanReader::new_at(data, offset).read_type::<EocdRecord>()?;
        let trailing = last_offset - offset;
        let comment = usize::from(eocd.comment_length);
        if comment == trailing {
            return Ok((offset, eocd));
        }
        if eocd.is_zip64() && comment < trailing && trailing - comment <= zero_padding {
            padded.get_or_insert((offset, eocd));
        }
    }

    padded.ok_or(P4kError::EocdNotFound)
}

/// Search backward from the EOCD for the ZIP64 locator.
fn find_zip64_locator(data: &[u8], eocd_offset: usize) -> Result<usize, P4kError> {
    let magic = ZIP64_LOCATOR_SIGNATURE.to_le_bytes();
    // The locator is typically right before the EOCD. Require the entire
    // locator to fit before that record, even when searching farther back.
    let search_start = eocd_offset.saturating_sub(22 + 65535);
    let search_end = eocd_offset
        .checked_sub(size_of::<Zip64Locator>())
        .ok_or(P4kError::EocdNotFound)?;

    for i in (search_start..=search_end).rev() {
        if data[i..].starts_with(&magic) {
            return Ok(i);
        }
    }

    Err(P4kError::EocdNotFound)
}

/// Read a single central directory entry.
pub(crate) fn read_entry(reader: &mut SpanReader, is_zip64: bool) -> Result<P4kEntry, P4kError> {
    let header = reader.read_type::<CentralDirHeader>()?;

    if header.signature != CENTRAL_DIR_SIGNATURE {
        return Err(P4kError::InvalidSignature {
            expected: CENTRAL_DIR_SIGNATURE,
            got: header.signature,
        });
    }

    // Read file name — copy once, swap '/' to '\' in place, validate UTF-8.
    let name_bytes = reader.read_bytes(header.file_name_length as usize)?;
    let mut bytes = name_bytes.to_vec();
    for b in bytes.iter_mut() {
        if *b == b'/' {
            *b = b'\\';
        }
    }
    let name = String::from_utf8(bytes).map_err(|_| {
        P4kError::Parse(starbreaker_common::ParseError::InvalidLayout(
            "non-utf8 entry name".to_string(),
        ))
    })?;

    let mut compressed_size = header.compressed_size as u64;
    let mut uncompressed_size = header.uncompressed_size as u64;
    let mut local_header_offset = header.local_header_offset as u64;
    let mut is_encrypted = header.flags & 1 != 0;

    if is_zip64 {
        // Parse extra fields for ZIP64 entries
        // The C# code reads extra fields in a specific order:
        // 1. Tag 0x0001 (standard ZIP64 extended info)
        // 2. Tag 0x5000 (CIG custom)
        // 3. Tag 0x5002 (CIG encryption flag)
        // 4. Tag 0x5003 (CIG custom)

        let extra_data = reader.read_bytes(header.extra_field_length as usize)?;
        let mut extra_reader = SpanReader::new(extra_data);

        // A standard ZIP entry only carries 0x0001 when a 32-bit field overflows;
        // entries without it (e.g. the CryEngine `.pak` stored inside Data.p4k)
        // are perfectly valid and keep their 32-bit fields.
        let cig_extra =
            extra_data.len() >= 4 && u16::from_le_bytes([extra_data[0], extra_data[1]]) == 0x0001;
        if cig_extra {
            // --- Extra field 0x0001: ZIP64 extended sizes ---
            let tag1 = extra_reader.read_u16()?;
            debug_assert_eq!(tag1, 0x0001);
            let declared_size = usize::from(extra_reader.read_u16()?);
            let fields_size = [
                header.uncompressed_size,
                header.compressed_size,
                header.local_header_offset,
            ]
            .into_iter()
            .filter(|&field| field == u32::MAX)
            .count()
                * size_of::<u64>()
                + usize::from(header.disk_number_start == u16::MAX) * size_of::<u32>();
            // CIG counts the tag and length in this field, as it does for
            // 0x5000. Require the next CIG tag at the resulting boundary.
            let zip64_data_size = if declared_size == extra_reader.position() + fields_size
                && extra_data
                    .get(declared_size..)
                    .is_some_and(|rest| rest.starts_with(&0x5000u16.to_le_bytes()))
            {
                fields_size
            } else {
                declared_size
            };
            let mut sizes = SpanReader::new(extra_reader.read_bytes(zip64_data_size)?);

            // Read u64 values in order for fields that were 0xFFFFFFFF
            if header.uncompressed_size == 0xFFFFFFFF {
                uncompressed_size = sizes.read_u64()?;
            }
            if header.compressed_size == 0xFFFFFFFF {
                compressed_size = sizes.read_u64()?;
            }
            if header.local_header_offset == 0xFFFFFFFF {
                local_header_offset = sizes.read_u64()?;
            }
            if header.disk_number_start == 0xFFFF {
                let _disk = sizes.read_u32()?;
            }

            // --- Extra field 0x5000: CIG custom ---
            let tag2 = extra_reader.read_u16()?;
            if tag2 != 0x5000 {
                return Err(P4kError::Parse(
                    starbreaker_common::ParseError::UnexpectedValue {
                        offset: extra_reader.position(),
                        expected: "0x5000".to_string(),
                        actual: format!("{:#06x}", tag2),
                    },
                ));
            }
            skip_cig_extra(&mut extra_reader)?;

            // --- Extra field 0x5002: Encryption flag ---
            let tag3 = extra_reader.read_u16()?;
            if tag3 != 0x5002 {
                return Err(P4kError::Parse(
                    starbreaker_common::ParseError::UnexpectedValue {
                        offset: extra_reader.position(),
                        expected: "0x5002".to_string(),
                        actual: format!("{:#06x}", tag3),
                    },
                ));
            }
            let size_5002 = extra_reader.read_u16()?;
            if size_5002 != 6 {
                return Err(P4kError::Parse(
                    starbreaker_common::ParseError::UnexpectedValue {
                        offset: extra_reader.position(),
                        expected: "6".to_string(),
                        actual: format!("{}", size_5002),
                    },
                ));
            }

            let enc_flag = extra_reader.read_u16()?;
            // CIG can declare encryption on its own. It cannot clear the ZIP bit.
            if is_encrypted && enc_flag != 1 {
                return Err(P4kError::ArchiveBounds("conflicting ZIP and CIG encryption flags"));
            }
            is_encrypted = enc_flag == 1;

            // --- Extra field 0x5003: CIG custom ---
            let tag4 = extra_reader.read_u16()?;
            if tag4 != 0x5003 {
                return Err(P4kError::Parse(
                    starbreaker_common::ParseError::UnexpectedValue {
                        offset: extra_reader.position(),
                        expected: "0x5003".to_string(),
                        actual: format!("{:#06x}", tag4),
                    },
                ));
            }
            skip_cig_extra(&mut extra_reader)?;
        }
    } else {
        // Non-ZIP64: skip extra fields and file comment
        let skip = header.extra_field_length as usize;
        reader.advance(skip)?;
    }

    // Skip file comment
    if header.file_comment_length > 0 {
        if is_zip64 {
            // For ZIP64, the extra fields were already consumed above.
            // The file comment is read from the main reader.
        }
        reader.advance(header.file_comment_length as usize)?;
    }

    Ok(P4kEntry {
        name,
        compressed_size,
        uncompressed_size,
        compression_method: header.compression_method,
        is_encrypted,
        offset: local_header_offset,
        has_local_header: true,
        crc32: header.crc32,
        last_modified: header.last_modified,
    })
}

/// Skip a CIG extra field after reading its tag. Its size includes the header.
fn skip_cig_extra(reader: &mut SpanReader) -> Result<(), P4kError> {
    let size = usize::from(reader.read_u16()?);
    let payload_size = size
        .checked_sub(2 * size_of::<u16>())
        .ok_or(P4kError::ArchiveBounds("CIG extra field is shorter than its header"))?;
    reader.advance(payload_size)?;
    Ok(())
}

/// Decompress zstd data into a buffer of the entry's uncompressed size.
fn zstd_decompress(data: &[u8], size_hint: usize) -> Result<Vec<u8>, P4kError> {
    let mut output = Vec::with_capacity(size_hint);
    structured_zstd::decoding::FrameDecoder::new()
        .decode_all_to_vec(data, &mut output)
        .map_err(|e| P4kError::Decompression(format!("zstd: {e}")))?;
    Ok(output)
}

/// Decompress deflate data with a pre-allocation hint.
fn deflate_decompress(data: &[u8], size_hint: usize) -> Result<Vec<u8>, P4kError> {
    let cursor = std::io::Cursor::new(data);
    let mut decoder = flate2::read::DeflateDecoder::new(cursor);
    let mut output = Vec::with_capacity(size_hint);
    decoder
        .read_to_end(&mut output)
        .map_err(|e| P4kError::Decompression(format!("deflate: {e}")))?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_entry(name: &str) -> P4kEntry {
        P4kEntry {
            has_local_header: true,
            name: name.to_string(),
            compressed_size: 0,
            uncompressed_size: 0,
            compression_method: 0,
            is_encrypted: false,
            offset: 0,
            crc32: 0,
            last_modified: 0,
        }
    }

    #[test]
    fn case_insensitive_lookup_finds_mixed_case_entries() {
        let entries = vec![
            make_entry("Data\\Foo.MTL"),
            make_entry("data\\BAR.xml"),
            make_entry("Other\\baz.dds"),
        ];
        let lowercase_names: Vec<String> = entries
            .iter()
            .map(|e| e.name.to_ascii_lowercase())
            .collect();
        let mut sorted_lower_index: Vec<u32> = (0..entries.len() as u32).collect();
        sorted_lower_index.sort_unstable_by(|&a, &b| {
            lowercase_names[a as usize].cmp(&lowercase_names[b as usize])
        });

        let archive = P4kArchive {
            data: &[],
            entries,
            path_index: HashTable::new(),
            sorted_index: Vec::new(),
            lowercase_names,
            sorted_lower_index,
        };

        assert_eq!(
            archive
                .entry_case_insensitive("DATA\\foo.mtl")
                .map(|e| e.name.as_str()),
            Some("Data\\Foo.MTL")
        );
        assert_eq!(
            archive
                .entry_case_insensitive("data\\bar.xml")
                .map(|e| e.name.as_str()),
            Some("data\\BAR.xml")
        );
        assert!(archive.entry_case_insensitive("nope").is_none());
    }

    fn make_archive_for_search() -> P4kArchive<'static> {
        let entries = vec![
            make_entry("Data\\Objects\\Spaceships\\Ships\\AEGS\\Hornet\\hornet.cga"),
            make_entry("Data\\Objects\\Spaceships\\Ships\\AEGS\\Hornet\\hornet_glass.mtl"),
            make_entry("Data\\Objects\\Spaceships\\Ships\\RSI\\Aurora\\aurora.cga"),
            make_entry("Data\\Textures\\hornet_diffuse.dds"),
        ];
        let lowercase_names: Vec<String> = entries
            .iter()
            .map(|e| e.name.to_ascii_lowercase())
            .collect();
        let mut sorted_lower_index: Vec<u32> = (0..entries.len() as u32).collect();
        sorted_lower_index.sort_unstable_by(|&a, &b| {
            lowercase_names[a as usize].cmp(&lowercase_names[b as usize])
        });

        P4kArchive {
            data: &[],
            entries,
            path_index: HashTable::new(),
            sorted_index: Vec::new(),
            lowercase_names,
            sorted_lower_index,
        }
    }

    #[test]
    fn search_empty_query_returns_empty() {
        let a = make_archive_for_search();
        assert!(a.search("").is_empty());
        assert!(a.search("   ").is_empty());
    }

    #[test]
    fn search_single_token_substring_match() {
        let a = make_archive_for_search();
        let mut hits: Vec<&str> = a
            .search("hornet")
            .into_iter()
            .map(|i| a.entries[i as usize].name.as_str())
            .collect();
        hits.sort();
        assert_eq!(
            hits,
            vec![
                "Data\\Objects\\Spaceships\\Ships\\AEGS\\Hornet\\hornet.cga",
                "Data\\Objects\\Spaceships\\Ships\\AEGS\\Hornet\\hornet_glass.mtl",
                "Data\\Textures\\hornet_diffuse.dds",
            ]
        );
    }

    #[test]
    fn search_multi_token_is_and() {
        let a = make_archive_for_search();
        let mut hits: Vec<&str> = a
            .search("hornet glass")
            .into_iter()
            .map(|i| a.entries[i as usize].name.as_str())
            .collect();
        hits.sort();
        assert_eq!(
            hits,
            vec!["Data\\Objects\\Spaceships\\Ships\\AEGS\\Hornet\\hornet_glass.mtl"]
        );
    }

    #[test]
    fn search_is_case_insensitive() {
        let a = make_archive_for_search();
        let upper: Vec<u32> = a.search("HORNET");
        let lower: Vec<u32> = a.search("hornet");
        let mut u = upper.clone();
        let mut l = lower.clone();
        u.sort();
        l.sort();
        assert_eq!(u, l);
    }

    fn entry_with_dos(last_modified: u32) -> P4kEntry {
        let mut e = make_entry("x");
        e.last_modified = last_modified;
        e
    }

    #[test]
    fn dos_timestamp_zero_is_zero() {
        assert_eq!(entry_with_dos(0).last_modified_unix(), 0);
    }

    #[test]
    fn dos_timestamp_decodes_known_value() {
        // 2020-01-01 00:00:00 — easy to verify by hand.
        // year - 1980 = 40 (0b0101000); month = 1; day = 1.
        // date = (40 << 9) | (1 << 5) | 1 = 0x5021
        // time = 0
        let packed = 0x5021_0000u32;
        let secs = entry_with_dos(packed).last_modified_unix();
        // 2020-01-01T00:00:00Z (ZIP times are time-zone-naive; we treat them as UTC).
        assert_eq!(secs, 1_577_836_800);
    }

    #[test]
    fn dos_timestamp_invalid_month_returns_zero() {
        // month = 0 → invalid
        let packed = (0x5800u32 << 16) | 0x0000u32;
        assert_eq!(entry_with_dos(packed).last_modified_unix(), 0);
    }

    /// Lookup must not allocate even when the needle has uppercase bytes.
    /// We can't observe allocations directly here, so this test pins
    /// behavior across casings and around the binary-search boundary.
    #[test]
    fn case_insensitive_lookup_handles_mixed_case_and_boundaries() {
        let entries = vec![
            make_entry("a"),
            make_entry("aaa"),
            make_entry("AAB"), // sort-adjacent to "aaa" lowercased
            make_entry("z"),
        ];
        let lowercase_names: Vec<String> = entries
            .iter()
            .map(|e| e.name.to_ascii_lowercase())
            .collect();
        let mut sorted_lower_index: Vec<u32> = (0..entries.len() as u32).collect();
        sorted_lower_index.sort_unstable_by(|&a, &b| {
            lowercase_names[a as usize].cmp(&lowercase_names[b as usize])
        });

        let archive = P4kArchive {
            data: &[],
            entries,
            path_index: HashTable::new(),
            sorted_index: Vec::new(),
            lowercase_names,
            sorted_lower_index,
        };

        // Exact case
        assert_eq!(
            archive.entry_case_insensitive("a").map(|e| e.name.as_str()),
            Some("a")
        );
        // Upper -> matches lowercase entry
        assert_eq!(
            archive
                .entry_case_insensitive("AAA")
                .map(|e| e.name.as_str()),
            Some("aaa")
        );
        // Lower -> matches uppercase entry
        assert_eq!(
            archive
                .entry_case_insensitive("aab")
                .map(|e| e.name.as_str()),
            Some("AAB")
        );
        // Miss in the middle of the sort range
        assert!(archive.entry_case_insensitive("aac").is_none());
        // Miss past the end
        assert!(archive.entry_case_insensitive("zz").is_none());
        // Miss before the start
        assert!(archive.entry_case_insensitive("").is_none());
    }

    /// Positional reads on a single shared `File` handle must not corrupt
    /// each other when called concurrently.
    #[test]
    fn pread_exact_is_thread_safe() {
        use std::fs::File;
        use std::io::Write;
        use std::sync::Arc;
        use std::thread;

        // Build a temp file with predictable content: byte at offset i is (i % 251).
        let mut path = std::env::temp_dir();
        path.push(format!("starbreaker-pread-{}.bin", std::process::id()));
        {
            let mut f = File::create(&path).expect("create temp");
            let mut buf = vec![0u8; 65_536];
            for (i, b) in buf.iter_mut().enumerate() {
                *b = (i % 251) as u8;
            }
            f.write_all(&buf).expect("write temp");
        }

        let f = Arc::new(File::open(&path).expect("open temp"));
        let mut handles = Vec::new();
        for t in 0..8 {
            let f = Arc::clone(&f);
            handles.push(thread::spawn(move || {
                let mut buf = [0u8; 17];
                for k in 0..1000 {
                    let off = ((t * 1000 + k) * 7) % (65_536 - 17);
                    crate::posread::pread_exact(&f, &mut buf, off as u64).expect("pread");
                    for (j, &b) in buf.iter().enumerate() {
                        assert_eq!(b, ((off + j) % 251) as u8, "mismatch at off={}", off + j);
                    }
                }
            }));
        }
        for h in handles {
            h.join().expect("thread");
        }
        let _ = std::fs::remove_file(&path);
    }

    /// Build a `P4kArchive<'static>` from a list of entries, matching the
    /// production index construction.
    fn build_test_archive(entries: Vec<P4kEntry>) -> P4kArchive<'static> {
        let lowercase_names: Vec<String> = entries
            .iter()
            .map(|e| e.name.to_ascii_lowercase())
            .collect();

        let mut sorted_index: Vec<u32> = (0..entries.len() as u32).collect();
        sorted_index
            .sort_unstable_by(|&a, &b| entries[a as usize].name.cmp(&entries[b as usize].name));

        let mut sorted_lower_index: Vec<u32> = (0..entries.len() as u32).collect();
        sorted_lower_index.sort_unstable_by(|&a, &b| {
            lowercase_names[a as usize].cmp(&lowercase_names[b as usize])
        });

        let mut path_index: hashbrown::HashTable<u32> =
            hashbrown::HashTable::with_capacity(entries.len());
        for (i, e) in entries.iter().enumerate() {
            let h = hash_path(&e.name);
            path_index.insert_unique(h, i as u32, |&j| hash_path(&entries[j as usize].name));
        }

        P4kArchive {
            data: &[],
            entries,
            path_index,
            sorted_index,
            lowercase_names,
            sorted_lower_index,
        }
    }

    #[test]
    fn exact_lookup_roundtrip_all_entries() {
        let entries = vec![
            make_entry("Data\\Foo.MTL"),
            make_entry("data\\BAR.xml"),
            make_entry("Other\\baz.dds"),
        ];

        let archive = build_test_archive(entries);

        for e in &archive.entries {
            assert_eq!(
                archive.entry(&e.name).map(|x| x.name.as_str()),
                Some(e.name.as_str()),
                "exact-case roundtrip failed for {}",
                e.name
            );
        }
        assert!(
            archive.entry("Data\\foo.mtl").is_none(),
            "wrong case must miss"
        );
        assert!(archive.entry("nope").is_none());
    }

    #[test]
    fn host_zip_checks_declared_budgets_before_reading_directory() {
        for (count, bytes, expected) in [
            (2_000_001u64, 0u64, "host ZIP entry count"),
            (1, 640 * 1024 * 1024 + 1, "host ZIP directory bytes"),
        ] {
            let locator = size_of::<Eocd64Record>();
            let eocd = locator + size_of::<Zip64Locator>();
            let mut tail = vec![0; eocd + size_of::<EocdRecord>()];
            tail[..4].copy_from_slice(&EOCD64_SIGNATURE.to_le_bytes());
            tail[4..12].copy_from_slice(&44u64.to_le_bytes());
            tail[32..40].copy_from_slice(&count.to_le_bytes());
            tail[40..48].copy_from_slice(&bytes.to_le_bytes());
            tail[locator..locator + 4].copy_from_slice(&ZIP64_LOCATOR_SIGNATURE.to_le_bytes());
            tail[eocd..eocd + 4].copy_from_slice(&EOCD_SIGNATURE.to_le_bytes());
            tail[eocd + 10..eocd + 12].copy_from_slice(&u16::MAX.to_le_bytes());

            assert!(matches!(
                parse_central_directory_from_file(&mut std::io::Cursor::new(tail), None),
                Err(P4kError::ResourceLimit(section)) if section == expected
            ));
        }
    }

    #[test]
    fn zip64_footer_accepts_only_zero_padding_to_block_boundary() {
        // Synthetic ZIP64 tail with a nonempty comment and a padded final block.
        let mut tail = vec![0; 4096];
        tail[..4].copy_from_slice(&EOCD_MAGIC);
        tail[10..12].copy_from_slice(&u16::MAX.to_le_bytes());
        let comment = b"comment";
        let record_size = size_of::<EocdRecord>();
        tail[record_size - 2..record_size].copy_from_slice(&(comment.len() as u16).to_le_bytes());
        tail[record_size..record_size + comment.len()].copy_from_slice(comment);

        assert_eq!(find_eocd(&tail, 4096).unwrap().0, 0);
        assert!(matches!(find_eocd(&tail, 4095), Err(P4kError::EocdNotFound)));
        tail[record_size + comment.len()] = 1;
        assert!(matches!(find_eocd(&tail, 4096), Err(P4kError::EocdNotFound)));
    }

    #[test]
    fn zip64_locator_must_fit_before_eocd() {
        let mut tail = [0; size_of::<Zip64Locator>() + size_of::<EocdRecord>()];
        let eocd = size_of::<Zip64Locator>();
        tail[1..5].copy_from_slice(&ZIP64_LOCATOR_SIGNATURE.to_le_bytes());
        assert!(find_zip64_locator(&tail, eocd).is_err());
        tail[..4].copy_from_slice(&ZIP64_LOCATOR_SIGNATURE.to_le_bytes());
        assert_eq!(find_zip64_locator(&tail, eocd).unwrap(), 0);
    }

    #[test]
    fn zip64_entry_values_fit_inside_their_extra_field() {
        let mut entry = vec![0; size_of::<CentralDirHeader>()];
        entry[..4].copy_from_slice(&CENTRAL_DIR_SIGNATURE.to_le_bytes());
        entry[42..46].copy_from_slice(&u32::MAX.to_le_bytes());
        let extra = [
            1, 0, 8, 0, // ZIP64, eight-byte local header offset
            16, 0, 0, 0, 0, 0, 0, 0,
            0, 0x50, 4, 0, // CIG lengths include the four-byte field header
            2, 0x50, 6, 0, 1, 0, // encryption flag
            3, 0x50, 4, 0,
        ];
        entry[30..32].copy_from_slice(&(extra.len() as u16).to_le_bytes());
        entry.extend_from_slice(&extra);
        let length = size_of::<CentralDirHeader>() + 2;
        for declared_size in [8u16, 12] {
            entry[length..length + 2].copy_from_slice(&declared_size.to_le_bytes());
            let parsed = read_entry(&mut SpanReader::new(&entry), true).unwrap();
            assert_eq!(parsed.offset, 16);
            assert!(parsed.is_encrypted);
        }
        for field in [14, 24] {
            let mut malformed = entry.clone();
            let length = size_of::<CentralDirHeader>() + field;
            malformed[length..length + 2].copy_from_slice(&3u16.to_le_bytes());
            assert!(read_entry(&mut SpanReader::new(&malformed), true).is_err());
        }
        let mut conflicting = entry.clone();
        conflicting[8..10].copy_from_slice(&1u16.to_le_bytes());
        conflicting[size_of::<CentralDirHeader>() + 20] = 0;
        assert!(read_entry(&mut SpanReader::new(&conflicting), true).is_err());

        entry[length..length + 2].copy_from_slice(&4u16.to_le_bytes());
        assert!(read_entry(&mut SpanReader::new(&entry), true).is_err());
    }

    #[test]
    fn read_entry_accepts_standard_zip_without_zip64_extra() {
        // A standard ZIP entry (as found in the CryEngine .pak stored inside
        // Data.p4k): 32-bit sizes, an extra field that is *not* 0x0001.
        let name = b"a.txt";
        let mut buf = Vec::new();
        buf.extend_from_slice(&CENTRAL_DIR_SIGNATURE.to_le_bytes());
        buf.extend_from_slice(&[20, 0, 20, 0]); // version made by / needed
        buf.extend_from_slice(&[0, 0]); // flags
        buf.extend_from_slice(&[0, 0]); // method = stored
        buf.extend_from_slice(&[0, 0, 0, 0]); // last modified
        buf.extend_from_slice(&[0, 0, 0, 0]); // crc32
        buf.extend_from_slice(&3u32.to_le_bytes()); // compressed size
        buf.extend_from_slice(&3u32.to_le_bytes()); // uncompressed size
        buf.extend_from_slice(&(name.len() as u16).to_le_bytes());
        buf.extend_from_slice(&2u16.to_le_bytes()); // extra length: 1 unknown tag, 0 size
        buf.extend_from_slice(&0u16.to_le_bytes()); // file comment length
        buf.extend_from_slice(&0u16.to_le_bytes()); // disk number
        buf.extend_from_slice(&0u16.to_le_bytes()); // internal attributes
        buf.extend_from_slice(&0u32.to_le_bytes()); // external attributes
        buf.extend_from_slice(&1234u32.to_le_bytes()); // local header offset
        buf.extend_from_slice(name);
        buf.extend_from_slice(&0x5455u16.to_le_bytes()); // unknown tag
        buf.extend_from_slice(&0u16.to_le_bytes()); // zero-length payload

        let mut reader = SpanReader::new(&buf);
        let entry = read_entry(&mut reader, true).expect("standard entry parses");
        assert_eq!(entry.name, "a.txt");
        assert_eq!(entry.compressed_size, 3);
        assert_eq!(entry.offset, 1234);
        assert!(!entry.is_encrypted);
    }

    #[test]
    fn read_entry_rejects_non_utf8_name() {
        // Hand-built non-ZIP64 CentralDirHeader with a 1-byte name 0xFF.
        // 46-byte CentralDirHeader header + 1-byte name + 0 extra + 0 comment.
        let mut buf = Vec::with_capacity(46 + 1);
        // signature
        buf.extend_from_slice(&CENTRAL_DIR_SIGNATURE.to_le_bytes());
        // version_made_by, version_needed
        buf.extend_from_slice(&[0, 0, 0, 0]);
        // flags
        buf.extend_from_slice(&[0, 0]);
        // compression_method = 0 (stored)
        buf.extend_from_slice(&[0, 0]);
        // last_modified u32
        buf.extend_from_slice(&[0, 0, 0, 0]);
        // crc32 u32
        buf.extend_from_slice(&[0, 0, 0, 0]);
        // compressed_size u32
        buf.extend_from_slice(&[0, 0, 0, 0]);
        // uncompressed_size u32
        buf.extend_from_slice(&[0, 0, 0, 0]);
        // file_name_length u16 = 1
        buf.extend_from_slice(&[1, 0]);
        // extra_field_length u16 = 0
        buf.extend_from_slice(&[0, 0]);
        // file_comment_length u16 = 0
        buf.extend_from_slice(&[0, 0]);
        // disk_number_start u16
        buf.extend_from_slice(&[0, 0]);
        // internal_file_attributes u16
        buf.extend_from_slice(&[0, 0]);
        // external_file_attributes u32
        buf.extend_from_slice(&[0, 0, 0, 0]);
        // local_header_offset u32
        buf.extend_from_slice(&[0, 0, 0, 0]);
        // file name: a single non-UTF-8 byte
        buf.push(0xFF);
        assert_eq!(buf.len(), 46 + 1);

        let mut reader = SpanReader::new(&buf);
        let result = read_entry(&mut reader, /*is_zip64=*/ false);
        assert!(
            matches!(result, Err(P4kError::Parse(_))),
            "expected Parse error for non-UTF-8 name, got: {:?}",
            result
        );
    }

    #[test]
    fn from_bytes_falls_back_to_local_headers_when_eocd_is_missing() {
        let name = b"foo.txt";
        let payload = b"abc";

        let mut buf = Vec::new();
        buf.extend_from_slice(&LOCAL_FILE_SIGNATURE.to_le_bytes());
        buf.extend_from_slice(&20u16.to_le_bytes()); // version_needed
        buf.extend_from_slice(&0u16.to_le_bytes()); // flags
        buf.extend_from_slice(&0u16.to_le_bytes()); // compression_method = stored
        buf.extend_from_slice(&0u16.to_le_bytes()); // last_mod_time
        buf.extend_from_slice(&0u16.to_le_bytes()); // last_mod_date
        buf.extend_from_slice(&0u32.to_le_bytes()); // crc32
        buf.extend_from_slice(&(payload.len() as u32).to_le_bytes()); // compressed_size
        buf.extend_from_slice(&(payload.len() as u32).to_le_bytes()); // uncompressed_size
        buf.extend_from_slice(&(name.len() as u16).to_le_bytes()); // file_name_length
        buf.extend_from_slice(&0u16.to_le_bytes()); // extra_field_length
        buf.extend_from_slice(name);
        buf.extend_from_slice(payload);

        let archive = P4kArchive::from_bytes(&buf).expect("local-header fallback should parse");
        let entry = archive.entry("foo.txt").expect("entry should exist");
        assert_eq!(entry.compression_method, 0);
        assert_eq!(archive.read(entry).expect("read stored payload"), payload);
    }
}

