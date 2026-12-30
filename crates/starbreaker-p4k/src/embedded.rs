//! Positional ZIP reads confined to a stored member of a host file, or to a
//! decoded member held in memory.
//! The directory stays in archive order, with a separate bound for each local record.

use std::fs::File;

use starbreaker_common::SpanReader;
use zerocopy::FromBytes;

use crate::archive::read_entry;
use crate::posread::ReadAt;
use crate::types::{CentralDirHeader, LOCAL_FILE_CIG_SIGNATURE, LOCAL_FILE_SIGNATURE, LocalFileHeader};
use crate::zip_footer::{ZIP_TAIL_BYTES, locate_central_directory};
use crate::{P4kEntry, P4kError};

/// Resource ceilings for secondary archives. LIVE Vulkan uses about 23 MB
/// and 186k records in its directory. Its largest decoded entry is under 1 MiB.
const MAX_DIRECTORY_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ENTRIES: usize = 500_000;
const MAX_ENTRY_BYTES: u64 = 16 * 1024 * 1024;

pub(crate) fn checked_end(start: u64, size: u64, limit: u64) -> Result<u64, P4kError> {
    start
        .checked_add(size)
        .filter(|&end| end <= limit)
        .ok_or(P4kError::ArchiveBounds(
            "section extends beyond its containing range",
        ))
}

pub(crate) fn payload_offset(
    source: &dyn ReadAt,
    entry: &P4kEntry,
    end: u64,
    check_metadata: bool,
) -> Result<u64, P4kError> {
    let mut offset = entry.offset;
    if entry.has_local_header {
        let mut bytes = [0; size_of::<LocalFileHeader>()];
        offset = checked_end(offset, bytes.len() as u64, end)?;
        source.read_at_exact(&mut bytes, entry.offset)?;
        let header = LocalFileHeader::ref_from_bytes(&bytes)
            .map_err(|_| P4kError::ArchiveBounds("invalid local header layout"))?;
        let sig = header.signature;
        if sig != LOCAL_FILE_SIGNATURE && sig != LOCAL_FILE_CIG_SIGNATURE {
            return Err(P4kError::InvalidSignature {
                expected: LOCAL_FILE_SIGNATURE,
                got: sig,
            });
        }
        if header.compression_method != entry.compression_method {
            return Err(P4kError::ArchiveBounds("local and central compression methods differ"));
        }
        let variable_offset = offset;
        offset = checked_end(
            variable_offset,
            u64::from(header.file_name_length) + u64::from(header.extra_field_length),
            end,
        )?;
        if check_metadata {
            validate_local_metadata(source, entry, header, variable_offset)?;
        }
    }
    checked_end(offset, entry.compressed_size, end)?;
    Ok(offset)
}

// Bit 3 denotes a trailing data descriptor, for which the directory supplies
// the sizes. Otherwise the sizes in both headers must agree.
fn validate_local_metadata(
    source: &dyn ReadAt,
    entry: &P4kEntry,
    header: &LocalFileHeader,
    name_offset: u64,
) -> Result<(), P4kError> {
    if header.flags & 1 != 0 && !entry.is_encrypted {
        return Err(P4kError::ArchiveBounds("local header declares encryption"));
    }
    if usize::from(header.file_name_length) != entry.name.len() {
        return Err(P4kError::ArchiveBounds("local and central filenames differ"));
    }
    let mut name = vec![0; entry.name.len()];
    source.read_at_exact(&mut name, name_offset)?;
    for (local, central) in name.into_iter().zip(entry.name.bytes()) {
        if local != central && !(local == b'/' && central == b'\\') {
            return Err(P4kError::ArchiveBounds("local and central filenames differ"));
        }
    }
    if header.flags & 8 != 0 {
        return Ok(());
    }

    let mut compressed = u64::from(header.compressed_size);
    let mut uncompressed = u64::from(header.uncompressed_size);
    let sentinel = u64::from(u32::MAX);
    if compressed == sentinel || uncompressed == sentinel {
        let mut extras = vec![0; header.extra_field_length as usize];
        source.read_at_exact(&mut extras, name_offset + u64::from(header.file_name_length))?;
        let mut extra = SpanReader::new(&extras);
        let mut found = false;
        while extra.remaining() != 0 {
            let tag = extra.read_u16()?;
            let len = usize::from(extra.read_u16()?);
            let data = extra.read_bytes(len)?;
            if tag == 1 {
                let mut sizes = SpanReader::new(data);
                if uncompressed == sentinel {
                    uncompressed = sizes.read_u64()?;
                }
                if compressed == sentinel {
                    compressed = sizes.read_u64()?;
                }
                found = true;
                break;
            }
        }
        if !found {
            return Err(P4kError::ArchiveBounds("missing local ZIP64 sizes"));
        }
    }
    if compressed != entry.compressed_size || uncompressed != entry.uncompressed_size {
        return Err(P4kError::ArchiveBounds("local and central entry sizes differ"));
    }
    Ok(())
}

