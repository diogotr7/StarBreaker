//! The colour tables that the game uses for a body seen from far away and for ground at some distance: [`far_colors`] and
//! [`middle_colors`].
//!
//! The planet data has no such tables. The game makes them from the near table: each entry of the colour
//! tables has an object preset (plants, rocks), and an `.opr` file with a cover over 0 puts its colour in
//! place of the ground. The two tables have another colour of the preset.
//!
//! The rule gives every byte of the tables in two GPU frames, all mips of microTech and of Daymar (WOR-4742, WOR-4847).

use std::collections::{HashMap, HashSet};

use rayon::prelude::*;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use starbreaker_gfx::uimesh_look::linear_to_srgb;
use starbreaker_p4k::MappedP4k;

use super::{ColorMip, ColorTable, Planet, planet_error};
use crate::Error;

/// Where the `.opr` files are.
const DIRECTORY: &str = r"data\libs\objectpresets\";
/// The GUID of an entry with no object preset.
pub(super) const NO_PRESET: &str = "00000000-0000-0000-0000-000000000000";

/// The object preset of each entry of the colour tables.
#[derive(Debug, Clone, PartialEq)]
pub struct ObjectPresets {
    /// `uniqueObjectPresetsGUIDs`: each is the `GUID` of an `.opr` file.
    pub guids: Vec<String>,
    /// `objectPresetLUT`: rows of places in `guids`.
    pub table: Vec<Vec<u8>>,
}

/// An `.opr` file: its GUID, and what the caller reads of the rest.
#[derive(Deserialize)]
struct ObjectPreset<T> {
    #[serde(rename = "GUID")]
    guid: String,
    #[serde(flatten)]
    rest: T,
}

#[derive(Deserialize)]
struct Covers {
    /// Linear RGB, and how much of the ground it covers.
    color: [f32; 4],
    #[serde(rename = "colorGround")]
    ground: [f32; 4],
}

/// The far colour table of `planet`, with as many mips as its near table. The fourth value of a texel is
/// the cover, not the gloss.
pub fn far_colors(p4k: &MappedP4k, planet: &Planet) -> Result<ColorTable, Error> {
    covered_colors(p4k, planet, |preset| preset.color)
}

/// The table that the game mixes into the near one from `MidLUTDist` on, like that of [`far_colors`].
pub fn middle_colors(p4k: &MappedP4k, planet: &Planet) -> Result<ColorTable, Error> {
    covered_colors(p4k, planet, |preset| preset.ground)
}

