//! The radar holograms of `scene.blend`: [`HoloVolumes::plan`], the port of the add-on's
//! `importer/holo_volumes.py` and `holo_volume_utils.py`, which have the engine's rules.
//!
//! A `Sphere3D` map display has no screen mesh. The engine builds its hologram at the helper
//! of the UI binding. Here, as in the add-on, it is one card under the empty of that helper,
//! with the material of the export's card sidecar, which shows the image of the binding.
//!
//! When one card needs something that the exporter cannot give, it writes no card at all: the
//! add-on then makes them all, as before.

use std::collections::HashSet;

use glam::{DMat3, DMat4, DVec3};
use serde::Deserialize;
use serde_json::Value;
use starbreaker_blend::{IdPropValue, PtrAlloc};
use starbreaker_nodes::{Canvas, MeshObject, Shape, HIDE_SHADOW, PROP_HOLO_VOLUME_ID};

use super::object_frame::ObjectFrame;
use super::package_files::Package;
use super::scene_library_blend_path;
use super::material_source::CardSource;
use super::scene_materials::SceneMaterials;
use super::scene_ui::{has_pilot_view_owner, PILOT_VIEW_PROPERTY};
use crate::error::Error;

const SPHERE3D: &str = "Sphere3D";
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
/// The `gAMA` chunk that the exporter writes for linear values (1.0).
const GAMMA_ONE: u32 = 100_000;

/// The empty of a node of an asset.
pub(super) struct HelperEmpty<'a> {
    pub(super) ptr: u64,
    pub(super) name: String,
    /// The entity of its scene instance.
    pub(super) entity: &'a str,
    pub(super) is_interior: bool,
}

/// The holograms of one `scene.blend`.
#[derive(Default)]
pub(super) struct HoloVolumes {
    /// The datablocks of the objects, meshes and materials.
    pub(super) blocks: Vec<u8>,
    /// The address of each object, and whether it is in the interior collection.
    pub(super) objects: Vec<(u64, bool)>,
    /// A glow of a card has no emission sampling: only the add-on can read its picture.
    pub(super) has_unknown_glow: bool,
}

#[derive(Deserialize)]
struct Entity {
    #[serde(default)]
    entity_name: String,
    #[serde(default)]
    ui_bindings: Option<Vec<Value>>,
}

#[derive(Deserialize)]
struct Binding {
    helper_name: Option<String>,
    generated_image_path: Option<String>,
    holo_volume: Option<HoloVolume>,
    #[serde(default)]
    default_state_is_off: Option<bool>,
    #[serde(default)]
    owner_visibility_tags: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct HoloVolume {
    frame_type: Option<String>,
    radius: Option<f64>,
    position: Option<[f64; 3]>,
    /// X, Y, Z of the engine's `Ang3`, in degrees.
    orientation_deg: Option<[f64; 3]>,
    card_material_sidecar: Option<String>,
}

/// One card that can be written.
struct Card<'a> {
    helper: &'a HelperEmpty<'a>,
    helper_name: String,
    image_path: String,
    image: PngImage,
    radius: f64,
    frame: DMat4,
    source: CardSource,
    is_off: bool,
    pilot_view_only: bool,
}

