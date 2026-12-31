//! The terrain material of a planet and the global maps its slots name.
//!
//! Map names are not regular, so [`SurfaceMaterial::load`] follows the texture
//! slots of the `.mtl`. [`image_path`] and [`material_path`] turn an authored
//! path into the P4k path of a file that exists, or into an error that names
//! the file and the field with the bad path.

use serde::Serialize;
use starbreaker_p4k::MappedP4k;

use super::planet_error;
use crate::Error;
use crate::mtl::SubMaterial;
use crate::pipeline::{datacore_path_to_p4k, load_mtl_with_reason, texture_p4k_path};

/// Slots of the `PlanetTerrain` and `Planetterrainv5` shaders.
const SPLAT_SLOT: &str = "TexSlot3";
const CLIMATE_SLOT: &str = "TexSlot4";
const OFFSET_SLOT: &str = "TexSlot6";
const HEIGHT_SLOT: &str = "TexSlot8";
/// `MidLUTDist` of a material that writes none: the default of the shader `PlanetTerrain`.
const MIDDLE_COLORS_FROM: f32 = 80.0;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SurfaceMaterial {
    /// P4k path of the `.mtl`.
    pub path: String,
    pub shader: String,
    pub specular: [f32; 3],
    /// P4k path of the climate map.
    pub climate_map: String,
    /// P4k path of the splat map.
    pub splat_map: String,
    /// P4k path of the height map.
    pub height_map: String,
    /// P4k path of the map that shifts the ground tiles. Only a body with the hemisphere mapping has none.
    pub offset_map: Option<String>,
    /// `MidLUTDist`: the metres from the camera where the middle colour table starts to show.
    pub middle_colors_from: Option<f32>,
}

impl SurfaceMaterial {
    /// `file` is the planet data that names the material `authored`.
    pub(super) fn load(p4k: &MappedP4k, file: &str, authored: &str) -> Result<Self, Error> {
        let path = material_path(p4k, file, "sMaterialTerrainPlanet", authored)?;
        let material = &terrain_material(p4k, file, &path)?;
        let optional_map = |slot: &str| {
            material.texture_slots.iter()
                .find(|texture| texture.slot.eq_ignore_ascii_case(slot) && !texture.is_virtual)
                .map(|texture| image_path(p4k, &path, slot, &texture.path))
                .transpose()
        };
        let map = |slot: &str| optional_map(slot)?.ok_or_else(|| planet_error(&path, format!("no image in {slot}")));
        Ok(Self {
            shader: material.shader.clone(),
            specular: authored_color(material, "Specular").map_err(|reason| planet_error(&path, reason))?,
            climate_map: map(CLIMATE_SLOT)?,
            splat_map: map(SPLAT_SLOT)?,
            height_map: map(HEIGHT_SLOT)?,
            offset_map: optional_map(OFFSET_SLOT)?,
            middle_colors_from: material.public_param("MidLUTDist")
                .map(|value| value.parse().map_err(|_| planet_error(&path, format!("MidLUTDist is '{value}'"))))
                .transpose()?,
            path,
        })
    }

    /// The metres from the camera between which the middle colour table comes in (`GetAlbedo_V4`).
    pub(super) fn middle_colors_fade(&self) -> [f64; 2] {
        let start = f64::from(self.middle_colors_from.unwrap_or(MIDDLE_COLORS_FROM));
        [start, start * 1.5]
    }
}

/// The one material in the `.mtl` at the P4k path `path`, which `file` names.
pub(super) fn terrain_material(p4k: &MappedP4k, file: &str, path: &str) -> Result<SubMaterial, Error> {
    let mut set = load_mtl_with_reason(p4k, path).map_err(|reason| planet_error(file, reason))?;
    match set.materials.len() {
        1 => Ok(set.materials.remove(0)),
        count => Err(planet_error(path, format!("expected one material, found {count}"))),
    }
}

/// The authored colour `name`. The fields of `SubMaterial` have a default for a material
/// that writes none.
pub(super) fn authored_color(material: &SubMaterial, name: &str) -> Result<[f32; 3], String> {
    let authored = material.authored_attributes.iter()
        .find(|attribute| attribute.name == name)
        .ok_or_else(|| format!("no {name}"))?;
    authored.value.split(',')
        .map(|channel| channel.trim().parse().ok())
        .collect::<Option<Vec<f32>>>()
        .and_then(|channels| channels.try_into().ok())
        .ok_or_else(|| format!("{name} is '{}'", authored.value))
}

pub(super) fn image_path(p4k: &MappedP4k, file: &str, field: &str, authored: &str) -> Result<String, Error> {
    existing(p4k, file, field, authored, &texture_p4k_path(authored))
}

/// The game leaves the extension out in some places.
pub(super) fn material_path(p4k: &MappedP4k, file: &str, field: &str, authored: &str) -> Result<String, Error> {
    let mut path = datacore_path_to_p4k(authored);
    if !path.to_ascii_lowercase().ends_with(".mtl") {
        path.push_str(".mtl");
    }
    existing(p4k, file, field, authored, &path)
}

fn existing(p4k: &MappedP4k, file: &str, field: &str, authored: &str, path: &str) -> Result<String, Error> {
    p4k.entry_case_insensitive(path)
        .map(|entry| entry.name.clone())
        .ok_or_else(|| planet_error(file, format!("{field} names '{authored}', which is not in the game data")))
}