/// A ZIP directory and its bounded data region, read through one source.
pub struct EmbeddedZip {
    source: Box<dyn ReadAt>,
    entries: Vec<P4kEntry>,
    record_ends: Vec<u64>,
}

impl EmbeddedZip {
    /// Open a standalone ZIP or a ZIP within a host file.
    pub fn open(file: File, base: u64, size: u64) -> Result<Self, P4kError> {
        checked_end(base, size, file.metadata()?.len())?;
        Self::open_source(Box::new(file), base, size)
    }

    /// Open a ZIP that was decoded into memory.
    pub(crate) fn from_bytes(bytes: Vec<u8>) -> Result<Self, P4kError> {
        let size = bytes.len() as u64;
        Self::open_source(Box::new(bytes), 0, size)
    }

    // The caller has checked that `base + size` lies inside the source.
    fn open_source(source: Box<dyn ReadAt>, base: u64, size: u64) -> Result<Self, P4kError> {
        let tail_size = size.min(ZIP_TAIL_BYTES as u64);
        let tail_offset = size - tail_size;
        let mut tail = vec![0; tail_size as usize];
        source.read_at_exact(&mut tail, base + tail_offset)?;
        let loc = locate_central_directory(
            &tail,
            tail_offset,
            |loc| {
                if loc.cd_size > MAX_DIRECTORY_BYTES {
                    return Err(P4kError::ResourceLimit("embedded ZIP directory bytes"));
                }
                Ok(())
            },
            MAX_DIRECTORY_BYTES,
            |offset, bytes| {
                source.read_at_exact(bytes, base + offset)?;
                Ok(())
            },
        )?;

        let directory_start = base + loc.cd_offset;
        let mut directory = vec![0; loc.cd_size as usize];
        source.read_at_exact(&mut directory, directory_start)?;
        let mut reader = SpanReader::new(&directory);
        let max_records = (directory.len() / size_of::<CentralDirHeader>()).min(MAX_ENTRIES);
        let mut entries = Vec::with_capacity(loc.total_entries.min(max_records as u64) as usize);
        // The CryEngine ZIP64 footer can overstate the count. A complete
        // directory boundary is valid even when the count says more remain.
        for _ in 0..loc.total_entries {
            if loc.is_zip64 && reader.remaining() == 0 {
                break;
            }
            if entries.len() == MAX_ENTRIES {
                return Err(P4kError::ResourceLimit("embedded ZIP record count"));
            }
            let mut entry = read_entry(&mut reader, loc.is_zip64)?;
            let header_end = checked_end(entry.offset, size_of::<LocalFileHeader>() as u64, loc.cd_offset)?;
            checked_end(header_end, entry.compressed_size, loc.cd_offset)?;
            entry.offset += base;
            entries.push(entry);
        }
        if reader.remaining() != 0 {
            return Err(P4kError::ArchiveBounds("directory records remain beyond footer count"));
        }

        let mut physical_order: Vec<_> = (0..entries.len()).collect();
        physical_order.sort_unstable_by_key(|&index| entries[index].offset);
        let mut record_ends = vec![0; entries.len()];
        let mut end = directory_start;
        for index in physical_order.into_iter().rev() {
            let start = entries[index].offset;
            if start == end {
                return Err(P4kError::ArchiveBounds("duplicate local ZIP record offset"));
            }
            record_ends[index] = end;
            end = start;
        }
        Ok(Self {
            source,
            entries,
            record_ends,
        })
    }

    pub(crate) fn from_stored_entry(
        file: File,
        entry: &P4kEntry,
        limit: u64,
    ) -> Result<Self, P4kError> {
        if entry.is_encrypted
            || entry.compression_method != 0
            || entry.compressed_size != entry.uncompressed_size
        {
            return Err(P4kError::ArchiveBounds("embedded ZIP must be stored without encryption"));
        }
        let base = payload_offset(&file, entry, limit.min(file.metadata()?.len()), true)?;
        Self::open(file, base, entry.compressed_size)
    }

    /// Entries in central-directory order. Use their index with [Self::read].
    pub fn entries(&self) -> &[P4kEntry] {
        &self.entries
    }

    /// Read one entry, checking the local header and full payload range before
    /// allocating. The caller may impose a smaller decoded-size budget.
    pub fn read(&self, index: usize, output_limit: usize) -> Result<Vec<u8>, P4kError> {
        let entry = self.entries.get(index).ok_or(P4kError::ArchiveBounds("invalid entry index"))?;
        let offset = payload_offset(&*self.source, entry, self.record_ends[index], true)?;
        crate::bounded::read_payload(
            &*self.source,
            entry,
            offset,
            MAX_ENTRY_BYTES as usize,
            output_limit.min(MAX_ENTRY_BYTES as usize),
        )
    }
}
