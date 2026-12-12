//! The inputs of the character preview's tint bake ([`super::preview_tint`]):
//! the shader facts and the textures.
//!
//! - [`ShaderFacts`]: the binding tables (which material slot a shader
//!   texture reads), and each family's parameter defaults and texture
//!   declarations from the game's decoded shader source, by flags; a
//!   submaterial's parameters ([`ShaderFacts::params`]) and the texture a
//!   shader texture reads, an empty slot reading the engine default.
//! - [`Image`]: a texture as linear RGBA ([`load_image`]), and
//!   [`encode_srgb`] back to an sRGB PNG.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use starbreaker_dds::DdsFile;
use starbreaker_p4k::MappedP4k;
use starbreaker_shadercache::defaults::{TextureDeclarations, param_defaults, texture_declarations};
use starbreaker_shadercache::{ShaderPak, cfxb, hlsl};
use starbreaker_shadergraph::binding::{Table, declaration_default, tables};

use super::preview_tint::{Params, saturate};
use crate::mtl::SubMaterial;
use crate::pipeline::{P4kSiblingReader, datacore_path_to_p4k, encode_png_rgba, tag_png_color_encoding};

/// A texture as linear RGBA (an sRGB file decoded to linear).
pub(crate) struct Image {
    pub w: u32,
    pub h: u32,
    pub px: Vec<[f32; 4]>,
}

impl Image {
    /// The texel at the place of pixel `(x, y)` of a `w` × `h` image.
    pub(super) fn at(&self, x: u32, y: u32, w: u32, h: u32) -> [f32; 4] {
        let sx = ((x as u64 * self.w as u64) / w as u64) as u32;
        let sy = ((y as u64 * self.h as u64) / h as u64) as u32;
        self.px[(sy.min(self.h - 1) * self.w + sx.min(self.w - 1)) as usize]
    }

