//! The textures of a translated material: which exported image each texture
//! of the shader reads, and how.
//!
//! - [`material_textures`]: the textures of the material and of its layers,
//!   from the slots of the material's sidecar record and the slot rules of
//!   the binding table. The encoding comes from the format of the source
//!   file ([`DdsInfo`]), not from the name of the slot. A texture of an
//!   empty slot is the engine's default texture of its slot ([`EmptySlot`]),
//!   read as one constant ([`uniform_texel`]) or bound as its image; else the
//!   table's assumed value. A slot whose file is not in the game data
//!   ([`NoFormat::NotInGameData`]) uses the slot default except for a named
//!   HardSurface 2-D layer texture, which binds the engine's failed-load image.
//! - [`missing_layer_files`]: the engine's default textures of a layer that
//!   has its default block (a file that is not in the archive, or no file name).
//! - [`layer_slot_averages`]: the header average brightness of the file of
//!   each texture slot of each layer, which the engine bakes into the layer
//!   words.
//! - [`volume_atlas`]: a 3-D texture as one image with its slices side by
//!   side. Blender has no 3-D image texture.

use std::collections::BTreeMap;

use starbreaker_dds::{DdsError, DdsFile, DxgiFormat, resolve_format};
use starbreaker_shadergraph::binding::{NO_TEXTURE, Table, TextureSlot};
use starbreaker_shadergraph::reads::{Channel, TextureInput};
use starbreaker_shadergraph::{Encoding, InputClass};

use super::values::default_block_layers;
use crate::mtl::SubMaterial;

/// What the header of a texture file says about its values (the format and
/// size, and the CryEngine average brightness).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct DdsInfo {
    /// A known unsigned normalized block format, including sRGB variants.
    pub unorm: bool,
    /// The sampler gives the linear value of an sRGB image.
    pub srgb: bool,
    /// A two-channel image with signed values.
    pub signed: bool,
    /// Width and height in texels of level 0: the size that the game binds
    /// when the texture is fully streamed.
    pub size: (u32, u32),
    /// The channels that the format has: 1, 2 or 4. The sampler gives 0 for
    /// another colour channel, and 1 for the alpha.
    pub channels: u8,
    /// A cube map.
    pub cube: bool,
    /// The number of pictures of a texture array; 1 for any other texture.
    pub pictures: u32,
    /// The average brightness in the CryEngine header, if the file has one.
    pub average: Option<f32>,
}

/// `DXGI_FORMAT_R8G8_UNORM` and `DXGI_FORMAT_R8_UNORM`, which [`DxgiFormat`]
/// (the block formats) does not have.
const DXGI_R8G8_UNORM: u32 = 49;
const DXGI_R8_UNORM: u32 = 61;

impl DdsInfo {
    /// What the header of `dds` says.
    pub fn of(dds: &DdsFile) -> Self {
        let dxgi = dds.dxt10_header.as_ref().map(|h| h.dxgi_format);
        let format = resolve_format(&dds.header.pixel_format, dds.dxt10_header.as_ref()).ok();
        let unorm = matches!(format, Some(DxgiFormat::BC1Unorm | DxgiFormat::BC1UnormSrgb
            | DxgiFormat::BC3Unorm | DxgiFormat::BC3UnormSrgb | DxgiFormat::BC4Unorm
            | DxgiFormat::BC5Unorm | DxgiFormat::BC7Unorm | DxgiFormat::BC7UnormSrgb))
            || dxgi == Some(DXGI_R8G8_UNORM);
        let pf = &dds.header.pixel_format;
        let uncompressed = { pf.four_cc } == [0; 4] && dxgi.is_none();
        let masks = [{ pf.r_bit_mask }, { pf.g_bit_mask }, { pf.b_bit_mask }, { pf.a_bit_mask }].map(|mask| mask != 0);
        let channels = match (format, dxgi, masks) {
            (Some(DxgiFormat::BC4Unorm | DxgiFormat::BC4Snorm), ..) | (_, Some(DXGI_R8_UNORM), _) => 1,
            (Some(DxgiFormat::BC5Unorm | DxgiFormat::BC5Snorm), ..) | (_, Some(DXGI_R8G8_UNORM), _) => 2,
            (.., [true, false, false, false]) if uncompressed => 1,
            (.., [true, true, false, false]) if uncompressed => 2,
            _ => 4,
        };
        Self {
            unorm,
            channels,
            srgb: dds.is_srgb(),
            signed: format == Some(DxgiFormat::BC5Snorm),
            size: (dds.header.width, dds.header.height),
            cube: dds.is_cubemap(),
            pictures: dds.array_size(),
            average: dds.average_brightness(),
        }
    }

