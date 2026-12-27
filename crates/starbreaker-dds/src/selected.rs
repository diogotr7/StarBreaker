//! Indexed split DDS assembly helpers and checked access to retained mip levels.

use std::ops::Range;

use crate::{AlphaMipFormat, AlphaMipLayout, DdsError, DdsFile, DdsHeader, ReadSibling};

pub(crate) struct NumberedSiblings(Vec<(String, usize)>);

impl NumberedSiblings {
    // CryEngine's numbered split files are ordered from largest to smallest.
    fn suffixes(channel: &str) -> impl Iterator<Item = String> + '_ {
        (1..=8).rev().map(move |n| format!(".{n}{channel}"))
    }

    pub(crate) fn probe(reader: &dyn ReadSibling, channel: &str) -> Self {
        Self(
            Self::suffixes(channel)
                .filter_map(|suffix| {
                    let len = reader.sibling_len(&suffix)?;
                    Some((suffix, len))
                })
                .collect(),
        )
    }

    pub(crate) fn largest_len(&self) -> Option<usize> {
        self.0.first().map(|(_, len)| *len)
    }

    pub(crate) fn initial_mips(
        reader: &dyn ReadSibling,
        channel: &str,
        index: Option<&Self>,
    ) -> Vec<Vec<u8>> {
        match index {
            Some(index) => vec![Vec::new(); index.0.len()],
            None => Self::suffixes(channel)
                .filter_map(|suffix| reader.read_sibling(&suffix))
                .collect(),
        }
    }

    pub(crate) fn fill(
        &self,
        reader: &dyn ReadSibling,
        levels: Range<usize>,
        mips: &mut [Vec<u8>],
    ) -> Option<Vec<usize>> {
        let mut omitted = Vec::new();
        for (level, (suffix, len)) in self.0.iter().enumerate() {
            if levels.contains(&level) {
                let bytes = reader.read_sibling(suffix)?;
                if bytes.len() != *len {
                    return None;
                }
                mips[level] = bytes;
            } else {
                omitted.push(level);
            }
        }
        Some(omitted)
    }
}

/// Split DDS with original mip indices and potentially omitted numbered payloads.
pub struct SelectedDds {
    dds: DdsFile,
    omitted_colour: Vec<usize>,
    omitted_alpha: Vec<usize>,
}

impl SelectedDds {
    pub(crate) fn new(dds: DdsFile, omitted_colour: Vec<usize>, omitted_alpha: Vec<usize>) -> Self {
        Self { dds, omitted_colour, omitted_alpha }
    }

    pub(crate) fn complete(dds: DdsFile) -> Self {
        Self::new(dds, Vec::new(), Vec::new())
    }

    pub fn header(&self) -> &DdsHeader {
        &self.dds.header
    }

    pub fn mip_count(&self) -> usize {
        self.dds.mip_count()
    }

    pub fn alpha_mip_count(&self) -> usize {
        self.dds.alpha_mip_data.len()
    }

    pub fn dimensions(&self, mip: usize) -> (u32, u32) {
        self.dds.dimensions(mip)
    }

    pub fn is_srgb(&self) -> bool {
        self.dds.is_srgb()
    }

    pub fn alpha_mip_layout_for_mip(&self, mip: usize) -> Option<AlphaMipLayout> {
        self.dds.alpha_mip_layout_for_mip(mip)
    }

    pub fn alpha_mip_format_for_mip(&self, mip: usize) -> Option<AlphaMipFormat> {
        if self.omitted_alpha.contains(&mip) {
            return None;
        }
        self.dds.alpha_mip_format_for_mip(mip)
    }

    pub fn decode_rgba(&self, mip: usize) -> Result<Vec<u8>, DdsError> {
        if self.omitted_colour.contains(&mip) {
            return Err(DdsError::MipOmitted(mip));
        }
        self.dds.decode_rgba(mip)
    }

    pub fn decode_alpha_mip(&self, mip: usize) -> Result<Vec<u8>, DdsError> {
        if self.omitted_alpha.contains(&mip) {
            return Err(DdsError::MipOmitted(mip));
        }
        self.dds.decode_alpha_mip(mip)
    }

    /// Write the selected chain from the requested mip to its end.
    pub fn write_package_dds(&self, mip: u32, alpha: bool) -> Option<Vec<u8>> {
        let (count, omitted) = if alpha {
            (self.alpha_mip_count(), &self.omitted_alpha)
        } else {
            (self.mip_count(), &self.omitted_colour)
        };
        let first = (mip as usize).min(count.checked_sub(1)?);
        if omitted.iter().any(|&level| level >= first) {
            return None;
        }
        crate::package::write_package_dds(&self.dds, mip, alpha)
    }

    /// Write a complete colour DDS, with an error if any colour mip was omitted.
    pub fn to_dds(&self) -> Result<Vec<u8>, DdsError> {
        if let Some(&level) = self.omitted_colour.first() {
            return Err(DdsError::MipOmitted(level));
        }
        Ok(self.dds.to_dds())
    }
}

#[cfg(test)]
mod tests;