impl HoloVolumes {
    /// `None`: the add-on makes the holograms of this package.
    pub(super) fn plan(
        ptrs: &mut PtrAlloc, package: &Package, materials: &mut SceneMaterials, helpers: &[HelperEmpty],
    ) -> Result<Option<Self>, Error> {
        // All cards are read before the first one is made: what is made goes to the file.
        let cards = match cards(package, helpers) {
            Ok(cards) => cards,
            Err(reason) => {
                log::info!("[blend] the add-on makes the radar holograms: {reason}");
                return Ok(None);
            }
        };
        let mut made = Self::default();
        let mut names = HashSet::new();
        for card in cards {
            let name = free_name(&mut names, &card.helper_name);
            let canvas = Canvas {
                path: &scene_library_blend_path(package.name, &card.image_path),
                color_space: card.image.color_space,
                card_id: &card.helper_name,
            };
            let mut material = materials.card(ptrs, package, &card.source, canvas).map_err(Error::Other)?;
            if let Err(reason) = materials.sample_card(ptrs, package, &mut material) {
                log::info!("[blend] the add-on sets the emission sampling: {reason}");
                made.has_unknown_glow = true;
            }
            let material_ptr = ptrs.alloc();
            material.write(&mut made.blocks, &format!("SB Holo Volume {name}"), material_ptr)?;
            let mut properties = vec![(PROP_HOLO_VOLUME_ID.to_string(), IdPropValue::String(card.helper_name.clone()))];
            for (set, property) in [
                (card.is_off, "starbreaker_ui_default_state_is_off"),
                (card.pilot_view_only, PILOT_VIEW_PROPERTY),
            ] {
                if set {
                    properties.push((property.to_string(), IdPropValue::Bool(true)));
                }
            }
            let frame = ObjectFrame::from_matrix(card.frame);
            let object = MeshObject {
                name: &format!("holo_{name}"),
                shape: Shape::HoloCard,
                vertex_scale: [card.radius as f32, (card.radius / card.image.aspect) as f32, 1.0],
                material: material_ptr,
                parent: card.helper.ptr,
                location: frame.location,
                rotation: frame.rotation,
                scale: frame.scale,
                // The card is light, not a surface.
                hidden_from: HIDE_SHADOW,
                wire: false,
                properties,
            };
            made.objects.push((object.write(ptrs, &mut made.blocks), card.helper.is_interior));
        }
        if !made.objects.is_empty() {
            log::info!("[blend] scene.blend has {} radar holograms", made.objects.len());
        }
        Ok(Some(made))
    }
}

/// `base`, or `base.001` and up when a datablock has it (Blender's rule for a new datablock).
pub(super) fn free_name(used: &mut HashSet<String>, base: &str) -> String {
    let numbered = (1..).map(|number| format!("{base}.{number:03}"));
    let mut names = std::iter::once(base.to_string()).chain(numbered);
    let name = names.find(|name| !used.contains(name)).expect("the numbers do not end");
    used.insert(name.clone());
    name
}