    /// How the graph reads the exported image of the file to get the numbers
    /// of the game's sampler. The image stores a signed value as
    /// `value * 0.5 + 0.5`. It fills the channels that the file does not have
    /// (grey, or the blue of a normal map): the sampler gives 0 for them, and 1
    /// for the alpha (WOR-4758: `UnpackHeightDistributionMap` reads the height
    /// and its range).
    pub fn read(&self) -> (Encoding, [Channel; 4]) {
        let encoding = match (self.signed, self.srgb) {
            (true, _) => Encoding::Signed,
            (false, true) => Encoding::Srgb,
            (false, false) => Encoding::Linear,
        };
        let (none, one) = (Channel::Constant(0.0), Channel::Constant(1.0));
        let channels = match self.channels {
            1 => [Channel::Color(0), none, none, one],
            2 => [Channel::Color(0), Channel::Color(1), none, one],
            _ => IMAGE,
        };
        (encoding, channels)
    }
}

/// Why a texture's source file has no [`DdsInfo`].
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum NoFormat {
    /// The game data has no file at the path.
    NotInGameData,
    /// The file is in the game data but its header does not read: why.
    Refused(String),
}

impl NoFormat {
    /// The reason for the source file `source`.
    pub fn why(&self, source: &str) -> String {
        match self {
            Self::NotInGameData => format!("{source} is not in the game data"),
            Self::Refused(why) => why.clone(),
        }
    }
}

/// The textures of one material.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct MaterialTextures {
    /// Shader texture name to how the exported image is read.
    pub inputs: BTreeMap<String, TextureInput>,
    /// Shader texture name to the path of the image from the export root.
    pub paths: BTreeMap<String, String>,
    /// Textures with no file, for which the table has the channels. Each
    /// is an assumed value ([`starbreaker_shadergraph::binding::Absent`]).
    pub constants: BTreeMap<String, [f32; 4]>,
    /// Shader texture name to the size of level 0 of its file, for each
    /// texture that has a file. Constant channels do not prove dimensions.
    pub sizes: BTreeMap<String, (u32, u32)>,
    /// Textures with no input and no assumed value: why. An empty slot (no
    /// rule) is not a file that the game data does not have (no data).
    pub missing: BTreeMap<String, String>,
    /// Textures of an empty slot that have the engine's default texture of
    /// their slot: the file. Each is also in `constants` and `sizes`; it is
    /// the engine's value, not an assumed one.
    pub defaults: BTreeMap<String, String>,
    /// Engine images for empty slots ([`EmptySlot::Image`]) and failed
    /// HardSurface layer loads, from the root of the game data. Failed loads
    /// already have a texture input with the substitute's channel mapping.
    pub images: BTreeMap<String, String>,
    /// Textures of an empty slot that have the table's assumed value because
    /// no engine default of the slot is known ([`EmptySlot::Unknown`]): why. The assumed value has
    /// no image size, so a size query refuses with this reason.
    pub no_default: BTreeMap<String, String>,
    /// The source file in the slot of a texture of the material. A read by a
    /// direction or by a point sampler binds an image that is made for it at
    /// full size (`Shared::engine_texture`), not the exported image of the slot.
    pub sources: BTreeMap<String, String>,
}