    pub(super) fn mean(&self) -> [f32; 4] {
        let mut sum = [0.0f64; 4];
        for p in &self.px {
            for i in 0..4 {
                sum[i] += p[i] as f64;
            }
        }
        sum.map(|s| (s / self.px.len().max(1) as f64) as f32)
    }
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn linear_to_srgb(c: f32) -> f32 {
    if c < 0.0031308 { 12.92 * c } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

/// Read the texture `path` (a `.tif` names its `.dds`) at `mip`.
pub(super) fn load_image(p4k: &MappedP4k, path: &str, mip: u32) -> Option<Image> {
    let dds_path = path.strip_suffix(".tif").map(|b| format!("{b}.dds")).unwrap_or_else(|| path.to_owned());
    let p4k_path = datacore_path_to_p4k(&dds_path);
    let bytes = p4k.read(p4k.entry_case_insensitive(&p4k_path)?).ok()?;
    let dds = DdsFile::from_split(&bytes, &P4kSiblingReader { p4k, base_path: p4k_path }).ok()?;
    let mip = (mip as usize).min(dds.mip_count().saturating_sub(1));
    let (w, h) = dds.dimensions(mip);
    let rgba = dds.decode_rgba(mip).ok()?;
    let srgb = dds.is_srgb();
    let px = rgba
        .chunks_exact(4)
        .map(|c| {
            let f = |v: u8| v as f32 / 255.0;
            let rgb = |v: u8| if srgb { srgb_to_linear(f(v)) } else { f(v) };
            [rgb(c[0]), rgb(c[1]), rgb(c[2]), f(c[3])]
        })
        .collect();
    Some(Image { w, h, px })
}

/// A linear RGBA image as an sRGB PNG.
pub(super) fn encode_srgb(w: u32, h: u32, px: &[[f32; 4]]) -> Option<Vec<u8>> {
    let byte = |v: f32| (saturate(v) * 255.0).round() as u8;
    let rgba = px.iter().flat_map(|p| [byte(linear_to_srgb(p[0])), byte(linear_to_srgb(p[1])), byte(linear_to_srgb(p[2])), byte(p[3])]).collect();
    encode_png_rgba(w, h, rgba).map(|png| tag_png_color_encoding(png, true))
}

/// The shader facts that the tint reads: the binding tables, and each
/// family's parameter defaults and texture declarations by flags.
pub(crate) struct ShaderFacts {
    pak: Option<ShaderPak>,
    tables: Vec<Table>,
    decoded: HashMap<String, Option<String>>,
    families: HashMap<(String, BTreeSet<String>), (BTreeMap<String, Vec<f32>>, TextureDeclarations)>,
}

impl ShaderFacts {
    pub(crate) fn open(p4k: &MappedP4k) -> Self {
        let pak = ShaderPak::open_in_mapped(p4k).map_err(|e| log::warn!("preview tint: no shader cache ({e})")).ok();
        let tables = tables().map_err(|e| log::warn!("preview tint: binding tables: {e}")).unwrap_or_default();
        ShaderFacts { pak, tables, decoded: HashMap::new(), families: HashMap::new() }
    }

    fn source(&mut self, stem: &str) -> Option<String> {
        if let Some(known) = self.decoded.get(stem) {
            return known.clone();
        }
        let text = self.pak.as_ref().and_then(|pak| {
            let bin = cfxb::parse(&pak.read_shader_bin(stem).ok()?).ok()?;
            hlsl::decode(&bin).ok()
        });
        self.decoded.insert(stem.to_owned(), text.clone());
        text
    }

    fn family(&mut self, family: &str, flags: &BTreeSet<String>) -> &(BTreeMap<String, Vec<f32>>, TextureDeclarations) {
        let key = (family.to_owned(), flags.clone());
        if !self.families.contains_key(&key) {
            // Decode every file the walk asks for first: the walk takes a
            // plain function.
            let mut texts: HashMap<String, Option<String>> = HashMap::new();
            loop {
                let missing: std::cell::RefCell<Vec<String>> = Default::default();
                let sources = |stem: &str| match texts.get(stem) {
                    Some(t) => t.clone(),
                    None => {
                        missing.borrow_mut().push(stem.to_owned());
                        None
                    }
                };
                let defaults = param_defaults(family, &sources, flags);
                let declarations = texture_declarations(family, &sources, flags);
                let missing = missing.into_inner();
                if missing.is_empty() {
                    let defaults = defaults.map(|d| d.into_iter().map(|(n, p)| (n, p.values)).collect()).unwrap_or_default();
                    self.families.insert(key.clone(), (defaults, declarations.unwrap_or_default()));
                    break;
                }
                for stem in missing {
                    let text = self.source(&stem);
                    texts.insert(stem, text);
                }
            }
        }
        &self.families[&key]
    }

    /// The parameters of `sub`: the shader's defaults with its flags, then
    /// the material's own values.
    pub(crate) fn params(&mut self, sub: &SubMaterial, flags: &BTreeSet<String>) -> Params {
        let mut out = self.family(&sub.shader, flags).0.clone();
        for p in &sub.public_params {
            if let Some(v) = p.value.split(',').map(|s| s.trim().parse::<f32>().ok()).collect::<Option<Vec<f32>>>() {
                out.insert(p.name.clone(), v);
            }
        }
        out
    }

    /// The file that the shader texture `name` of `sub` reads: the file in
    /// its material slot (binding table), else the engine's default texture
    /// of the declaration.
    fn texture_file(&mut self, sub: &SubMaterial, flags: &BTreeSet<String>, name: &str) -> Option<String> {
        let slot = self.tables.iter().find(|t| t.family.eq_ignore_ascii_case(&sub.shader))?.material_textures.get(name)?.slot.clone();
        if let Some(t) = sub.texture_slots.iter().find(|t| t.slot.eq_ignore_ascii_case(&slot) && !t.path.is_empty() && !t.is_virtual) {
            return Some(t.path.clone());
        }
        let declarations = &self.family(&sub.shader, flags).1;
        let engine_slot = declarations.slots.get(name)?;
        declaration_default(engine_slot, declarations.usages.get(name).map(String::as_str)).map(|d| d.file.to_owned())
    }

    pub(super) fn image(&mut self, p4k: &MappedP4k, sub: &SubMaterial, flags: &BTreeSet<String>, name: &str, mip: u32) -> Option<Image> {
        let file = self.texture_file(sub, flags, name)?;
        let image = load_image(p4k, &file, mip);
        if image.is_none() {
            log::warn!("preview tint: {} {name}: {file} does not load", sub.name);
        }
        image
    }
}
