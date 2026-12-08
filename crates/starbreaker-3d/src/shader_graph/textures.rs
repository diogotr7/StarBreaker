//! The textures of a translated material: which exported image each texture
//! of the shader reads, and how.
//!
//! - [`material_textures`]: the textures of the material and of its layers,
//!   from the slots of the material's sidecar record and the slot rules of
//!   the binding table. The encoding comes from the format of the source
//!   file ([`DdsInfo`]), not from the name of the slot.
//! - [`volume_atlas`]: a 3-D texture as one image with its slices side by
//!   side. Blender has no 3-D image texture.

use std::collections::BTreeMap;

use starbreaker_shadergraph::binding::{Table, TextureSlot};
use starbreaker_shadergraph::reads::{Channel, TextureInput};
use starbreaker_shadergraph::{Encoding, InputClass};

/// What the header of a texture file says about its values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
}

/// The value in place of a path for the render target of the object (the
/// slot file `$RenderToTexture`): the image that the game draws on a screen at
/// run time. The consumer gives the UI image of the object.
pub(crate) const RENDER_TO_TEXTURE: &str = "$RenderToTexture";

const IMAGE: [Channel; 4] = [Channel::Color(0), Channel::Color(1), Channel::Color(2), Channel::Alpha];

/// The virtual file of a slot whose image is the decal texture of the
/// object's tint palette. The record is for all objects that use the
/// material file, so its path is this name, and the add-on replaces it with
/// the palette's decal texture (`docs/shader-graph-contract.md`).
pub(crate) const PALETTE_DECAL_TEXTURE: &str = "$TintPaletteDecal";

/// A texture with no file: the table's assumed channels. These say nothing
/// about the dimensions of the engine's absent-slot texture. A dimension
/// query must retain its refusal until the actual bound image is proved.
fn constant(out: &mut MaterialTextures, name: String, channels: [f32; 4]) {
    out.constants.insert(name, channels);
}

fn resolve(
    out: &mut MaterialTextures,
    name: String,
    layer: Option<&str>,
    rule: &TextureSlot,
    slots: Option<&Vec<serde_json::Value>>,
    info: &mut dyn FnMut(&str) -> Result<DdsInfo, String>,
) {
    let text = |slot: &serde_json::Value, key: &str| slot.get(key).and_then(|v| v.as_str()).map(str::to_owned);
    let named = |slot: &&serde_json::Value| text(slot, "slot").is_some_and(|s| s.eq_ignore_ascii_case(&rule.slot));
    let render_target = slots.into_iter().flatten().filter(named).any(|slot| {
        text(slot, "source_path").is_some_and(|s| s.eq_ignore_ascii_case(RENDER_TO_TEXTURE))
    });
    if render_target {
        // The UI images that the exporter writes are sRGB colour with straight alpha.
        let input = TextureInput {
            unorm: false,
            name: name.clone(),
            class: InputClass::Texture,
            encoding: Encoding::Srgb,
            channels: IMAGE,
            margin: [0.0, 0.0],
            volume: None,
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
        // The palette decal textures are one-channel stencil masks with
        // linear values (R8_UNORM); the encoding is fixed, as the image
        // differs between objects.
        let input = TextureInput {
            unorm: false,
            name: name.clone(),
            class: InputClass::Texture,
            encoding: Encoding::Linear,
            channels: IMAGE,
            margin: [0.0, 0.0],
            volume: None,
            layer: layer.map(str::to_owned),
        };
        out.inputs.insert(name.clone(), input);
        out.paths.insert(name, PALETTE_DECAL_TEXTURE.to_owned());
        return;
    }
    let file = slots.into_iter().flatten().find_map(|slot| {
        let named = text(slot, "slot").is_some_and(|s| s.eq_ignore_ascii_case(&rule.slot));
        let real = slot.get("is_virtual").and_then(|v| v.as_bool()) == Some(false);
        (named && real).then(|| Some((slot, text(slot, "source_path")?, text(slot, "export_path")?)))?
    });
    let Some((slot, source, path)) = file else {
        let named = slots.into_iter().flatten().find(named);
        let source = named.and_then(|slot| text(slot, "source_path")).filter(|s| !s.is_empty());
        if source.is_none() {
            if let Some(absent) = &rule.absent {
                constant(out, name, absent.channels);
                return;
            }
        }
        let virtual_slot = named.and_then(|slot| slot.get("is_virtual")).and_then(|v| v.as_bool()) == Some(true);
        let why = match source {
            Some(source) if virtual_slot => format!("the slot has the virtual input {source}"),
            Some(source) => format!("the export has no image of {source}"),
            None => "the slot is empty".to_owned(),
        };
        out.missing.insert(name, why);
        return;
    };
    let info = match info(&source) {
        Ok(info) => info,
        Err(why) => {
            out.missing.insert(name, why);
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
        // The exported image stores each of the two channels as
        // `value * 0.5 + 0.5`. A signed format gives the value; an unsigned
        // format gives the stored number.
        (if info.signed { Encoding::Signed } else { Encoding::Linear }, IMAGE)
    } else {
        (if info.srgb { Encoding::Srgb } else { Encoding::Linear }, IMAGE)
    };
    // The images of one texture differ in size between the materials of a
    // variant, so the shared graph has no margin for a clamp sampler.
    let layer = layer.map(str::to_owned);
    // A repacked normal/gloss image needs channel-level proof: the main
    // file header does not establish the range of its attached alpha.
    let input =
        TextureInput { unorm: info.unorm && !normal && !rule.attached, name: name.clone(), class: InputClass::Texture, encoding, channels, margin: [0.0, 0.0], volume: None, layer };
    out.inputs.insert(name.clone(), input);
    out.sizes.insert(name.clone(), info.size);
    out.paths.insert(name, path);
}

/// The textures of the material with the sidecar record `record`.
/// `info(source path)` gives the format of a texture's source file, or why
/// it has none.
pub(crate) fn material_textures(
    table: &Table,
    record: &serde_json::Value,
    info: &mut dyn FnMut(&str) -> Result<DdsInfo, String>,
) -> MaterialTextures {
    let mut out = MaterialTextures::default();
    fn slots(value: &serde_json::Value) -> Option<&Vec<serde_json::Value>> {
        value.get("texture_slots").and_then(|v| v.as_array())
    }
    for (name, rule) in &table.material_textures {
        resolve(&mut out, name.clone(), None, rule, slots(record), info);
    }
    for layer in record.get("layer_manifest").and_then(|v| v.as_array()).into_iter().flatten() {
        let Some(layer_name) = layer.get("name").and_then(|v| v.as_str()) else { continue };
        for (suffix, rule) in &table.layer_textures {
            resolve(&mut out, format!("{layer_name}_{suffix}"), Some(layer_name), rule, slots(layer), info);
        }
    }
    out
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