/// The engine's default texture of an empty slot, as a constant: what the
/// shader reads from each texel of the file, and the size of the file.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DefaultTexel {
    /// The file, from the root of the game data.
    pub file: String,
    pub channels: [f32; 4],
    pub size: (u32, u32),
}

/// Why the engine's default texture of an empty slot is not one constant.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum NotOneValue {
    /// A 2-D image whose texels differ, or whose format has no constant
    /// read: the slot binds the image ([`EmptySlot::Image`]). Why.
    Image(String),
    /// A cube map whose texels differ: the graph samples 2-D images only, so
    /// face 0 would stand for every direction (WOR-1287 review). A cube with
    /// one value on all faces is a constant ([`uniform_cube_texel`]).
    CubeMap,
    /// The file is not in the game data or does not read: why.
    Refused(String),
}

/// What the engine binds to the empty slot of one shader texture.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum EmptySlot {
    /// The default texture of the slot (`starbreaker_shadergraph::binding::declaration_default`).
    Default(DefaultTexel),
    /// The slot's default texture is not one constant: its file, from the
    /// root of the game data, which the slot reads as an image (WOR-1287).
    Image(String),
    /// The public engine rule has no default for the slot: why. The
    /// binding table's assumed value (`absent`) is used, if it has one.
    Unknown(String),
}

/// The value in place of a path for the render target of the object (the
/// slot file `$RenderToTexture`): the image that the game draws on a screen at
/// run time. The consumer gives the UI image of the object.
pub(crate) const RENDER_TO_TEXTURE: &str = "$RenderToTexture";

const IMAGE: [Channel; 4] = [Channel::Color(0), Channel::Color(1), Channel::Color(2), Channel::Alpha];
const PREMULTIPLIED: [Channel; 4] =
    [Channel::Premultiplied(0), Channel::Premultiplied(1), Channel::Premultiplied(2), Channel::Alpha];

/// The virtual file of a slot whose image is the decal texture of the
/// object's tint palette. The record is for all objects that use the
/// material file, so its path is this name, and the material gets the palette's decal texture
/// (`docs/shader-graph-contract.md`).
pub(crate) const PALETTE_DECAL_TEXTURE: &str = "$TintPaletteDecal";

/// A texture with no file: the table's assumed channels. These say nothing
/// about the dimensions of the engine's absent-slot texture. A dimension
/// query must retain its refusal until the actual bound image is proved.
fn constant(out: &mut MaterialTextures, name: String, channels: [f32; 4]) {
    out.constants.insert(name, channels);
}

/// A texture of an empty slot: the engine's default texture of the slot if
/// it has one, else the table's assumed value, else no value (why).
fn empty(out: &mut MaterialTextures, name: String, rule: &TextureSlot, slot: EmptySlot) {
    match slot {
        EmptySlot::Default(texel) => {
            out.constants.insert(name.clone(), texel.channels);
            out.sizes.insert(name.clone(), texel.size);
            out.defaults.insert(name, texel.file);
        }
        EmptySlot::Image(file) => {
            out.images.insert(name, file);
        }
        EmptySlot::Unknown(why) => match &rule.absent {
            Some(absent) => {
                out.no_default.insert(name.clone(), why);
                constant(out, name, absent.channels);
            }
            None => {
                out.missing.insert(name, format!("the slot is empty, and {why}"));
            }
        },
    }
}

