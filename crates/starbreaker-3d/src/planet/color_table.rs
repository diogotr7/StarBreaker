//! A colour table of a planet: RGB and gloss by climate, with the game's mips.
//!
//! [`ColorTable::from_levels`] checks the shape that the JSON gives: levels
//! `mip0`, `mip1`, ... without a gap, each square and half as wide as the last.

use std::collections::BTreeMap;

use serde::Serialize;
use serde::ser::{SerializeStruct, Serializer};

use super::ale::Level;

#[derive(Debug, Clone, PartialEq)]
pub struct ColorTable {
    /// Largest level first.
    pub mips: Vec<ColorMip>,
}

/// One square level.
#[derive(Debug, Clone, PartialEq)]
pub struct ColorMip {
    pub size: usize,
    /// RGB and gloss, row by row in the order of the file.
    pub texels: Vec<[u8; 4]>,
}

impl ColorTable {
    pub(super) fn from_levels(mut levels: BTreeMap<String, Level>) -> Result<Self, String> {
        let mut mips: Vec<ColorMip> = Vec::with_capacity(levels.len());
        for index in 0..levels.len() {
            let name = format!("mip{index}");
            let rows = levels.remove(&name).ok_or_else(|| format!("no {name}"))?;
            let size = rows.len();
            if size == 0 || rows.iter().any(|row| row.len() != size) {
                return Err(format!("{name} is not square"));
            }
            if let Some(last) = mips.last().filter(|last| last.size != size * 2) {
                return Err(format!("{name} is {size} wide after a level of {}", last.size));
            }
            mips.push(ColorMip { size, texels: rows.concat() });
        }
        if mips.is_empty() {
            return Err("no levels".into());
        }
        Ok(Self { mips })
    }
}

/// The shape only: the texels go into an image, not into a report.
impl Serialize for ColorTable {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut table = serializer.serialize_struct("ColorTable", 1)?;
        table.serialize_field("mip_sizes", &self.mips.iter().map(|mip| mip.size).collect::<Vec<_>>())?;
        table.end()
    }
}