/// The cards of the package. A binding with no helper of its own gives none, as in the add-on.
fn cards<'a>(package: &Package, helpers: &'a [HelperEmpty<'a>]) -> Result<Vec<Card<'a>>, String> {
    let scene = &package.scene;
    let children = scene.get("children").and_then(Value::as_array).into_iter().flatten();
    let mut cards = Vec::new();
    for entity in scene.get("root_entity").into_iter().chain(children) {
        let entity = Entity::deserialize(entity).map_err(|error| format!("scene.json: {error}"))?;
        for binding in entity.ui_bindings.into_iter().flatten().filter(|binding| binding.is_object()) {
            let binding = Binding::deserialize(binding).map_err(|error| format!("UI binding of {}: {error}", entity.entity_name))?;
            if let Some(card) = card(package, helpers, &entity.entity_name, binding)? {
                cards.push(card);
            }
        }
    }
    Ok(cards)
}

fn card<'a>(package: &Package, helpers: &'a [HelperEmpty<'a>], entity: &str, binding: Binding) -> Result<Option<Card<'a>>, String> {
    let filled = |text: Option<String>| text.filter(|text| !text.is_empty());
    let Some(holo) = binding.holo_volume.filter(|holo| holo.frame_type.as_deref() == Some(SPHERE3D)) else { return Ok(None) };
    let (Some(helper_name), Some(image_path), Some(radius)) =
        (filled(binding.helper_name), filled(binding.generated_image_path), holo.radius.filter(|radius| *radius > 0.0))
    else {
        return Ok(None);
    };
    let mut found = helpers.iter().filter(|helper| helper.entity == entity && is_helper(&helper.name, &helper_name));
    let (Some(helper), None) = (found.next(), found.next()) else {
        log::warn!("[blend] no hologram for {entity} {helper_name}: it has not exactly one helper");
        return Ok(None);
    };
    let image = package.files.bytes(&image_path).ok_or_else(|| format!("{image_path} is not in the export"))?;
    let image = PngImage::read(&image).ok_or_else(|| format!("{image_path} is no PNG file"))?;
    let sidecar = filled(holo.card_material_sidecar).ok_or("a hologram has no card material")?;
    let source = CardSource::read(package, &sidecar).map_err(|reason| format!("card material {sidecar}: {reason}"))?;
    let [x, y, z] = holo.orientation_deg.unwrap_or_default().map(f64::to_radians);
    let rotation = DMat3::from_rotation_z(z) * DMat3::from_rotation_y(y) * DMat3::from_rotation_x(x);
    Ok(Some(Card {
        helper,
        helper_name,
        image_path,
        image,
        radius,
        frame: DMat4::from_translation(DVec3::from(holo.position.unwrap_or_default())) * DMat4::from_mat3(rotation),
        source,
        is_off: binding.default_state_is_off == Some(true),
        pilot_view_only: has_pilot_view_owner(binding.owner_visibility_tags.iter().flatten().map(String::as_str)),
    }))
}

/// `is_helper_object` of the add-on, for the names of `scene_source_empty_name`:
/// `{instance}_{index}_{node}`, with `_NNN` when the node's name is taken.
fn is_helper(name: &str, helper: &str) -> bool {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    let is_node = |name: &str| {
        let Some(prefix) = name.strip_suffix(helper) else { return false };
        prefix.is_empty()
            || prefix.strip_suffix('_').and_then(|prefix| prefix.rsplit_once('_')).is_some_and(|(instance, index)| !instance.is_empty() && digits(index))
    };
    is_node(name) || name.rsplit_once('_').is_some_and(|(name, number)| number.len() == 3 && digits(number) && is_node(name))
}

/// What a card or a palette must know of its image.
pub(super) struct PngImage {
    /// Width by height.
    aspect: f64,
    /// The name that Blender has for the encoding of the pixels (`image_encoding.py`).
    pub(super) color_space: &'static str,
}

impl PngImage {
    /// `None`: no PNG file, or one with no size.
    pub(super) fn read(png: &[u8]) -> Option<Self> {
        let mut rest = png.strip_prefix(PNG_SIGNATURE)?;
        let number = |bytes: &[u8], at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
        let mut aspect = None;
        let mut color_space = "sRGB";
        // The size is the first chunk. The mark is before the pixels.
        while let Some(length) = number(rest, 0) {
            let kind = rest.get(4..8)?;
            let data = rest.get(8..8 + length as usize)?;
            match kind {
                b"IHDR" => {
                    let (width, height) = (number(data, 0)?, number(data, 4)?);
                    aspect = (width > 0 && height > 0).then(|| f64::from(width) / f64::from(height));
                }
                b"gAMA" => {
                    if number(data, 0) == Some(GAMMA_ONE) {
                        color_space = "Linear Rec.709";
                    }
                    break;
                }
                b"sRGB" | b"IDAT" | b"IEND" => break,
                _ => {}
            }
            // The length, the kind and the checksum.
            rest = rest.get(12 + length as usize..)?;
        }
        Some(Self { aspect: aspect?, color_space })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_helper_is_found_by_the_name_of_its_empty() {
        for name in ["Radar_Helper", "Dash_12_Radar_Helper", "Dash_Pilot_0_Radar_Helper_001"] {
            assert!(is_helper(name, "Radar_Helper"), "{name}");
        }
        for name in ["Dash_Radar_Helper", "Dash_0_Old_Radar_Helper", "Dash_0_Radar_Helper_1", "_0_Radar_Helper", "Radar"] {
            assert!(!is_helper(name, "Radar_Helper"), "{name}");
        }
    }

    #[test]
    fn a_png_gives_its_shape_and_the_mark_of_the_exporter() {
        let chunk = |kind: &[u8], data: &[u8]| [&(data.len() as u32).to_be_bytes(), kind, data, &[0; 4]].concat();
        let size = [&640u32.to_be_bytes()[..], &320u32.to_be_bytes(), &[8, 6, 0, 0, 0]].concat();
        let png = |mark: Vec<u8>| [PNG_SIGNATURE, &chunk(b"IHDR", &size), &mark, &chunk(b"IDAT", b"xy")].concat();
        for (mark, color_space) in [
            (vec![], "sRGB"),
            (chunk(b"sRGB", &[0]), "sRGB"),
            (chunk(b"gAMA", &GAMMA_ONE.to_be_bytes()), "Linear Rec.709"),
            (chunk(b"gAMA", &45_455u32.to_be_bytes()), "sRGB"),
        ] {
            let image = PngImage::read(&png(mark)).unwrap();
            assert_eq!((image.aspect, image.color_space), (2.0, color_space));
        }
        assert!(PngImage::read(b"no image").is_none());
    }
}