/// Bind the renderer's failed-load image in a HardSurface 2-D layer slot.
fn failed_layer_texture(
    out: &mut MaterialTextures,
    name: String,
    layer: &str,
    rule: &TextureSlot,
    info: &mut dyn FnMut(&str) -> Result<DdsInfo, NoFormat>,
) {
    let replacement = match info(NO_TEXTURE) {
        Ok(replacement) => replacement,
        Err(why) => {
            out.missing.insert(name, why.why(NO_TEXTURE));
            return;
        }
    };
    let zero = Channel::Constant(0.0);
    let input = TextureInput {
        unorm: replacement.unorm,
        name: name.clone(),
        class: InputClass::EngineTexture,
        encoding: if replacement.srgb { Encoding::Srgb } else { Encoding::Linear },
        channels: if rule.attached { [Channel::Alpha, zero, zero, zero] } else { IMAGE },
        margin: [0.5 / replacement.size.0 as f32, 0.5 / replacement.size.1 as f32],
        volume: None,
        cube: None,
        grid: None,
        points: None,
        layer: Some(layer.to_owned()),
    };
    out.inputs.insert(name.clone(), input);
    out.sizes.insert(name.clone(), replacement.size);
    out.images.insert(name, NO_TEXTURE.to_owned());
}

fn resolve(
    out: &mut MaterialTextures,
    name: String,
    layer: Option<&str>,
    replace_missing: bool,
    rule: &TextureSlot,
    slots: Option<&Vec<serde_json::Value>>,
    info: &mut dyn FnMut(&str) -> Result<DdsInfo, NoFormat>,
    slot_default: &mut dyn FnMut(&str) -> EmptySlot,
) {
    let text = |slot: &serde_json::Value, key: &str| slot.get(key).and_then(|v| v.as_str()).map(str::to_owned);
    let named = |slot: &&serde_json::Value| text(slot, "slot").is_some_and(|s| s.eq_ignore_ascii_case(&rule.slot));
    let render_target = slots.into_iter().flatten().filter(named).any(|slot| {
        text(slot, "source_path").is_some_and(|s| s.eq_ignore_ascii_case(RENDER_TO_TEXTURE))
    });
    if render_target {
        // The UI images that the exporter writes are sRGB colour with straight
        // alpha. The game's render target is premultiplied (linear colour
        // times alpha), and the screen shaders multiply by the alpha again
        // when the premultiplied flag is off, as on the 400i holo MFD
        // (WOR-2174). So the shader reads the colour times the alpha.
        let input = TextureInput {
            unorm: false,
            name: name.clone(),
            class: InputClass::Texture,
            encoding: Encoding::Srgb,
            channels: PREMULTIPLIED,
            margin: [0.0, 0.0],
            volume: None,
            cube: None,
            grid: None,
            points: None,
            layer: layer.map(str::to_owned),
        };
        out.inputs.insert(name.clone(), input);
        out.paths.insert(name, RENDER_TO_TEXTURE.to_owned());
        return;
    }
    let palette_decal = !rule.attached
        && slots.into_iter().flatten().any(|slot| {
            text(slot, "slot").is_some_and(|s| s.eq_ignore_ascii_case(&rule.slot))
                && text(slot, "source_path").is_some_and(|s| s.eq_ignore_ascii_case(PALETTE_DECAL_TEXTURE))
        });
    if palette_decal {
        // The palette decal textures are stencil masks with linear values. The
        // encoding and the channels are fixed, as the image differs between
        // objects: the image has 0 in a channel that its file does not have
        // (`decomposed::palette_decal`).
        let input = TextureInput {
            unorm: false,
            name: name.clone(),
            class: InputClass::Texture,
            encoding: Encoding::Linear,
            channels: IMAGE,
            margin: [0.0, 0.0],
            volume: None,
            cube: None,
            grid: None,
            points: None,
            layer: layer.map(str::to_owned),
        };
        out.inputs.insert(name.clone(), input);
        out.paths.insert(name, PALETTE_DECAL_TEXTURE.to_owned());
        return;
    }
    let own_file = slots.into_iter().flatten().filter(named).find_map(|slot| {
        let real = slot.get("is_virtual").and_then(|v| v.as_bool()) == Some(false);
        text(slot, "source_path").filter(|source| real && !source.is_empty())
    });
    if let Some(source) = own_file.filter(|_| !rule.attached) {
        out.sources.insert(name.clone(), source);
    }
    let substitute_layer = layer.filter(|_| replace_missing);
    let file = slots.into_iter().flatten().find_map(|slot| {
        let named = text(slot, "slot").is_some_and(|s| s.eq_ignore_ascii_case(&rule.slot));
        let real = slot.get("is_virtual").and_then(|v| v.as_bool()) == Some(false);
        (named && real).then(|| Some((slot, text(slot, "source_path")?, text(slot, "export_path")?)))?
    });
    let Some((slot, source, path)) = file else {
        let named = slots.into_iter().flatten().find(named);
        let Some(source) = named.and_then(|slot| text(slot, "source_path")).filter(|s| !s.is_empty()) else {
            let slot = slot_default(&name);
            empty(out, name, rule, slot);
            return;
        };
        let is_virtual = named.and_then(|slot| slot.get("is_virtual")).and_then(|v| v.as_bool());
        let virtual_slot = is_virtual == Some(true);
        // An ordinary missing file can take the empty-slot default (WOR-2311).
        // A present file with no exported image keeps its refusal.
        if !virtual_slot && info(&source) == Err(NoFormat::NotInGameData) {
            if let Some(layer) = substitute_layer.filter(|_| is_virtual == Some(false)) {
                failed_layer_texture(out, name, layer, rule, info);
                return;
            }
            let slot = slot_default(&name);
            empty(out, name, rule, slot);
            return;
        }
        let why = if virtual_slot {
            format!("the slot has the virtual input {source}")
        } else {
            format!("the export has no image of {source}")
        };
        out.missing.insert(name, why);
        return;
    };
    let info = match info(&source) {
        Ok(info) => info,
        Err(why) => {
            // A survey records a provisional export path for every authored slot.
            if let Some(layer) = substitute_layer.filter(|_| why == NoFormat::NotInGameData && !source.is_empty()) {
                failed_layer_texture(out, name, layer, rule, info);
            } else {
                out.missing.insert(name, why.why(&source));
            }
            return;
        }
    };
    let normal = text(slot, "role").as_deref() == Some("normal_gloss");
    let (encoding, channels) = if rule.attached {
        // The image that is attached to the slot's texture is exported in
        // the alpha of that texture's image.
        // A texture with no attached image is as a slot with no file.
        if text(slot, "alpha_semantic").as_deref() != Some("smoothness") {
            match &rule.absent {
                Some(absent) => constant(out, name, absent.channels),
                None => {
                    out.missing.insert(name, format!("{source} has no attached gloss image"));
                }
            }
            return;
        }
        let none = Channel::Constant(0.0);
        (Encoding::Linear, [Channel::Alpha, none, none, none])
    } else if normal {
        // The exported image can have the gloss in its alpha: all its channels.
        (info.read().0, IMAGE)
    } else {
        info.read()
    };
    // The images of one texture differ in size between the materials of a
    // variant, so the shared graph has no margin for a clamp sampler.
    let layer = layer.map(str::to_owned);
    // A repacked normal/gloss image needs channel-level proof: the main
    // file header does not establish the range of its attached alpha.
    let input =
        TextureInput { unorm: info.unorm && !normal && !rule.attached, name: name.clone(), class: InputClass::Texture, encoding, channels, margin: [0.0, 0.0], volume: None, cube: None, grid: None, points: None, layer };
    out.inputs.insert(name.clone(), input);
    out.sizes.insert(name.clone(), info.size);
    out.paths.insert(name, path);
}

