//! Bounded ZIP footer discovery and central directory framing checks.

use starbreaker_common::SpanReader;
use zerocopy::FromBytes;

use crate::types::{
    CENTRAL_DIR_SIGNATURE, CentralDirHeader, EOCD_MAGIC, EOCD64_SIGNATURE, Eocd64Record,
    EocdRecord, ZIP64_LOCATOR_SIGNATURE, Zip64Locator,
};
use crate::P4kError;

// CIG archives can zero-fill the final 4 KiB block after the ZIP64 comment.
const CIG_ZIP64_BLOCK_BYTES: usize = 4096;
// Read directory headers in batches on seekable sources.
const DIRECTORY_READ_BYTES: usize = 64 * 1024;
const MAX_COMMENT_BYTES: usize = u16::MAX as usize;
const MAX_PADDING_BYTES: usize = CIG_ZIP64_BLOCK_BYTES - 1;
pub(crate) const ZIP_TAIL_BYTES: usize = size_of::<EocdRecord>()
    + MAX_COMMENT_BYTES
    + MAX_PADDING_BYTES
    + size_of::<Eocd64Record>()
    + size_of::<Zip64Locator>();

pub(crate) struct CdLocation {
    pub total_entries: u64,
    pub cd_offset: u64,
    pub cd_size: u64,
    pub is_zip64: bool,
    pub footer_offset: u64,
}

/// Select the nearest valid unpadded footer, or the nearest valid CIG padded
/// footer if no unpadded footer qualifies. Check the full directory framing
/// before selection and share a read budget across all candidates.
pub(crate) fn locate_central_directory(
    data: &[u8],
    tail_offset: u64,
    check_budget: impl Fn(&CdLocation) -> Result<(), P4kError>,
    max_directory_bytes: u64,
    mut read: impl FnMut(u64, &mut [u8]) -> Result<(), P4kError>,
) -> Result<CdLocation, P4kError> {
    let tail_len = data.len().min(ZIP_TAIL_BYTES);
    let tail_offset = tail_offset + (data.len() - tail_len) as u64;
    let data = &data[data.len() - tail_len..];
    let last_offset = data.len().checked_sub(size_of::<EocdRecord>())
        .ok_or(P4kError::EocdNotFound)?;
    let archive_end = tail_offset + data.len() as u64;
    let zero_padding = if archive_end.is_multiple_of(CIG_ZIP64_BLOCK_BYTES as u64) {
        data.iter().rev().take(MAX_PADDING_BYTES).take_while(|&&byte| byte == 0).count()
    } else {
        0
    };

    let mut directory = DirectoryProbe {
        bytes: Vec::new(),
        start: 0,
        // Bound both directory I/O and header checks across the tail scan.
        remaining_work_bytes: 4 * max_directory_bytes.min(archive_end),
    };
    let mut zip64_index = None;
    let mut padded = None;
    let mut invalid = None;
    let first_offset = last_offset.saturating_sub(MAX_COMMENT_BYTES + zero_padding);
    for offset in (first_offset..=last_offset).rev() {
        if !data[offset..].starts_with(&EOCD_MAGIC) {
            continue;
        }
        let record = SpanReader::new_at(data, offset).read_type::<EocdRecord>()?;
        let trailing = last_offset - offset;
        let Some(padding) = trailing.checked_sub(usize::from(record.comment_length)) else {
            continue;
        };
        let is_zip64 = record.is_zip64();
        if padding != 0 && (!is_zip64 || padding > zero_padding || padded.is_some()) {
            continue;
        }

        let candidate = if is_zip64 {
            zip64_location(data, tail_offset, offset, &mut zip64_index)
        } else {
            Ok(CdLocation {
                total_entries: u64::from(record.total_entries),
                cd_offset: u64::from(record.central_directory_offset),
                cd_size: u64::from(record.central_directory_size),
                is_zip64: false,
                footer_offset: tail_offset + offset as u64,
            })
        };
        let candidate = candidate.and_then(|loc| {
            check_budget(&loc)?;
            directory.check(&loc, &mut read)?;
            Ok(loc)
        });
        match candidate {
            Ok(loc) if padding == 0 => return Ok(loc),
            Ok(loc) => padded = Some(loc),
            Err(e @ P4kError::Io(_)) => return Err(e),
            Err(e) => { invalid.get_or_insert(e); }
        }
    }

    padded.ok_or_else(|| invalid.unwrap_or(P4kError::EocdNotFound))
}

struct DirectoryProbe {
    bytes: Vec<u8>,
    start: u64,
    remaining_work_bytes: u64,
}

