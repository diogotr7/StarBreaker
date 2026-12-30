//! The sea of a body as the game draws it from far: [`Sea::load`]. It is ice ([`FrozenSea`]) or water ([`WaterSea`]).
//!
//! The ground is `(height map - fNegativeOffsetWorld) * fScaleH` metres over the radius of the body (shader
//! `PlanetTerrain`, `QueryTerrainHeight`), and the sea lies at `OceanRadius`. So the sea is where the height map is
//! under [`Sea::level`]. The game adds the height of the local ground tiles, which this package does not have.
//!
//! The rule of water is that of the shader `PlanetOcean`, checked against a GPU frame of Hurston (WOR-4697);
//! `starbreaker-nodes`, `planet_water.rs`, has it. Here are the numbers of the `.mtl`. The second colour of the water
//! is not read: its weight comes from the ocean tiles and was 0 in that frame.
//!
//! The rule of ice is that of the shader `FrozenOcean` (`PlanetOceanZPassPS`), checked against a GPU frame of
//! microTech (WOR-4665):
//!
//! * The sea is ice with snow on it. The snow comes from a mask and a noise ([`super::sea_snow`]).
//! * More than a kilometre away the shader has no cracks, no small waves and no gloss map: what is
//!   left are the values of the `.mtl`.
//!
//! From orbit the game does not stream the images of the sea in: it has only the levels of the `.dds`
//! file and of its first numbered part. In the GPU frame the mask of microTech, 2048 texels wide, is
//! bound with 32 x 32. [`resident_level`] is that level.

use starbreaker_dds::{DdsFile, ReadSibling};
use starbreaker_p4k::MappedP4k;

use super::images::{colors, read_dds};
use super::material::{authored_color, image_path};
use super::sea_snow::SnowRule;
use super::{Ocean, Planet, planet_error};
use crate::Error;
use crate::mtl::SubMaterial;
use crate::pipeline::{P4kSiblingReader, load_mtl_with_reason};

/// The shader of a frozen sea. Its slots are below.
const FROZEN_SHADER: &str = "FrozenOcean";
const SNOW_MASK_SLOT: &str = "TexSlot7";
const SNOW_COLOR_SLOT: &str = "TexSlot11";
const NOISE_SLOT: &str = "TexSlot12";

/// The shader of a sea of water.
const WATER_SHADER: &str = "PlanetOcean";
/// With this flag the shader takes the reflectance from the `.mtl` and bends the light in another way.
const OTHER_LIQUID: &str = "ALLOW_NON_WATER_OPTICS";
/// `ShorelineDistanceFalloff` is in kilometres of depth.
const METRES_PER_FALLOFF: f32 = 1000.0;

/// The sea of a body.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Sea {
    /// The sea is where the height map (0 to 1) is under this.
    pub level: f64,
    pub look: SeaLook,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum SeaLook {
    Ice(FrozenSea),
    Water(WaterSea),
}

impl Sea {
    /// `None` for a body with no sea.
    pub(super) fn load(p4k: &MappedP4k, planet: &Planet) -> Result<Option<Self>, Error> {
        let Some(ocean) = &planet.ocean else { return Ok(None) };
        let path = ocean.material.as_str();
        let set = load_mtl_with_reason(p4k, path).map_err(|reason| planet_error(path, reason))?;
        let [material] = set.materials.as_slice() else {
            return Err(planet_error(path, format!("expected one material, found {}", set.materials.len())));
        };
        let look = match (ocean.frozen, material.shader.as_str()) {
            (true, FROZEN_SHADER) => SeaLook::Ice(FrozenSea::load(p4k, path, material)?),
            (false, WATER_SHADER) => SeaLook::Water(WaterSea::of(material).map_err(|reason| planet_error(path, reason))?),
            (frozen, shader) => return Err(planet_error(path, format!("a sea of {} with the shader {shader}", if frozen { "ice" } else { "water" }))),
        };
        Ok(Some(Self { level: sea_level(planet, ocean), look }))
    }
}

/// A sea of water.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct WaterSea {
    /// The colour where the depth is 0, linear.
    pub shore: [f32; 3],
    /// The colour of deep water, linear.
    pub deep: [f32; 3],
    /// From this depth on, in metres, the water has the colour `deep`.
    pub full_depth: f32,
}