/// The field of a submaterial record with the texture slots of its cover
/// ([`SubMaterial::cover`]).
pub(crate) const COVER_SLOTS: &str = "cover_texture_slots";

/// The textures of the material with the sidecar record `record`.
/// `info(source path)` gives the format of a texture's source file, or why
/// it has none. `slot_default(shader texture name)` gives what the engine
/// binds to the texture when its slot is empty. A layer texture is a slot
/// of the layer's material file, not a texture declaration of the shader:
/// it has no engine slot.
pub(crate) fn material_textures(
    table: &Table,
    record: &serde_json::Value,
    info: &mut dyn FnMut(&str) -> Result<DdsInfo, NoFormat>,
    slot_default: &mut dyn FnMut(&str) -> EmptySlot,
) -> MaterialTextures {
    let mut out = MaterialTextures::default();
    fn slots(value: &serde_json::Value) -> Option<&Vec<serde_json::Value>> {
        value.get("texture_slots").and_then(|v| v.as_array())
    }
    for (name, rule) in &table.material_textures {
        resolve(&mut out, name.clone(), None, false, rule, slots(record), info, slot_default);
    }
    let mut layer_slot = |_: &str| EmptySlot::Unknown("a layer texture has no engine slot".to_owned());
    let manifest: Vec<&serde_json::Value> =
        record.get("layer_manifest").and_then(|v| v.as_array()).into_iter().flatten().collect();
    for layer in &manifest {
        let Some(layer_name) = layer.get("name").and_then(|v| v.as_str()) else { continue };
        for (suffix, rule) in &table.layer_textures {
            let name = format!("{layer_name}_{suffix}");
            resolve(&mut out, name, Some(layer_name), table.family == "HardSurface", rule, slots(layer), info, &mut layer_slot);
        }
    }
    // The cover of another material: its slots are not declarations of the
    // shader, as those of a layer.
    if let (Some(cover), Some(slots)) = (&table.cover, record.get(COVER_SLOTS).and_then(|v| v.as_array())) {
        for (name, rule) in &cover.textures {
            resolve(&mut out, name.clone(), None, false, rule, Some(slots), info, &mut |_| {
                EmptySlot::Unknown("a texture of the cover material has no engine slot".to_owned())
            });
        }
    }
    // A layer that the material does not have and that takes the default
    // layer: the engine finds no texture of it and reads the image index 0,
    // as for an empty slot of a layer (WOR-1421). Each slot is then empty.
    let has = |name: &str| manifest.iter().any(|l| l.get("name").and_then(|v| v.as_str()) == Some(name));
    let defaults = table.missing_layers.iter().filter(|(name, rule)| table.default_layer.is_some() && rule.copy.is_empty() && !has(name));
    for (layer_name, _) in defaults {
        for (suffix, rule) in &table.layer_textures {
            let name = format!("{layer_name}_{suffix}");
            resolve(&mut out, name, Some(layer_name), false, rule, None, info, &mut layer_slot);
        }
    }
    out
}

