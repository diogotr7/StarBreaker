//! The files of the ground tiles of a body: [`tile_files`].
//!
//! The planet data names a tile by the GUID of an `.eco` file, a JSON text that names the images of the tile.

use std::collections::HashMap;

use rayon::prelude::*;
use serde::Deserialize;
use starbreaker_p4k::MappedP4k;

use super::map::Map;
use super::processor::Footing;
use crate::Error;
use crate::planet::images::{map_values, read_dds};
use crate::planet::material::image_path;
use crate::planet::{Planet, planet_error};

/// Where the `.eco` files are.
const DIRECTORY: &str = r"data\libs\ecosystems\";
/// What the names in them are relative to.
const IMAGES: &str = "textures/planets/terrain";
/// Bytes of a texel of a height image.
const HEIGHT_BYTES: u64 = 2;

/// P4k paths of the images of a tile.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct TileFiles {
    height: String,
    climate: String,
    normal: String,
    spawn_mask: String,
}

/// The images of a tile.
pub(super) struct Tile {
    /// 0 to 1.
    pub height: Map<1>,
    /// Humidity and temperature, 0 to 1.
    pub climate: Map<2>,
    /// The part of the normal along the second axis of the mapping, then the part along the first.
    pub normal: Map<2>,
    pub footing: Footing,
}

#[derive(Deserialize)]
struct EcoSystem {
    #[serde(rename = "GUID")]
    guid: String,
    #[serde(rename = "Textures")]
    textures: Textures,
}

#[derive(Deserialize)]
struct Textures {
    #[serde(rename = "elevationTexture")]
    height: String,
    #[serde(rename = "ecoSystemClimateTexture")]
    climate: String,
    #[serde(rename = "ecoSystemNormalTexture")]
    normal: String,
    #[serde(rename = "ObjectPresetSpawnMask")]
    spawn_mask: String,
}

/// The files of the tiles of `planet`, by tile number.
pub(super) fn tile_files(p4k: &MappedP4k, planet: &Planet) -> Result<Vec<TileFiles>, Error> {
    let files: Vec<_> = p4k.entries().iter()
        .filter(|entry| {
            let name = entry.name.to_ascii_lowercase();
            name.starts_with(DIRECTORY) && name.ends_with(".eco")
        })
        .collect();
    let systems = files.into_par_iter()
        .map(|entry| {
            let text = p4k.read(entry).map_err(|error| planet_error(&entry.name, error))?;
            let system: EcoSystem = serde_json::from_slice(&text).map_err(|error| planet_error(&entry.name, error))?;
            Ok((system.guid.to_ascii_lowercase(), (entry.name.as_str(), system.textures)))
        })
        .collect::<Result<HashMap<_, _>, Error>>()?;
    planet.ground.tiles.iter()
        .map(|guid| {
            let (file, textures) = systems.get(&guid.to_ascii_lowercase())
                .ok_or_else(|| planet_error(&planet.container, format!("no .eco file has the GUID {guid} of a ground tile")))?;
            let image = |field: &str, name: &str| image_path(p4k, file, field, &format!("{IMAGES}/{name}"));
            Ok(TileFiles {
                height: image("elevationTexture", &textures.height)?,
                climate: image("ecoSystemClimateTexture", &textures.climate)?,
                normal: image("ecoSystemNormalTexture", &textures.normal)?,
                spawn_mask: image("ObjectPresetSpawnMask", &textures.spawn_mask)?,
            })
        })
        .collect()
}

impl TileFiles {
    /// Texels across the height image. The file has no header: the size of the file gives it.
    pub(super) fn height_size(&self, p4k: &MappedP4k) -> Result<u32, Error> {
        let entry = p4k.entry_case_insensitive(&self.height).ok_or_else(|| planet_error(&self.height, "not in the game data"))?;
        square(entry.uncompressed_size).ok_or_else(|| {
            planet_error(&self.height, format!("{} bytes are not a square image of 16 bits", entry.uncompressed_size))
        })
    }

    pub(super) fn load(&self, p4k: &MappedP4k) -> Result<Tile, Error> {
        let size = self.height_size(p4k)?;
        let bytes = p4k.read_file(&self.height).map_err(|error| planet_error(&self.height, error))?;
        let heights = bytes.as_chunks::<2>().0.iter()
            .map(|value| [f32::from(u16::from_be_bytes(*value)) / f32::from(u16::MAX)])
            .collect();
        let (climate, climate_size) = map_values(p4k, &self.climate)?;
        let image = read_dds(p4k, &self.normal)?;
        let normal = image.decode_signed_bc5_to_float_rg(0).map_err(|error| planet_error(&self.normal, error))?
            .ok_or_else(|| planet_error(&self.normal, "the normal map is not BC5 with two signed channels"))?;
        Ok(Tile {
            height: Map::repeating([size; 2], heights, 0.0).map_err(|reason| planet_error(&self.height, reason))?,
            climate: Map::repeating(climate_size, climate, 0.5).map_err(|reason| planet_error(&self.climate, reason))?,
            normal: Map::repeating(image.dimensions(0).into(), normal.as_chunks::<2>().0.to_vec(), 0.5)
                .map_err(|reason| planet_error(&self.normal, reason))?,
            footing: Footing::load(p4k, &self.climate, &self.spawn_mask)?,
        })
    }
}

/// The side of a square image of `bytes` bytes.
fn square(bytes: u64) -> Option<u32> {
    let side = (bytes / HEIGHT_BYTES).isqrt();
    (side > 0 && side * side * HEIGHT_BYTES == bytes).then(|| u32::try_from(side).ok()).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_size_of_a_height_image_comes_from_its_bytes() {
        // The two sizes in the game, then half a texel, a texel too many and no image.
        assert_eq!([8_388_608, 2_097_152, 8_388_607, 8_388_610, 0].map(square), [Some(2048), Some(1024), None, None, None]);
    }
}
