//! The materials whose shader has no graph by design: [`HandMade`].
//!
//! The owner excluded some shader families from the translation ([`EXCLUDED_FAMILIES`]): sky, water,
//! beams, particles, planets and the debug shaders. Their material is made by hand, from what the
//! record says. This is the port of the reading side of `_build_principled_material`
//! (`importer/builders.py`), `importer/glow_surfaces.py` and `importer/missing_data.py` in the
//! add-on; `starbreaker-nodes` makes the nodes.
//!
//! [`HandMade::read`] is total over the excluded families: a glow for the template `effects`, else a
//! Principled surface. A record of any other family with no graph is missing data ([`REFUSED`]).

use serde_json::{Map, Value};
use starbreaker_blend::node_tree::NodeTree;
use starbreaker_blend::PtrAlloc;
use starbreaker_nodes::{Alpha, GlowKind, GlowSurface, HandMadeSurface, Library, Palette, Roughness, TextureFile};

use super::decal_rules::has_token;
use super::holo_volumes::PngImage;
use super::material_template::{culls_back, has_feature, Template};
use super::package_files::{text, Package};
use super::scene_library_blend_path;

/// `EXCLUDED_FAMILIES` in the add-on's `importer/missing_data.py`. A family that is not here and has
/// no graph is missing data. "" is a material with no family.
pub(super) const EXCLUDED_FAMILIES: [&str; 32] = [
    "Sky", "SkyHDR", "Starfield", "CubemapBackdrop.General",
    "Water", "WaterDecal", "WaterVolume", "Waterfall", "RaindropOccluder",
    "PlanetTerrain", "PlanetTerrainV5", "PlanetOcean", "FrozenOcean",
    "GeometryBeam", "LightBeam.LightBeam", "TemplBeamProc", "Laser_projectile",
    "Particles", "Particleimposter", "VFX_Transparent", "SpaceDust",
    "Common.Cloud", "DistanceClouds", "DistanceNebula", "VolumeObject",
    "Ping", "PingCIG", "MeshDataDebug", "SdfDebugDraw", "ReferenceImage", "UpscaleHalfRes", "",
];
/// The cause of a material of another family with no graph (`MISSING_DATA_REFUSED`).
pub(super) const REFUSED: &str = "refused";
/// `NO_GRAPH_REASON` in `importer/translated.py`.
pub(super) const NO_GRAPH_REASON: &str = "the package has no graph for this material";

/// The roles of the textures (`templates.py`).
const BASE_COLOR_ROLES: [&str; 4] = ["base_color", "alternate_base_color", "diffuse", "decal_sheet"];
const NORMAL_ROLES: [&str; 1] = ["normal_gloss"];
const ROUGHNESS_ROLES: [&str; 1] = ["roughness"];
const MASK_ROLES: [&str; 5] = ["wear_mask", "pattern_mask", "stencil", "tint_palette_decal", "hal_control"];
const HEIGHT_ROLES: [&str; 1] = ["height"];
const OPACITY_ROLES: [&str; 1] = ["opacity"];
const TEXTURE_LISTS: [&str; 3] = ["texture_slots", "direct_textures", "derived_textures"];
/// The slot of a stencil map.
const STENCIL_SLOT: &str = "TexSlot7";
/// The colour space of a colour file with no mark of its own.
const COLOR_SPACE: &str = "sRGB";

pub(super) fn is_excluded_family(record: &Map<String, Value>) -> bool {
    let family = text(record, "shader_family").unwrap_or_default();
    EXCLUDED_FAMILIES.iter().any(|excluded| excluded.eq_ignore_ascii_case(family))
}

/// A material of an excluded family.
pub(super) enum HandMade<'r> {
    Surface { surface: HandMadeSurface<'static>, tint: Option<&'r str> },
    Glow(GlowSurface<'r>),
}

impl<'r> HandMade<'r> {
    /// An error: a file that the record names is not in the export, or a value is no number.
    pub(super) fn read(package: &Package, record: &'r Map<String, Value>, template: Template, has_palette: bool) -> Result<Self, String> {
        let cull_back = culls_back(record);
        let read = Read { package, record };
        if template.key == "effects" {
            return Ok(Self::Glow(GlowSurface { casts_no_shadow: template.casts_no_shadow, cull_back, ..read.glow()? }));
        }
        let surface = HandMadeSurface { casts_no_shadow: template.casts_no_shadow, cull_back, ..read.surface(template)? };
        let tint = has_palette.then(|| read.tint(surface.base_color.is_some())).flatten();
        Ok(Self::Surface { surface, tint })
    }