/// Bind the engine's default textures ([`Table::missing_layer_file`]) in the
/// slots of each of the [`default_block_layers`] of `sub`.
/// `texel(file)` reads an engine texture as one constant.
pub(crate) fn missing_layer_files(
    out: &mut MaterialTextures,
    table: &Table,
    sub: &SubMaterial,
    texel: &mut dyn FnMut(&str) -> Result<DefaultTexel, NotOneValue>,
) {
    let Some(engine) = &table.missing_layer_file else { return };
    for layer in default_block_layers(sub, engine) {
        for (suffix, file) in &engine.textures {
            let name = format!("{}_{suffix}", layer.name);
            // The table's assumed value of the empty slot gives way.
            out.constants.remove(&name);
            out.no_default.remove(&name);
            match texel(file) {
                Ok(texel) => empty(out, name, &table.layer_textures[suffix], EmptySlot::Default(texel)),
                Err(NotOneValue::Image(_)) => {
                    out.images.insert(name, file.clone());
                }
                Err(NotOneValue::CubeMap) => {
                    out.missing.insert(name, format!("the engine default {file} is a cube map"));
                }
                Err(NotOneValue::Refused(why)) => {
                    out.missing.insert(name, format!("the engine default does not read: {why}"));
                }
            }
        }
    }
}