impl WaterSea {
    fn of(material: &SubMaterial) -> Result<Self, String> {
        if material.string_gen_mask.split('%').any(|flag| flag.eq_ignore_ascii_case(OTHER_LIQUID)) {
            return Err(format!("a sea with %{OTHER_LIQUID}, whose rule is not known"));
        }
        let [falloff] = parameter::<1>(material, "ShorelineDistanceFalloff")?;
        if falloff <= 0.0 {
            return Err(format!("ShorelineDistanceFalloff is {falloff}"));
        }
        Ok(Self {
            shore: parameter(material, "WaterShorelineTintColor")?,
            deep: authored_color(material, "Diffuse")?,
            full_depth: falloff * METRES_PER_FALLOFF,
        })
    }
}

/// What one part of the sea looks like.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct SeaPart {
    pub albedo: [f32; 3],
    pub reflectance: [f32; 3],
    pub smoothness: f32,
}

/// A frozen sea.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct FrozenSea {
    /// Ice with no snow.
    pub ice: SeaPart,
    /// The colour of the ice where some snow lies on it. The shader goes to it with the snow.
    pub ice_under_snow: [f32; 3],
    pub snow: SeaPart,
    pub snow_rule: SnowRule,
    /// P4k path of the mask of the snow.
    pub snow_mask: String,
}

impl FrozenSea {
    /// `path` is that of the `.mtl`.
    fn load(p4k: &MappedP4k, path: &str, material: &SubMaterial) -> Result<Self, Error> {
        let number = |name: &str| parameter::<1>(material, name).map(|[value]| value).map_err(|reason| planet_error(path, reason));
        let color = |name: &str| parameter::<3>(material, name).map_err(|reason| planet_error(path, reason));
        let authored = |name: &str| authored_color(material, name).map_err(|reason| planet_error(path, reason));
        let image = |slot: &str| {
            let texture = material.texture_slots.iter().find(|texture| texture.slot.eq_ignore_ascii_case(slot))
                .ok_or_else(|| planet_error(path, format!("no image in {slot}")))?;
            image_path(p4k, path, slot, &texture.path)
        };

        let specular = authored("Specular")?;
        let part = |albedo, name: &str| {
            let reflectance: [f32; 3] = color(&format!("{name}SpecularColor"))?;
            Ok::<_, Error>(SeaPart {
                albedo,
                reflectance: std::array::from_fn(|channel| reflectance[channel] * specular[channel]),
                smoothness: (1.0 - number(&format!("{name}Roughness"))?) * material.shininess / 255.0,
            })
        };
        let snow_mask = image(SNOW_MASK_SLOT)?;
        Ok(Self {
            ice: part(color("DistanceOceanColor")?, "Ice")?,
            ice_under_snow: authored("Diffuse")?,
            snow: part(snow_color(mean_color(p4k, &image(SNOW_COLOR_SLOT)?)?, color("SnowTintColor")?, number("SnowTintColorBlending")?), "Snow")?,
            snow_rule: SnowRule {
                mask: resident_values(p4k, &snow_mask)?,
                small_noise: mean_color(p4k, &image(NOISE_SLOT)?)?[0],
                octaves: number("SnowMaskNoiseIteration")?.max(1.0) as u32,
                threshold: number("SnowMaskThreshold")?,
                falloff: number("SnowMaskFalloff")?,
            },
            snow_mask,
        })
    }
}

/// The value of the height map at the sea.
fn sea_level(planet: &Planet, ocean: &Ocean) -> f64 {
    f64::from(planet.height_negative_offset) + f64::from(ocean.radius_offset) / f64::from(planet.height_scale)
}

/// The numbers of the parameter `name` of the `.mtl`.
fn parameter<const N: usize>(material: &SubMaterial, name: &str) -> Result<[f32; N], String> {
    let parameter = material.public_params.iter().find(|parameter| parameter.name == name).ok_or_else(|| format!("no {name}"))?;
    parameter.value.split(',')
        .map(|number| number.trim().parse().ok())
        .collect::<Option<Vec<f32>>>()
        .and_then(|numbers| numbers.try_into().ok())
        .ok_or_else(|| format!("{name} is '{}'", parameter.value))
}