    /// The nodes. `palette`: the one of the slot.
    pub(super) fn tree(self, library: &mut Library, ptrs: &mut PtrAlloc, palette: Option<Palette>) -> NodeTree {
        match self {
            Self::Surface { surface, tint } => library.surface_tree(ptrs, &HandMadeSurface { tint: palette.zip(tint), ..surface }),
            Self::Glow(glow) => library.glow_surface_tree(ptrs, &glow),
        }
    }
}

struct Read<'p, 'r> {
    package: &'p Package<'p>,
    record: &'r Map<String, Value>,
}

impl<'r> Read<'_, 'r> {
    fn surface(&self, template: Template) -> Result<HandMadeSurface<'static>, String> {
        // `uses_alpha` and `uses_emission` of the template. An excluded family gets no template with
        // more than these three (`template`).
        let (has_alpha, has_relief) = (["decal_stencil", "parallax_pom"].contains(&template.key), template.key == "parallax_pom");
        let base_color = self.with_role(&BASE_COLOR_ROLES).or_else(|| self.of_layer(|layer| text(layer, "diffuse_export_path")));
        let height = self.with_role(&HEIGHT_ROLES);
        let relief = (height.is_some() || has_relief).then(|| height.or_else(|| self.with_role(&MASK_ROLES)));
        Ok(HandMadeSurface {
            base_color: self.color(base_color)?,
            alpha: if has_alpha { self.alpha(template, base_color)? } else { None },
            roughness: self.roughness()?,
            normal: self.data(self.with_role(&NORMAL_ROLES).or_else(|| self.of_layer(|layer| text(layer, "normal_export_path"))))?,
            relief: relief.map(|height| self.data(height)).transpose()?,
            glows: has_relief,
            ..HandMadeSurface::default()
        })
    }

    /// `_alpha_source_socket`.
    fn alpha(&self, template: Template, base_color: Option<&str>) -> Result<Option<Alpha>, String> {
        let is_stencil = |texture: &&Map<String, Value>| text(texture, "slot") == Some(STENCIL_SLOT) && text(texture, "role") == Some("stencil");
        let has_stencil = template.key == "decal_stencil" && has_feature(self.record, "has_stencil_map");
        let stencil = has_stencil.then(|| self.textures().filter(is_stencil).find_map(export_path)).flatten();
        if let Some(file) = self.color(stencil)? {
            return Ok(Some(Alpha::Alpha(file)));
        }
        if let Some(file) = self.data(self.with_role(&OPACITY_ROLES))? {
            return Ok(Some(Alpha::Color(file)));
        }
        Ok(self.color(base_color)?.map(Alpha::Alpha))
    }

    /// `_roughness_group_source_socket`.
    fn roughness(&self) -> Result<Option<Roughness>, String> {
        let of_layer = |layer: &'r Map<String, Value>| {
            let texture = layer.get("roughness_texture").and_then(Value::as_object).and_then(export_path);
            texture.or_else(|| text(layer, "roughness_export_path"))
        };
        if let Some(file) = self.data(self.with_role(&ROUGHNESS_ROLES).or_else(|| self.of_layer(of_layer)))? {
            return Ok(Some(Roughness::Green(file)));
        }
        let of_layers = self.layers().flat_map(|layer| objects(layer, "texture_slots"));
        let is_smoothness = |texture: &&Map<String, Value>| text(texture, "alpha_semantic") == Some("smoothness");
        let smoothness = self.textures().chain(of_layers).filter(is_smoothness).find_map(export_path);
        Ok(self.data(smoothness)?.map(Roughness::Smoothness))
    }

    /// The palette channel that tints the surface: the one of the material, else the first of its
    /// layers. With no channel the palette colours only a surface that has no texture.
    fn tint(&self, has_texture: bool) -> Option<&'r str> {
        let channel = |value: &'r Value| value.as_object().filter(|channel| !channel.is_empty()).map(|channel| text(channel, "name").unwrap_or_default());
        let routing = self.record.get("palette_routing").and_then(Value::as_object);
        let of_material = routing.and_then(|routing| channel(routing.get("material_channel")?));
        let of_binding = || routing.into_iter().flat_map(|routing| objects(routing, "layer_channels")).find_map(|binding| channel(binding.get("channel")?));
        let of_layer = || self.layers().find_map(|layer| channel(layer.get("palette_channel")?));
        of_material.or_else(of_binding).or_else(of_layer).or((!has_texture).then_some("primary"))
    }

    fn glow(&self) -> Result<GlowSurface<'r>, String> {
        let is_ping = text(self.record, "shader_family").is_some_and(|family| family.eq_ignore_ascii_case("ping"));
        let is_additive = has_token(self.record, &["ADDITIVE_BLENDING"]);
        let kind = if is_ping { GlowKind::Ping } else { GlowKind::VfxTransparent { is_additive } };
        let authored = self.record.get("public_params").and_then(Value::as_object);
        let parameters = kind.parameters().iter().map(|(name, declared)| {
            let value = authored.and_then(|authored| authored.get(*name)).map_or(Some(*declared), number);
            Ok((*name, value.ok_or_else(|| format!("parameter `{name}` is no number"))?))
        });
        let textures = objects(self.record, "texture_slots").filter_map(|texture| Some((text(texture, "slot")?, export_path(texture)?)));
        let mut files = Vec::new();
        for (slot, path) in textures.filter(|(slot, _)| kind.slots().contains(slot)) {
            files.extend(self.color(Some(path))?.map(|file| (slot, file)));
        }
        files.reverse(); // the first texture of a slot counts
        Ok(GlowSurface {
            kind,
            parameters: parameters.collect::<Result<_, String>>()?,
            diffuse: self.authored_color("Diffuse"),
            specular: self.authored_color("Specular"),
            emissive: self.authored_color("Emissive"),
            opacity: self.authored_number("Opacity")?,
            glow: self.authored_number("Glow")?,
            textures: files.into_iter().collect(),
            casts_no_shadow: false,
            cull_back: false,
        })
    }

    /// The values of an attribute of the game's material.
    fn authored(&self, name: &str) -> impl Iterator<Item = &'r Value> {
        objects(self.record, "authored_attributes").filter(move |attribute| text(attribute, "name") == Some(name)).filter_map(|attribute| attribute.get("value"))
    }

    fn authored_number(&self, name: &str) -> Result<Option<f64>, String> {
        self.authored(name).next().map(|value| number(value).ok_or_else(|| format!("attribute `{name}` is no number"))).transpose()
    }

    fn authored_color(&self, name: &str) -> Option<[f64; 3]> {
        self.authored(name).find_map(|value| {
            let parts: Vec<f64> = value.as_str()?.split(',').take(3).map(|part| part.trim().parse().ok()).collect::<Option<_>>()?;
            parts.try_into().ok()
        })
    }

    fn textures(&self) -> impl Iterator<Item = &'r Map<String, Value>> {
        TEXTURE_LISTS.into_iter().flat_map(|list| objects(self.record, list))
    }

    fn layers(&self) -> impl Iterator<Item = &'r Map<String, Value>> {
        objects(self.record, "layer_manifest")
    }

    /// `first_texture_export`.
    fn with_role(&self, roles: &[&str]) -> Option<&'r str> {
        self.textures().filter(|texture| roles.contains(&text(texture, "role").unwrap_or_default())).find_map(export_path)
    }

    fn of_layer(&self, path: impl Fn(&'r Map<String, Value>) -> Option<&'r str>) -> Option<&'r str> {
        self.layers().filter_map(path).find(|path| !path.is_empty())
    }

    fn file(&self, path: Option<&str>) -> Result<Option<String>, String> {
        let Some(path) = path else { return Ok(None) };
        if !self.package.files.has(path) {
            return Err(format!("texture: no file {path}"));
        }
        Ok(Some(scene_library_blend_path(self.package.name, path)))
    }

    fn data(&self, path: Option<&str>) -> Result<Option<TextureFile>, String> {
        Ok(self.file(path)?.map(TextureFile::data))
    }

    fn color(&self, path: Option<&str>) -> Result<Option<TextureFile>, String> {
        let Some(name) = self.file(path)? else { return Ok(None) };
        let image = path.and_then(|path| self.package.files.bytes(path)).and_then(|png| PngImage::read(&png));
        Ok(Some(TextureFile { path: name, color_space: image.map_or(COLOR_SPACE, |image| image.color_space) }))
    }
}

fn export_path(texture: &Map<String, Value>) -> Option<&str> {
    text(texture, "export_path").filter(|path| !path.is_empty())
}

fn objects<'r>(record: &'r Map<String, Value>, field: &str) -> impl Iterator<Item = &'r Map<String, Value>> + use<'r> {
    record.get(field).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_object)
}

/// A number, or the text of one.
fn number(value: &Value) -> Option<f64> {
    value.as_f64().or_else(|| value.as_str()?.trim().parse().ok())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    /// A family that is only in one of the two lists would be hand-made on one side and missing
    /// data on the other.
    #[test]
    fn the_excluded_families_are_those_of_the_add_on() {
        let source = include_str!("../../../../../blender_addon/starbreaker_addon/runtime/importer/missing_data.py");
        let (_, list) = source.split_once("EXCLUDED_FAMILIES: frozenset[str] = frozenset({").expect("the list of the add-on");
        let (list, _) = list.split_once("})").expect("the end of the list");
        let of_add_on: BTreeSet<&str> = list.split('"').skip(1).step_by(2).collect();
        assert_eq!(BTreeSet::from(EXCLUDED_FAMILIES), of_add_on);
    }
}