/// The header average brightness of the file of each texture slot of each
/// layer of the sidecar record `record`, by `<layer>_<slot>`
/// ([`starbreaker_shadergraph::binding::MaterialValues::texture_averages`]).
/// `None`: the slot names a file whose average is not known (a virtual
/// input, a file with no readable average, or an unsupported missing slot).
/// A failed HardSurface 2-D load leaves the engine's average at unity
/// (WOR-2840). A slot with no file has no entry.
pub(crate) fn layer_slot_averages(
    table: Option<&Table>,
    record: &serde_json::Value,
    info: &mut dyn FnMut(&str) -> Result<DdsInfo, NoFormat>,
) -> BTreeMap<String, Option<f32>> {
    let mut out = BTreeMap::new();
    let layers = record.get("layer_manifest").and_then(|v| v.as_array()).into_iter().flatten();
    for layer in layers {
        let Some(layer_name) = layer.get("name").and_then(|v| v.as_str()) else { continue };
        let slots = layer.get("texture_slots").and_then(|v| v.as_array()).into_iter().flatten();
        for slot in slots {
            let text = |key: &str| slot.get(key).and_then(|v| v.as_str()).filter(|s| !s.is_empty());
            let (Some(name), Some(source)) = (text("slot"), text("source_path")) else { continue };
            let real = slot.get("is_virtual").and_then(|v| v.as_bool()) == Some(false);
            let average = if real {
                match info(source) {
                    Ok(header) => header.average,
                    Err(NoFormat::NotInGameData)
                        if table.is_some_and(|table| {
                            table.family == "HardSurface"
                                && table.layer_textures.values().any(|rule| rule.slot.eq_ignore_ascii_case(name))
                        }) =>
                    {
                        Some(1.0)
                    }
                    Err(_) => None,
                }
            } else {
                None
            };
            out.insert(format!("{layer_name}_{name}"), average);
        }
    }
    out
}

/// The source file of the texture slot `slot` of the layer `layer` of the
/// sidecar record `record` (as in [`layer_slot_averages`]).
pub(crate) fn layer_slot_source<'r>(record: &'r serde_json::Value, layer: &str, slot: &str) -> Option<&'r str> {
    let layers = record.get("layer_manifest").and_then(|v| v.as_array()).into_iter().flatten();
    let layer = layers.into_iter().find(|l| l.get("name").and_then(|v| v.as_str()) == Some(layer))?;
    let slots = layer.get("texture_slots").and_then(|v| v.as_array()).into_iter().flatten();
    let slot = slots.into_iter().find(|s| s.get("slot").and_then(|v| v.as_str()) == Some(slot))?;
    slot.get("source_path").and_then(|v| v.as_str()).filter(|s| !s.is_empty())
}

/// What the shader reads from a texture whose texels all have one value.
/// `rgba` is the decoded image, four bytes a texel. The format has
/// `channels` channels: a channel that it does not have reads as 0, and a
/// missing alpha as 1 (as Direct3D samples it), not as the decoder fills it
/// (the decoder makes the blue of a two-channel normal map). An sRGB format
/// reads as linear colour. A `signed` format reads `k / 127`: the decoder
/// stores it as the byte `round((k / 127 * 0.5 + 0.5) * 255)`, and the 255
/// values of `k` give 255 different bytes, so the byte gives `k` back.
pub(crate) fn uniform_texel(rgba: &[u8], channels: usize, srgb: bool, signed: bool) -> Result<[f32; 4], String> {
    let first = rgba.get(..4).ok_or("the image has no texel")?;
    if rgba.chunks(4).any(|texel| texel != first) {
        return Err("its texels are not one value".to_owned());
    }
    let read = |byte: u8| {
        if signed {
            (((byte as f32 / 255.0) * 2.0 - 1.0) * 127.0).round() / 127.0
        } else {
            byte as f32 / 255.0
        }
    };
    let linear = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
    let mut texel = [0.0, 0.0, 0.0, 1.0];
    for c in 0..channels.min(4) {
        let value = read(first[c]);
        texel[c] = if srgb && c < 3 { linear(value) } else { value };
    }
    Ok(texel)
}