fn covered_colors(p4k: &MappedP4k, planet: &Planet, cover_of: impl Fn(&Covers) -> [f32; 4]) -> Result<ColorTable, Error> {
    let lacks = |reason: String| planet_error(&planet.container, reason);
    let ObjectPresets { guids, table } = &planet.object_presets;
    let near = &planet.near_colors.mips[0];
    if table.len() != near.size || table.iter().any(|row| row.len() != near.size) {
        return Err(lacks(format!("objectPresetLUT is not {0} x {0}, the size of nearColorGlossLUT", near.size)));
    }
    let presets = table.iter().flatten()
        .map(|place| {
            let guid = guids.get(usize::from(*place))
                .ok_or_else(|| lacks(format!("objectPresetLUT has {place}, but there are {} object presets", guids.len())))?;
            Ok((guid != NO_PRESET).then(|| guid.to_ascii_lowercase()))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let colors: HashMap<_, Covers> = read_presets(p4k, &presets.iter().flatten().map(String::as_str).collect())?;

    let texels = near.texels.iter().zip(&presets)
        .map(|(&[red, green, blue, _], preset)| {
            let Some(guid) = preset else { return Ok([red, green, blue, 0]) };
            let [r, g, b, cover] = colors.get(guid).map(&cover_of)
                .ok_or_else(|| lacks(format!("no .opr file has the GUID {guid} of an object preset")))?;
            // `as` drops the fraction, as the game does.
            Ok(if cover > 0.0 { [srgb_byte(r), srgb_byte(g), srgb_byte(b), (cover * 255.0) as u8] } else { [red, green, blue, 0] })
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let mut mips = vec![ColorMip { size: near.size, texels }];
    while mips.len() < planet.near_colors.mips.len() {
        mips.push(half(&mips[mips.len() - 1]));
    }
    Ok(ColorTable { mips })
}

/// The object presets `wanted`, by GUID in lower case. A file that is not there is not in the map.
pub(super) fn read_presets<T: DeserializeOwned + Send>(p4k: &MappedP4k, wanted: &HashSet<&str>) -> Result<HashMap<String, T>, Error> {
    if wanted.is_empty() {
        return Ok(HashMap::new());
    }
    // The GUID is only inside the file.
    let files: Vec<_> = p4k.entries().iter()
        .filter(|entry| {
            let name = entry.name.to_ascii_lowercase();
            name.starts_with(DIRECTORY) && name.ends_with(".opr")
        })
        .collect();
    let presets = files.into_par_iter()
        .map(|entry| {
            let text = p4k.read(entry).map_err(|error| planet_error(&entry.name, error))?;
            let preset: ObjectPreset<T> = serde_json::from_slice(&text).map_err(|error| planet_error(&entry.name, error))?;
            Ok((preset.guid.to_ascii_lowercase(), preset.rest))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    Ok(presets.into_iter().filter(|(guid, _)| wanted.contains(guid.as_str())).collect())
}

/// The next mip: the mean of 4 texels. The game takes it of the sRGB bytes, not of the light, and drops the fraction.
fn half(level: &ColorMip) -> ColorMip {
    let size = level.size / 2;
    let texels = (0..size * size)
        .map(|index| {
            let first = index / size * 2 * level.size + index % size * 2;
            let four = [first, first + 1, first + level.size, first + level.size + 1].map(|texel| level.texels[texel]);
            std::array::from_fn(|channel| (four.iter().map(|texel| u16::from(texel[channel])).sum::<u16>() / 4) as u8)
        })
        .collect();
    ColorMip { size, texels }
}

/// `linear` as an sRGB byte, without its fraction.
fn srgb_byte(linear: f32) -> u8 {
    (linear_to_srgb(linear) * 255.0) as u8
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::super::tests::{SURFACE, archive, body, body_json};
    use super::*;
    use crate::planet::find_planet;

    /// A body with the object presets `Plants` (it covers the ground), `Stones` (it does not) and `GONE` (no file).
    fn far(change: impl Fn(&mut Value)) -> Result<ColorTable, Error> {
        table(far_colors, change)
    }

    fn table(rule: fn(&MappedP4k, &Planet) -> Result<ColorTable, Error>, change: impl Fn(&mut Value)) -> Result<ColorTable, Error> {
        let mut json = body_json();
        json["data"]["General"]["uniqueObjectPresetsGUIDs"] = json!([NO_PRESET, "Plants", "stones", "GONE"]);
        json["data"]["objectPresetLUT"] = json!([[1, 2], [0, 0]]);
        change(&mut json["data"]);
        let preset = |guid: &str, color: [f32; 4]| json!({ "GUID": guid, "color": color, "colorGround": [color[1], color[0], 0.0, color[3] / 2.0] }).to_string().into_bytes();
        let archive = archive(&[
            (r"Data\System\Test\moon1.socpak", body(&json)),
            (r"Data\Textures\Moon\surface.mtl", crate::test_xml::encode(SURFACE)),
            (r"Data\Textures\Moon\odd_splat_name.dds", vec![0]),
            (r"Data\Textures\Moon\s.dds", vec![0]),
            (r"Data\Textures\Moon\h.dds", vec![0]),
            (r"Data\Libs\ObjectPresets\PU\a.opr", preset("plants", [0.9, 0.5, 0.0, 0.65])),
            (r"Data\Libs\ObjectPresets\b.opr", preset("stones", [1.0, 1.0, 1.0, 0.0])),
        ]);
        rule(&archive.p4k, &find_planet(&archive.p4k, "moon1").unwrap())
    }

    #[test]
    fn a_preset_with_a_cover_puts_its_color_in_place_of_the_ground() {
        assert_eq!(far(|_| ()).unwrap().mips, [
            // By hand: 0.9 is 243.4 in sRGB, 0.5 is 187.5, and 0.65 is 165.75. No preset with a cover has a
            // channel of 1, so the byte that the game makes of it is not known.
            ColorMip { size: 2, texels: vec![[243, 187, 0, 165], [4, 5, 6, 0], [8, 9, 10, 0], [12, 13, 14, 0]] },
            // The means are 66.75, 53.5, 7.5 and 41.25. The mip of the file is not used.
            ColorMip { size: 1, texels: vec![[66, 53, 7, 41]] },
        ]);
        // The other colour of the same preset: 0.325 is 82.875.
        assert_eq!(table(middle_colors, |_| ()).unwrap().mips[0].texels, [[187, 243, 0, 82], [4, 5, 6, 0], [8, 9, 10, 0], [12, 13, 14, 0]]);
    }

    #[test]
    fn a_mip_is_the_mean_of_its_own_four_texels() {
        let level = ColorMip { size: 4, texels: (0..16).map(|value| [value * 4, 0, 0, 0]).collect() };
        // Texels 0, 1, 4 and 5 of the 16, then 2, 3, 6 and 7, and so on.
        assert_eq!(half(&level), ColorMip { size: 2, texels: [10, 18, 42, 50].map(|red| [red, 0, 0, 0]).to_vec() });
    }

    #[test]
    fn a_preset_that_is_not_there_is_an_error() {
        let refused = |table: Value| far(|data| data["objectPresetLUT"] = table.clone()).unwrap_err().to_string();
        assert_eq!(refused(json!([[0, 0], [0, 3]])), r"Data\System\Test\moon1.socpak: no .opr file has the GUID gone of an object preset");
        assert!(refused(json!([[0, 0], [0, 4]])).ends_with("objectPresetLUT has 4, but there are 4 object presets"));
        assert!(refused(json!([[0, 0]])).ends_with("objectPresetLUT is not 2 x 2, the size of nearColorGlossLUT"));
    }
}