/// The colour of the snow: half of it (`blending`) is an overlay of the image on the tint. The shader
/// makes the image linear for the overlay only.
fn snow_color(image: [f32; 3], tint: [f32; 3], blending: f32) -> [f32; 3] {
    std::array::from_fn(|channel| {
        let (under, tint) = (crate::pipeline::palette::srgb_to_linear(image[channel]), tint[channel]);
        let overlay = if under < 0.5 { 2.0 * under * tint } else { 2.0 * (under + tint - under * tint) - 1.0 };
        image[channel] + (overlay - image[channel]) * blending
    })
}

/// The largest level that the game has loaded of an image it does not stream: that of the part `.1`. Each
/// part has one level, the last part the largest, and the `.dds` file has those under the part `.1`.
fn resident_level(parts: &dyn ReadSibling) -> usize {
    let parts = (1..).take_while(|part| parts.sibling_len(&format!(".{part}")).is_some()).count();
    // An image in one file has all its levels there.
    parts.saturating_sub(1)
}

/// The first channel of the resident level, with the width and the height of it.
fn resident_values(p4k: &MappedP4k, path: &str) -> Result<([usize; 2], Vec<f32>), Error> {
    let image = read_dds(p4k, path)?;
    let level = resident_level(&P4kSiblingReader { p4k, base_path: path.to_owned() });
    if image.is_srgb() {
        return Err(planet_error(path, "the mask is a colour image; its values must be linear"));
    }
    let (width, height) = image.dimensions(level);
    let texels = image.decode_rgba(level).map_err(|error| planet_error(path, error))?;
    Ok(([width as usize, height as usize], texels.as_chunks::<4>().0.iter().map(|[value, ..]| f32::from(*value) / 255.0).collect()))
}

/// The mean of an image that repeats every few metres: from far the game reads its smallest level.
fn mean_color(p4k: &MappedP4k, path: &str) -> Result<[f32; 3], Error> {
    let image: DdsFile = read_dds(p4k, path)?;
    let smallest = image.mip_count().checked_sub(1).ok_or_else(|| planet_error(path, "the image has no levels"))?;
    let texels = image.decode_rgba(smallest).map_err(|error| planet_error(path, error))?;
    let texels = colors(texels.as_chunks::<4>().0, image.is_srgb());
    let texels = texels.as_chunks::<3>().0;
    Ok(std::array::from_fn(|channel| texels.iter().map(|color| color[channel]).sum::<f32>() / texels.len() as f32))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The parts `.1` to `.n` of an image.
    struct Parts(usize);

    impl ReadSibling for Parts {
        fn read_sibling(&self, suffix: &str) -> Option<Vec<u8>> {
            let part: usize = suffix.strip_prefix('.')?.parse().ok()?;
            (1..=self.0).contains(&part).then(Vec::new)
        }
    }

    #[test]
    fn the_first_part_of_the_mask_is_loaded_with_its_file() {
        // The mask of microTech: 2048 texels, 7 parts. A GPU frame of the game has it bound with 32 x 32 texels (WOR-4665).
        assert_eq!(2048 >> resident_level(&Parts(7)), 32);
        assert_eq!(resident_level(&Parts(0)), 0, "an image in one file has all its levels there");
    }

    #[test]
    fn the_snow_of_microtech_has_the_colour_of_the_game_frame() {
        // 0.870 is the mean of the image. The frame has 0.821 on most of the sea (WOR-4665).
        let snow = snow_color([0.87; 3], [0.577_580_57; 3], 0.5);
        assert!(snow.iter().all(|channel| (channel - 0.8206).abs() < 1e-3), "{snow:?}");
        // Under one half the overlay is a product: linear(0.5) = 0.21404.
        assert!((snow_color([0.5; 3], [0.25; 3], 1.0)[0] - 0.107_02).abs() < 1e-4);
        assert_eq!(snow_color([0.5; 3], [0.25; 3], 0.0), [0.5; 3]);
    }
}