/// What the shader reads from a BC6H cube map whose texels all have one value,
/// on every face of every mip: no direction and no level changes the read
/// (the `Env` default `gray_cm`, WOR-2577). The format has no alpha, which reads
/// as 1. `None` when the texels differ or the file is not such a cube.
pub(crate) fn uniform_cube_texel(dds: &DdsFile) -> Result<Option<[f32; 4]>, DdsError> {
    let mut value: Option<[f32; 3]> = None;
    for mip in 0..dds.mip_count() {
        let Some((_, rgb)) = dds.decode_bc6h_cube_faces(mip)? else { return Ok(None) };
        for texel in rgb.as_chunks::<3>().0 {
            if value.get_or_insert(*texel) != texel {
                return Ok(None);
            }
        }
    }
    Ok(value.map(|[r, g, b]| [r, g, b, 1.0]))
}

/// The slices of a volume texture side by side: `width * depth` by `height`
/// pixels, four bytes each (red, green, blue, alpha).
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct VolumeAtlas {
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub rgba: Vec<u8>,
}

/// The atlas of a volume texture file with whole-byte channels and no
/// compression. Another format is refused with the reason.
pub(crate) fn volume_atlas(dds: &[u8]) -> Result<VolumeAtlas, String> {
    const HEADER: usize = 4 + 124;
    const RGB: u32 = 0x40;
    if dds.len() < HEADER || &dds[..4] != b"DDS " {
        return Err("not a texture file".into());
    }
    let word = |index: usize| u32::from_le_bytes(dds[4 + index * 4..][..4].try_into().expect("four bytes"));
    let (height, width, depth) = (word(2), word(3), word(5));
    let (format_flags, bits) = (word(19), word(21));
    let masks = [word(22), word(23), word(24), word(25)];
    if depth < 2 {
        return Err("not a volume texture".into());
    }
    if format_flags & RGB == 0 || !matches!(bits, 24 | 32) {
        return Err(format!("volume texture format with no reader (flags {format_flags:#x}, {bits} bits)"));
    }
    // A channel is one whole byte of the pixel.
    let byte_of = |mask: u32| match mask {
        0 => Ok(None),
        0x0000_00FF => Ok(Some(0usize)),
        0x0000_FF00 => Ok(Some(1)),
        0x00FF_0000 => Ok(Some(2)),
        0xFF00_0000 => Ok(Some(3)),
        _ => Err(format!("volume texture channel mask with no reader ({mask:#x})")),
    };
    let channels = [byte_of(masks[0])?, byte_of(masks[1])?, byte_of(masks[2])?, byte_of(masks[3])?];
    let step = (bits / 8) as usize;
    let (w, h, d) = (width as usize, height as usize, depth as usize);
    let pixels = dds.get(HEADER..HEADER + w * h * d * step).ok_or("the volume texture file is too short")?;
    let mut rgba = vec![255u8; w * d * h * 4];
    for z in 0..d {
        for y in 0..h {
            for x in 0..w {
                let source = &pixels[((z * h + y) * w + x) * step..][..step];
                let target = &mut rgba[(y * w * d + z * w + x) * 4..][..4];
                for (c, byte) in channels.iter().enumerate() {
                    if let Some(byte) = byte.filter(|b| *b < step) {
                        target[c] = source[byte];
                    } else if c < 3 {
                        target[c] = 0;
                    }
                }
            }
        }
    }
    Ok(VolumeAtlas { width, height, depth, rgba })
}

/// [`material_textures`] for a shader that declares no engine slot: an empty
/// slot gets the table's assumed value, or no value.
#[cfg(test)]
pub(crate) fn textures_no_slot(
    table: &Table,
    record: &serde_json::Value,
    info: &mut dyn FnMut(&str) -> Result<DdsInfo, NoFormat>,
) -> MaterialTextures {
    material_textures(table, record, info, &mut |_| EmptySlot::Unknown("the test shader declares no engine slot".to_owned()))
}