impl DirectoryProbe {
    fn check(
        &mut self,
        loc: &CdLocation,
        read: &mut impl FnMut(u64, &mut [u8]) -> Result<(), P4kError>,
    ) -> Result<(), P4kError> {
        let invalid = || P4kError::ArchiveBounds("invalid central directory framing");
        let end = loc.cd_offset.checked_add(loc.cd_size).ok_or_else(invalid)?;
        if end > loc.footer_offset
            || (end != loc.footer_offset && (!loc.is_zip64 || loc.cd_size == 0))
        {
            return Err(invalid());
        }

        let header_size = size_of::<CentralDirHeader>() as u64;
        if !loc.is_zip64 && loc.total_entries > loc.cd_size / header_size {
            return Err(invalid());
        }
        let mut offset = loc.cd_offset;
        let mut records = 0;
        while offset < end {
            if records == loc.total_entries || end - offset < header_size {
                return Err(invalid());
            }
            let bytes = self.header(offset, end, read)?;
            let header = CentralDirHeader::ref_from_bytes(bytes).map_err(|_| invalid())?;
            let record_size = header_size
                + u64::from(header.file_name_length)
                + u64::from(header.extra_field_length)
                + u64::from(header.file_comment_length);
            if header.signature != CENTRAL_DIR_SIGNATURE || record_size > end - offset {
                return Err(invalid());
            }
            records += 1;
            offset += record_size;
        }

        // CryEngine ZIP64 archives can overstate the entry count.
        if records != loc.total_entries && (!loc.is_zip64 || records == 0) {
            return Err(invalid());
        }
        Ok(())
    }

    fn header(
        &mut self,
        offset: u64,
        end: u64,
        read: &mut impl FnMut(u64, &mut [u8]) -> Result<(), P4kError>,
    ) -> Result<&[u8], P4kError> {
        let header_size = size_of::<CentralDirHeader>();
        // Charge header work even when candidate ranges overlap in the buffer.
        let cached = offset >= self.start
            && offset + header_size as u64 <= self.start + self.bytes.len() as u64;
        let read_bytes = (end - offset).min(DIRECTORY_READ_BYTES as u64);
        let cost = if cached { header_size as u64 } else { read_bytes };
        self.remaining_work_bytes = self.remaining_work_bytes.checked_sub(cost)
            .ok_or(P4kError::ResourceLimit("ZIP directory candidate work"))?;

        if !cached {
            self.bytes.resize(read_bytes as usize, 0);
            read(offset, &mut self.bytes)?;
            self.start = offset;
        }
        let start = (offset - self.start) as usize;
        Ok(&self.bytes[start..start + header_size])
    }
}

fn zip64_location(
    data: &[u8],
    tail_offset: u64,
    offset: usize,
    index: &mut Option<Zip64Index>,
) -> Result<CdLocation, P4kError> {
    let invalid = || P4kError::ArchiveBounds("invalid ZIP64 footer");
    let locator_limit = offset.checked_sub(size_of::<Zip64Locator>()).ok_or_else(invalid)?;
    let locator_magic = ZIP64_LOCATOR_SIGNATURE.to_le_bytes();
    let locator_offset = if data[locator_limit..].starts_with(&locator_magic) {
        locator_limit
    } else {
        let index = index.get_or_insert_with(|| Zip64Index::new(data));
        let i = index.locators.partition_point(|&start| start <= locator_limit);
        *index.locators.get(i.checked_sub(1).ok_or_else(invalid)?).ok_or_else(invalid)?
    };
    let locator = SpanReader::new_at(data, locator_offset).read_type::<Zip64Locator>()?;
    let record_offset = locator.eocd64_offset.checked_sub(tail_offset)
        .and_then(|relative| usize::try_from(relative).ok())
        .filter(|&start| zip64_record_end(data, start).is_some_and(|end| end <= locator_offset))
        .or_else(|| {
            // CryEngine archives can carry a stale ZIP64 locator. Reuse a
            // tail index so candidate footers cannot trigger repeated scans.
            let index = index.get_or_insert_with(|| Zip64Index::new(data));
            let i = index.records.partition_point(|&(end, _)| end <= locator_offset);
            i.checked_sub(1).map(|i| index.records[i].1)
        })
        .ok_or_else(invalid)?;
    let record = SpanReader::new_at(data, record_offset).read_type::<Eocd64Record>()?;
    Ok(CdLocation {
        total_entries: record.total_entries,
        cd_offset: record.central_directory_offset,
        cd_size: record.central_directory_size,
        is_zip64: true,
        footer_offset: tail_offset + record_offset as u64,
    })
}

fn zip64_record_end(data: &[u8], start: usize) -> Option<usize> {
    let record = SpanReader::new(data.get(start..)?).read_type::<Eocd64Record>().ok()?;
    let prefix = size_of::<u32>() + size_of::<u64>();
    let len = prefix.checked_add(usize::try_from(record.size_of_record).ok()?)?;
    let end = start.checked_add(len)?;
    (record.signature == EOCD64_SIGNATURE
        && len >= size_of::<Eocd64Record>() && end <= data.len()).then_some(end)
}

struct Zip64Index {
    locators: Vec<usize>,
    // Sorted by end offset, with the rightmost complete record start so far.
    records: Vec<(usize, usize)>,
}

impl Zip64Index {
    fn new(data: &[u8]) -> Self {
        let mut locators = Vec::new();
        let mut records = Vec::new();
        for (start, signature) in data.windows(size_of::<u32>()).enumerate() {
            if signature == ZIP64_LOCATOR_SIGNATURE.to_le_bytes() {
                locators.push(start);
            } else if signature == EOCD64_SIGNATURE.to_le_bytes() {
                if let Some(end) = zip64_record_end(data, start) {
                    records.push((end, start));
                }
            }
        }
        records.sort_unstable();
        let mut rightmost = 0;
        for (_, start) in &mut records {
            rightmost = rightmost.max(*start);
            *start = rightmost;
        }
        Self { locators, records }
    }
}
