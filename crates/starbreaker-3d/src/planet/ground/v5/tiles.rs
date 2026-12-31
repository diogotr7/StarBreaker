//! The images of the ground tiles of a tech v5 body: [`tile_files`].
//!
//! The `.eco` files are those of the older ground, but the rule reads other images of a tile: its rock and soil in place of its
//! climate. The game takes the height from the `_elev` image. Some `.eco` files name an older `_displ` file beside it,
//! which has other heights for some tiles (WOR-4842).

use serde::Deserialize;
use starbreaker_p4k::MappedP4k;

use super::super::guid_files::files_by_guid;
use super::super::map::Map;
use super::super::processor::height_part;
use super::super::tiles::{DIRECTORY, IMAGES};
use super::settings::sibling;
use crate::Error;
use crate::planet::images::{height_values, map_values};
use crate::planet::material::image_path;
use crate::planet::{Planet, planet_error};

/// P4k paths of the images of a tile.
pub(super) struct TileFiles {
    height: String,
    data: String,
}

pub(super) struct Tile {
    /// 0 to 1.
    pub height: Map<1>,
    /// The size of the rocks and the amount of soil, 0 to 1.
    pub data: Map<2>,
}

#[derive(Deserialize)]
struct EcoSystem {
    #[serde(rename = "Textures")]
    textures: Textures,
}

#[derive(Deserialize)]
struct Textures {
    #[serde(rename = "elevationTexture")]
    height: String,
    /// Not every tile of the older bodies has it.
    #[serde(rename = "ecoSystemDataTexture")]
    data: Option<String>,
}

/// The files of the tiles of `planet`, by tile number.
pub(super) fn tile_files(p4k: &MappedP4k, planet: &Planet) -> Result<Vec<TileFiles>, Error> {
    let systems = files_by_guid::<EcoSystem>(p4k, DIRECTORY, ".eco")?;
    planet.ground.tiles.iter()
        .map(|guid| {
            let (file, EcoSystem { textures }) = systems.get(guid, &planet.container, "ground tile")?;
            let data = textures.data.as_deref().ok_or_else(|| planet_error(file, "no ecoSystemDataTexture"))?;
            let named = if textures.height.to_ascii_lowercase().ends_with(".r16") { "_displ" } else { "_elev" };
            Ok(TileFiles {
                height: sibling(p4k, file, "elevationTexture", IMAGES, &textures.height, named, "_elev")?,
                data: image_path(p4k, file, "ecoSystemDataTexture", &format!("{IMAGES}/{data}"))?,
            })
        })
        .collect()
}

impl TileFiles {
    pub(super) fn load(&self, p4k: &MappedP4k) -> Result<Tile, Error> {
        let (heights, height_size) = height_values(p4k, &self.height)?;
        let (data, data_size) = map_values(p4k, &self.data)?;
        let heights = heights.into_iter().map(|height| [height_part(height)]).collect();
        Ok(Tile {
            height: Map::repeating(height_size, heights, 0.0).map_err(|reason| planet_error(&self.height, reason))?,
            data: Map::repeating(data_size, data, 0.5).map_err(|reason| planet_error(&self.data, reason))?,
        })
    }
}
