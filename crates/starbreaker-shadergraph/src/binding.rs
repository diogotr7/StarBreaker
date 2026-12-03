//! The binding table of a shader family, and the values of one material by
//! the leaf names of its shader.
//!
//! The compiled shader gives the bit layout of each packed word (its own
//! unpack code). It does not say which material attribute the game puts in
//! each field: that rule runs outside the shader. [`Table`] is that rule, as
//! data (`data/<family>.json`, [`tables`]). It holds format rules only: which
//! attribute goes into which bits and with which encoding. It holds no value
//! of a material.
//!
//! - [`MaterialValues`]: what the caller read from the material files:
//!   public parameters, the sources of each layer, and what each pixel input
//!   is ([`MeshSource`], from the vertex stage).
//! - [`TableBinding`]: a [`Binding`] for [`crate::variant::specialize`], from
//!   a table and the values of one material.
//!
//! A material block can hold its layers as an array (`layer_array`, named
//! by `layer_names`), words of the material itself (`material_words`, for
//! example two half floats in one member), and the indices of image arrays
//! (`texture_ids`): the read of an array element becomes a read of the image
//! of one layer (`texture_arrays`).
//!
//! A field that the shader reads and the table does not describe is refused
//! by name, so a table that does not fit a new game build cannot give a
//! wrong value without a message.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

use crate::contract::{LightingType, MeshAttribute, PalettePart};
use crate::graph::{Deriv, Kind};
use crate::variant::{Binding, Live, LiveClass, Unpack};
use crate::vertex::Component;

/// How a number becomes the bits of a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Encode {
    /// `round(clamp(x, 0, 1) * (2^width - 1))`.
    Unorm,
    /// As `unorm`, of the square root. The shader squares the value.
    UnormSqrt,
    /// A 16-bit half float.
    Half,
    /// The integer.
    Uint,
    /// 1 if the number is not 0.
    Nonzero,
}

/// One bit field of a layer word.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieldRule {
    /// Name of the live input, after the layer name.
    pub name: String,
    /// Component of a vector input.
    #[serde(default)]
    pub component: Option<u8>,
    pub shift: u32,
    pub width: u32,
    pub encode: Encode,
    /// Sources to multiply: `layer.<attribute>`, `material.<attribute>` or
    /// `param.<public parameter>`, with `.<index>` for one component. In a
    /// word of the material itself also `virtual.<virtual input>`: 1 if a
    /// texture slot of the material names it.
    #[serde(default)]
    pub factors: Vec<String>,
    /// The value of a field that the game data does not give, in place of
    /// the factors.
    #[serde(default)]
    pub constant: Option<ViewConstant>,
    /// The value when a factor has no number. For a field that the shader
    /// reads only with a generation flag that also gives the factor its
    /// parameter, in a word with other fields that are always read.
    #[serde(default)]
    pub if_missing: Option<ViewConstant>,
    /// The product is divided by this number.
    #[serde(default)]
    pub divide: Option<f32>,
    /// Source to number: the field is 0 when a source has its number. For a
    /// field that a mode of the layer turns off.
    #[serde(default)]
    pub zero_when: BTreeMap<String, f32>,
}

/// One bit field of a palette word.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaletteField {
    pub part: PalettePart,
    #[serde(default)]
    pub component: Option<u8>,
    pub shift: u32,
    pub width: u32,
    /// True: the field holds the square root of the value, and the shader
    /// squares it. The graph input is the value.
    #[serde(default)]
    pub sqrt: bool,
}

/// A word of the palette that is not in an entry.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaletteWord {
    /// The entry number of the graph input (1 or more).
    pub entry: u32,
    pub fields: Vec<PaletteField>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaletteRule {
    /// The leaf name of a palette word is this, the entry index, `].` and
    /// the name of the word.
    pub entries_prefix: String,
    pub words: BTreeMap<String, Vec<PaletteField>>,
    /// Leaf name of a word of the palette itself to its fields.
    #[serde(default)]
    pub palette_words: BTreeMap<String, PaletteWord>,
}

/// The value of an instance word.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum InstanceValue {
    /// The word of an instance in its first state (no wear, no damage).
    Word(u32),
    /// A word that the export knows. `has_palette`: 1 if the object has a
    /// tint palette, else 0.
    Named(String),
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstanceField {
    pub name: String,
    #[serde(default)]
    pub component: Option<u8>,
    pub shift: u32,
    pub width: u32,
    /// False: the add-on controls this value, so it stays an input at 0.
    #[serde(default = "yes")]
    pub fold: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstanceWord {
    pub word: InstanceValue,
    #[serde(default)]
    pub fields: Vec<InstanceField>,
}

/// How the game makes a shader value from the number of a material attribute.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttributeEncode {
    /// The number.
    #[default]
    Plain,
    /// The glow of a material as a linear strength: `400 * x * x`
    /// (`MaterialGlowToLinearGlow` in the shader include `common`).
    LinearGlow,
}

/// The value of a material attribute that the material file does not have.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AbsentAttribute {
    pub value: f32,
    /// Why this value. The game data does not give it, so the note starts
    /// with the word "assumed".
    pub assumed: String,
}

/// A shader value that the game fills from an attribute of the material
/// itself (not of a layer, and not a public parameter).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttributeRule {
    /// `<attribute>` or `<attribute>.<index>`.
    pub attribute: String,
    #[serde(default)]
    pub encode: AttributeEncode,
    /// The value is divided by this number after the encode (the game puts
    /// the shininess 0 to 255 of a material into a smoothness 0 to 1).
    #[serde(default)]
    pub divide: Option<f32>,
    /// The name of the graph input, if the value has its own input.
    #[serde(default)]
    pub input: Option<String>,
    /// The add-on controls the input after import if this attribute of the
    /// material is not 0. The input is then never folded.
    #[serde(default)]
    pub controlled_with: Option<String>,
    /// The value for a material file that does not have the attribute. No
    /// value: such a material has no graph, and the report names the leaf.
    #[serde(default)]
    pub absent: Option<AbsentAttribute>,
}

/// A shader value that the game sets when a texture slot of the material
/// names a virtual input (a texture that the game gives, not a file).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VirtualInputRule {
    /// The name of the virtual input, for example `$TintPaletteDecal`.
    pub virtual_input: String,
    /// The name of the graph input.
    pub input: String,
    /// Why this rule. The game data does not give it, so the note starts
    /// with the word "assumed".
    pub assumed: String,
}

/// A value of the view that is a constant in each graph.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewConstant {
    pub value: f32,
    /// Why this value. The game data does not give it, so the note starts
    /// with the word "assumed".
    pub assumed: String,
}

/// The channels of a texture whose slot has no file. The game binds a default
/// texture then, and the game data does not say which one. So the value is
/// not read from the game: it is assumed.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Absent {
    pub channels: [f32; 4],
    /// Why this value. It starts with the word "assumed" and names the place
    /// in the hand-made shader of the add-on that does the same thing.
    pub assumed: String,
}

/// Where the file of a material texture is.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextureSlot {
    /// The slot name in the material file, for example `TexSlot2`.
    pub slot: String,
    /// True: the shader reads the image that is attached to the slot's
    /// texture (the gloss of a normal map), as one channel.
    #[serde(default)]
    pub attached: bool,
    /// The channels that the shader gets when the slot has no file. No
    /// value: a material that reads the texture with no file has no graph.
    #[serde(default)]
    pub absent: Option<Absent>,
}

/// The binding table of one shader family.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Table {
    pub family: String,
    /// The entry point of the pass that writes the surface (the G-buffer).
    pub gbuffer_entry: String,
    /// The runtime flags of an object when the game draws it in that pass.
    /// The export selects the compiled shader with the nearest flags.
    #[serde(default)]
    pub runtime_flags: Vec<String>,
    /// The runtime flag that the game adds for a material with an alpha test.
    #[serde(default)]
    pub alpha_test_flag: Option<String>,
    /// The runtime flag of a compiled shader that blends the material onto
    /// the surface below (a decal). Its targets have an opacity in place of
    /// the lighting model ([`crate::tidy::surface::blended`]).
    #[serde(default)]
    pub alpha_blend_flag: Option<String>,
    /// The public parameter that is the depth of the parallax. With the
    /// value 0 the surface has no parallax: the export also writes that
    /// graph for a material with parallax.
    #[serde(default)]
    pub parallax_scale: Option<String>,
    /// Prefix of the leaves of the material block.
    pub material_block: String,
    /// Prefix of the leaves that come from the vertex stage.
    pub stage_input_prefix: String,
    /// Prefixes of the leaves that are data of the view.
    pub view_prefixes: Vec<String>,
    /// Leaf name of a view value to the constant that each graph has for it.
    #[serde(default)]
    pub view_constants: BTreeMap<String, ViewConstant>,
    /// The value of each screen derivative of the family's shader, with why.
    /// No value: a shader that uses a derivative as a value has no graph.
    #[serde(default)]
    pub screen_derivative: Option<ViewConstant>,
    /// Word name to its fields, for each layer of the material block.
    pub layer_words: BTreeMap<String, Vec<FieldRule>>,
    /// The array of layers in the material block: element `k` is the layer
    /// `layer_names[k]`.
    #[serde(default)]
    pub layer_array: Option<String>,
    #[serde(default)]
    pub layer_names: Vec<String>,
    /// Member of the material block (after its prefix) to its fields: a word
    /// of the material itself.
    #[serde(default)]
    pub material_words: BTreeMap<String, Vec<FieldRule>>,
    /// Member of the material block to the public parameter that fills it,
    /// where the two names differ.
    #[serde(default)]
    pub parameter_names: BTreeMap<String, String>,
    /// Member of the material block that holds the indices of image array
    /// elements, to the layer whose images they are. Each byte of the word is
    /// the index of that layer in `layer_names`. The game data does not give
    /// the indices: the game makes the arrays at run time, and the export
    /// gives each element its own image.
    #[serde(default)]
    pub texture_ids: BTreeMap<String, String>,
    /// Image array to the suffix of a `layer_textures` rule: element `k` is
    /// that texture of the layer `layer_names[k]`.
    #[serde(default)]
    pub texture_arrays: BTreeMap<String, String>,
    pub palette: PaletteRule,
    /// Leaf name to the word of the instance.
    pub instance_words: BTreeMap<String, InstanceWord>,
    /// Leaf name to the attribute of the material that the game puts there.
    #[serde(default)]
    pub material_attributes: BTreeMap<String, AttributeRule>,
    /// Leaf name to the virtual input that makes it 1. It is 0 for a
    /// material that does not name that virtual input.
    #[serde(default)]
    pub virtual_inputs: BTreeMap<String, VirtualInputRule>,
    /// Float values of the instance in its first state, by leaf name or by
    /// the name that the mesh binding gives ([`MeshSource::Instance`]).
    pub instance_floats: BTreeMap<String, f32>,
    /// Key of `instance_floats` to the name of its graph input, for a value
    /// that the add-on drives after import (for example a wrinkle weight of
    /// the skin, keyed by animation). It is never folded, also at 0.
    #[serde(default)]
    pub instance_inputs: BTreeMap<String, String>,
    /// Leaf name of a member of the instance in the vertex shader, to the
    /// name of the instance value that the vertex shader makes from it (a
    /// key of `instance_floats`).
    #[serde(default)]
    pub vertex_instance: BTreeMap<String, String>,
    /// Textures of the instance in its first state: the four channels.
    pub instance_textures: BTreeMap<String, [f32; 4]>,
    /// Texture name suffix (after `<layer>_`) to the slot of the layer's material.
    pub layer_textures: BTreeMap<String, TextureSlot>,
    /// Texture name to the slot of the material.
    pub material_textures: BTreeMap<String, TextureSlot>,
    /// Texture name to the path of a file that is the same for all materials.
    pub engine_textures: BTreeMap<String, String>,
    /// Names of the samplers that do not repeat the image.
    pub clamp_samplers: Vec<String>,
    /// Texture name to why its texel fetch is the `view` input
    /// `view_dither`: a texture of noise that the game gives for each pixel
    /// and frame ([`crate::reads::plain_reads`]). The note starts with
    /// "assumed".
    #[serde(default)]
    pub dither_textures: BTreeMap<String, String>,
    /// The lighting model number that the shader writes, to the contract word.
    pub lighting_models: BTreeMap<String, LightingType>,
}

impl Table {
    /// Read and check a table.
    pub fn parse(json: &str) -> Result<Self, String> {
        let table: Table = serde_json::from_str(json).map_err(|e| e.to_string())?;
        for (word, fields) in table.layer_words.iter().chain(&table.material_words) {
            check_fields(word, fields.iter().map(|f| (f.shift, f.width)))?;
            for f in fields {
                if f.encode == Encode::Half && f.width != 16 {
                    return Err(format!("{word}: a half float field has 16 bits"));
                }
                match &f.constant {
                    Some(_) if !f.factors.is_empty() => {
                        return Err(format!("{word}: the field {} has factors and a constant", f.name));
                    }
                    Some(c) if !c.assumed.starts_with("assumed") || !c.value.is_finite() => {
                        return Err(format!("{word}: the constant of {} is a finite number with a note that starts with \"assumed\"", f.name));
                    }
                    None if f.factors.is_empty() => return Err(format!("{word}: the field {} has no factors", f.name)),
                    _ => {}
                }
                if f.if_missing.as_ref().is_some_and(|c| !c.assumed.starts_with("assumed") || !c.value.is_finite()) {
                    return Err(format!("{word}: the value of {} for a missing source has a note that starts with \"assumed\"", f.name));
                }
            }
        }
        if table.layer_array.is_some() == table.layer_names.is_empty() {
            return Err("a layer array has layer names, and layer names have a layer array".into());
        }
        for (member, layer) in &table.texture_ids {
            if !table.layer_names.contains(layer) {
                return Err(format!("{member}: the layer {layer} is not in layer_names"));
            }
        }
        for (array, suffix) in &table.texture_arrays {
            if !table.layer_textures.contains_key(suffix) {
                return Err(format!("{array}: the layer texture {suffix} is not in layer_textures"));
            }
        }
        for (word, fields) in &table.palette.words {
            check_fields(word, fields.iter().map(|f| (f.shift, f.width)))?;
        }
        for (word, rule) in &table.palette.palette_words {
            check_fields(word, rule.fields.iter().map(|f| (f.shift, f.width)))?;
            if rule.entry == 0 {
                return Err(format!("{word}: the first entry of a palette input is 1"));
            }
        }
        for (leaf, rule) in &table.view_constants {
            if !rule.assumed.starts_with("assumed") || !rule.value.is_finite() {
                return Err(format!("{leaf}: a view constant is a finite number with a note that starts with \"assumed\""));
            }
        }
        for (leaf, rule) in &table.material_attributes {
            if rule.absent.as_ref().is_some_and(|a| !a.assumed.starts_with("assumed") || !a.value.is_finite()) {
                return Err(format!("{leaf}: the value for an absent attribute is a finite number with a note that starts with \"assumed\""));
            }
        }
        if table.screen_derivative.as_ref().is_some_and(|r| !r.assumed.starts_with("assumed") || !r.value.is_finite()) {
            return Err("the screen derivative is a finite number with a note that starts with \"assumed\"".to_owned());
        }
        for (leaf, rule) in &table.virtual_inputs {
            if !rule.assumed.starts_with("assumed") {
                return Err(format!("{leaf}: the note of a virtual input rule starts with \"assumed\""));
            }
        }
        for (texture, note) in &table.dither_textures {
            if !note.starts_with("assumed") {
                return Err(format!("{texture}: the note of a dither texture starts with \"assumed\""));
            }
        }
        for (member, name) in &table.vertex_instance {
            if !table.instance_floats.contains_key(name) {
                return Err(format!("{member}: the instance value {name} has no value in instance_floats"));
            }
        }
        for key in table.instance_inputs.keys() {
            if !table.instance_floats.contains_key(key) {
                return Err(format!("{key}: an instance input has no value in instance_floats"));
            }
        }
        for (word, rule) in &table.instance_words {
            check_fields(word, rule.fields.iter().map(|f| (f.shift, f.width)))?;
        }
        for (name, slot) in table.layer_textures.iter().chain(&table.material_textures) {
            if slot.absent.as_ref().is_some_and(|a| !a.assumed.starts_with("assumed")) {
                return Err(format!("{name}: the note of a value for a texture with no file starts with \"assumed\""));
            }
        }
        Ok(table)
    }
}

fn check_fields(word: &str, fields: impl Iterator<Item = (u32, u32)>) -> Result<(), String> {
    let mut used = 0u64;
    for (shift, width) in fields {
        if width == 0 || shift + width > 32 {
            return Err(format!("{word}: bits {shift}..{} are not in a 32-bit word", shift + width));
        }
        let mask = ((1u64 << width) - 1) << shift;
        if used & mask != 0 {
            return Err(format!("{word}: fields overlap at bits {shift}..{}", shift + width));
        }
        used |= mask;
    }
    Ok(())
}

impl Table {
    /// The source of a pixel input scalar that the vertex stage found, or
    /// nothing if the input has no binding: the handedness sign, and a
    /// derived value that is not from exactly one named member of the
    /// instance.
    pub fn mesh_source(&self, component: &Component) -> Option<MeshSource> {
        match component {
            Component::Mesh { attribute, component } => {
                Some(MeshSource::Attribute { attribute: *attribute, component: *component })
            }
            Component::Constant(v) => Some(MeshSource::Constant(*v)),
            Component::ViewDistance => Some(MeshSource::ViewDistance),
            Component::Handedness => None,
            Component::Derived(from) => {
                let mut names = from.iter().filter_map(|leaf| self.vertex_instance.get(leaf));
                let name = names.next()?;
                names.all(|other| other == name).then(|| MeshSource::Instance(name.clone()))
            }
        }
    }
}

/// The tables that the crate ships, one for each family that has one.
pub fn tables() -> Result<Vec<Table>, String> {
    [
        include_str!("../data/HardSurface.json"),
        include_str!("../data/Illum.json"),
        include_str!("../data/MeshDecal.json"),
        include_str!("../data/LayerBlend_V2.json"),
        include_str!("../data/HumanSkin_V2.json"),
        include_str!("../data/Eye.json"),
        include_str!("../data/HairPBR.json"),
    ]
    .iter()
    .map(|json| Table::parse(json))
    .collect()
}

/// What a pixel shader input is. The vertex stage decides it.
///
/// In JSON: `{"attribute": "uv", "component": 0}`, `{"constant": 1.0}`,
/// `{"instance": "<name>"}` or `{"view": "distance"}`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(from = "MeshSourceJson")]
pub enum MeshSource {
    /// One component of a mesh attribute.
    Attribute { attribute: MeshAttribute, component: u8 },
    /// The vertex shader writes this constant.
    Constant(f32),
    /// The vertex shader makes it from data of the instance. The name is a
    /// key of [`Table::instance_floats`] and the name of the input.
    Instance(String),
    /// The distance from the camera to the point. The add-on gives it: the
    /// `view` input `view_distance` of the graph.
    ViewDistance,
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum MeshSourceJson {
    Attribute { attribute: MeshAttribute, component: u8 },
    Constant { constant: f32 },
    Instance { instance: String },
    View { view: ViewValue },
}

/// The values of the view that a pixel input can be.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ViewValue {
    Distance,
}

impl From<MeshSourceJson> for MeshSource {
    fn from(j: MeshSourceJson) -> Self {
        match j {
            MeshSourceJson::Attribute { attribute, component } => MeshSource::Attribute { attribute, component },
            MeshSourceJson::Constant { constant } => MeshSource::Constant(constant),
            MeshSourceJson::Instance { instance } => MeshSource::Instance(instance),
            MeshSourceJson::View { view: ViewValue::Distance } => MeshSource::ViewDistance,
        }
    }
}

/// The sources of one layer: `layer.<attribute>`, `material.<attribute>` and
/// `param.<public parameter>` to the numbers.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LayerValues {
    pub sources: BTreeMap<String, Vec<f32>>,
}

/// What the caller read for one material.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MaterialValues {
    /// Public parameters of the material, with the defaults of the shader
    /// for those that the material file does not have.
    pub params: BTreeMap<String, Vec<f32>>,
    /// Layer name (as in the shader's material block) to its sources.
    pub layers: BTreeMap<String, LayerValues>,
    /// Attributes of the material itself that are numbers.
    pub attributes: BTreeMap<String, Vec<f32>>,
    /// True if the object has a tint palette.
    pub has_palette: bool,
    /// Leaf name of a pixel input to what it is.
    pub mesh: BTreeMap<String, MeshSource>,
    /// Textures that are a constant for this material: name to the channels.
    pub constant_textures: BTreeMap<String, [f32; 4]>,
    /// The virtual inputs that the texture slots of the material name, in
    /// lower case.
    pub virtual_inputs: BTreeSet<String>,
    /// Image name (as in the shader) to the width and height in texels of
    /// level 0 of the file that the material has for it. An image with no
    /// file has no entry: its size is not invented.
    pub texture_sizes: BTreeMap<String, (u32, u32)>,
}

/// The bits of the half float nearest to `v` (ties to even).
pub fn f32_to_half(v: f32) -> u32 {
    let bits = v.to_bits();
    let sign = (bits >> 16) & 0x8000;
    let exponent = ((bits >> 23) & 0xFF) as i32;
    let mantissa = bits & 0x007F_FFFF;
    if exponent == 0xFF {
        return sign | 0x7C00 | if mantissa != 0 { 0x200 } else { 0 };
    }
    let e = exponent - 127 + 15;
    if e >= 31 {
        return sign | 0x7C00;
    }
    // The 24-bit significand, and how many of its low bits the half drops.
    let (significand, drop) = if e <= 0 {
        if e < -10 {
            return sign;
        }
        (mantissa | 0x0080_0000, (14 - e) as u32)
    } else {
        (mantissa, 13)
    };
    let mut half = significand >> drop;
    let rest = significand & ((1 << drop) - 1);
    let halfway = 1 << (drop - 1);
    if rest > halfway || (rest == halfway && half & 1 == 1) {
        half += 1; // a carry into the exponent is the correct next value
    }
    sign | (if e <= 0 { half } else { ((e as u32) << 10) + half })
}

/// The word of `fields`, with the numbers of `source`. `None` if a source has
/// no number.
fn pack(fields: &[FieldRule], source: &dyn Fn(&str) -> Option<f32>) -> Option<u32> {
    let mut out = 0;
    for f in fields {
        let mut v = 1.0;
        for factor in &f.factors {
            match (source(factor), &f.if_missing) {
                (Some(x), _) => v *= x,
                (None, Some(missing)) => {
                    v = missing.value;
                    break;
                }
                (None, None) => return None,
            }
        }
        if let Some(constant) = &f.constant {
            v = constant.value;
        }
        for (name, off) in &f.zero_when {
            if source(name)? == *off {
                v = 0.0;
            }
        }
        out |= encode(f.encode, f.width, v / f.divide.unwrap_or(1.0)) << f.shift;
    }
    Some(out)
}

fn encode(rule: Encode, width: u32, v: f32) -> u32 {
    let max = if width >= 32 { u32::MAX } else { (1 << width) - 1 };
    let unorm = |x: f32| ((x.clamp(0.0, 1.0) * max as f32).round() as u32).min(max);
    match rule {
        Encode::Unorm => unorm(v),
        Encode::UnormSqrt => unorm(v.max(0.0).sqrt()),
        Encode::Half => f32_to_half(v),
        Encode::Uint => (v.max(0.0).round() as u32).min(max),
        Encode::Nonzero => (v != 0.0) as u32,
    }
}

/// `name` or `name.<index>` to the number.
fn source(sources: &BTreeMap<String, Vec<f32>>, name: &str) -> Option<f32> {
    if let Some(v) = sources.get(name) {
        return v.first().copied();
    }
    let (base, index) = name.rsplit_once('.')?;
    sources.get(base)?.get(index.parse::<usize>().ok()?).copied()
}

fn component(letter: &str) -> Option<u8> {
    ["x", "y", "z", "w"].iter().position(|c| *c == letter).map(|c| c as u8)
}

/// What a leaf name is, by the prefixes of the table.
enum Leaf<'a> {
    /// A word of a layer of the material block.
    LayerWord { layer: &'a str, word: &'a str },
    /// A public parameter, with its component.
    Param { name: &'a str, component: Option<u8> },
    Palette { entry: u32, word: &'a str },
    Other,
}

/// The graph input of a palette field. It is never folded: the add-on
/// connects it.
fn palette_live(entry: u32, f: &PaletteField) -> Live {
    let part = match f.part {
        PalettePart::Diffuse => "Diffuse",
        PalettePart::Specular => "Specular",
        PalettePart::Gloss => "Gloss",
        PalettePart::Decal => "Decal",
    };
    Live {
        name: format!("Palette Entry {entry} {part}"),
        component: f.component,
        class: LiveClass::Palette { entry, part: f.part },
        foldable: false,
        sqrt: f.sqrt,
    }
}

/// A [`Binding`] from a table and the values of one material.
pub struct TableBinding<'a> {
    table: &'a Table,
    material: &'a MaterialValues,
}

impl<'a> TableBinding<'a> {
    pub fn new(table: &'a Table, material: &'a MaterialValues) -> Self {
        TableBinding { table, material }
    }

    /// The member of the material block that `leaf` is.
    fn member<'n>(&self, leaf: &'n str) -> Option<&'n str> {
        leaf.strip_prefix(self.table.material_block.as_str())
    }

    /// `<layer array>[k].<word>` to the name of layer `k` and the word.
    fn array_layer<'n>(&self, member: &'n str) -> Option<(&'a str, &'n str)> {
        let rest = member.strip_prefix(self.table.layer_array.as_deref()?)?.strip_prefix('[')?;
        let (index, word) = rest.split_once("].")?;
        Some((self.table.layer_names.get(index.parse::<usize>().ok()?)?.as_str(), word))
    }

    fn classify<'n>(&self, leaf: &'n str) -> Leaf<'n>
    where
        'a: 'n,
    {
        if let Some(rest) = self.member(leaf) {
            if let Some((layer, word)) = self.array_layer(rest) {
                return Leaf::LayerWord { layer, word };
            }
            let param = |name: &'n str| -> &'n str { self.table.parameter_names.get(name).map_or(name, String::as_str) };
            return match rest.split_once('.') {
                Some((name, c)) if component(c).is_some() => Leaf::Param { name: param(name), component: component(c) },
                Some((layer, word)) => Leaf::LayerWord { layer, word },
                None => Leaf::Param { name: param(rest), component: None },
            };
        }
        if let Some(rest) = leaf.strip_prefix(self.table.palette.entries_prefix.as_str()) {
            if let Some((index, word)) = rest.split_once("].") {
                if let Ok(entry) = index.parse::<u32>() {
                    return Leaf::Palette { entry, word };
                }
            }
        }
        Leaf::Other
    }

    fn layer_word(&self, layer: &str, word: &str) -> Option<u32> {
        let sources = &self.material.layers.get(layer)?.sources;
        pack(self.table.layer_words.get(word)?, &|name| source(sources, name))
    }

    /// A source of a word of the material itself. An attribute that the
    /// material file does not have is 0, as for [`AttributeRule`].
    fn material_source(&self, name: &str) -> Option<f32> {
        if let Some(param) = name.strip_prefix("param.") {
            return source(&self.material.params, param);
        }
        if let Some(attribute) = name.strip_prefix("material.") {
            return Some(source(&self.material.attributes, attribute).unwrap_or(0.0));
        }
        let virtual_input = name.strip_prefix("virtual.")?;
        Some(self.material.virtual_inputs.contains(&virtual_input.to_ascii_lowercase()) as u32 as f32)
    }

    /// The word of a member of the material block that has rules of its own.
    fn block_word(&self, member: &str) -> Option<u32> {
        if let Some(fields) = self.table.material_words.get(member) {
            return pack(fields, &|name| self.material_source(name));
        }
        let layer = self.table.texture_ids.get(member)?;
        let index = self.table.layer_names.iter().position(|name| name == layer)? as u32;
        Some(index * 0x0101_0101)
    }

    fn instance_float(&self, leaf: &str) -> Option<f32> {
        let key = match self.material.mesh.get(leaf) {
            Some(MeshSource::Instance(name)) => name.as_str(),
            Some(_) => return None,
            None => leaf,
        };
        self.table.instance_floats.get(key).copied()
    }
}

impl Binding for TableBinding<'_> {
    fn external(&self, leaf: &str) -> bool {
        match self.material.mesh.get(leaf) {
            Some(MeshSource::Attribute { .. } | MeshSource::ViewDistance) => true,
            Some(_) => false,
            None => {
                leaf.starts_with(self.table.stage_input_prefix.as_str())
                    || leaf.starts_with("builtin.")
                    || self.table.view_prefixes.iter().any(|p| leaf.starts_with(p.as_str()))
            }
        }
    }

    fn constant(&self, leaf: &str) -> Option<f32> {
        match self.material.mesh.get(leaf) {
            Some(MeshSource::Constant(v)) => Some(*v),
            Some(_) => None,
            None => self.table.view_constants.get(leaf).map(|rule| rule.value),
        }
    }

    fn value(&self, kind: Kind, leaf: &str) -> Option<u32> {
        if let Some((image, c)) = leaf.strip_prefix("size(").and_then(|rest| rest.rsplit_once(").")) {
            let (width, height) = *self.material.texture_sizes.get(image)?;
            let v = match c {
                "x" => width,
                "y" => height,
                _ => return None,
            };
            return Some(match kind {
                Kind::F | Kind::Tex => (v as f32).to_bits(),
                Kind::I | Kind::B => v,
            });
        }
        if let Some(word) = self.member(leaf).and_then(|member| self.block_word(member)) {
            // A member that a build declares as a float holds the word as a
            // float number: the shader converts it back to an integer.
            return Some(match kind {
                Kind::F | Kind::Tex => (word as f32).to_bits(),
                Kind::I => word,
                Kind::B => (word != 0) as u32,
            });
        }
        if let Some(rule) = self.table.material_attributes.get(leaf) {
            let v = source(&self.material.attributes, &rule.attribute).or(rule.absent.as_ref().map(|a| a.value))?;
            let v = match rule.encode {
                AttributeEncode::Plain => v,
                AttributeEncode::LinearGlow => 400.0 * v * v,
            } / rule.divide.unwrap_or(1.0);
            return Some(match kind {
                Kind::F | Kind::Tex => v.to_bits(),
                Kind::I => v as i32 as u32,
                Kind::B => (v != 0.0) as u32,
            });
        }
        if let Some(rule) = self.table.virtual_inputs.get(leaf) {
            let v = self.material.virtual_inputs.contains(&rule.virtual_input.to_ascii_lowercase()) as u32 as f32;
            return Some(match kind {
                Kind::F | Kind::Tex => v.to_bits(),
                Kind::I | Kind::B => v as u32,
            });
        }
        match self.classify(leaf) {
            Leaf::LayerWord { layer, word } => self.layer_word(layer, word),
            Leaf::Param { name, component } => {
                let v = *self.material.params.get(name)?.get(component.unwrap_or(0) as usize)?;
                Some(match kind {
                    Kind::F | Kind::Tex => v.to_bits(),
                    Kind::I => v as i32 as u32,
                    Kind::B => (v != 0.0) as u32,
                })
            }
            Leaf::Palette { .. } => None,
            Leaf::Other => {
                if let Some(rule) = self.table.instance_words.get(leaf) {
                    return match &rule.word {
                        InstanceValue::Word(w) => Some(*w),
                        InstanceValue::Named(name) if name == "has_palette" => Some(self.material.has_palette as u32),
                        InstanceValue::Named(_) => None,
                    };
                }
                self.instance_float(leaf).map(f32::to_bits)
            }
        }
    }

    fn live(&self, leaf: &str, field: Option<(u32, u32)>, _unpack: Unpack) -> Result<Live, String> {
        let no_rule = || match field {
            Some((shift, width)) => format!("packed field without a rule: {leaf}[{shift}:{width}]"),
            None => format!("input without a rule: {leaf}"),
        };
        if let (Some(rule), None) = (self.table.material_attributes.get(leaf), field) {
            if let Some(name) = &rule.input {
                let nonzero = |a: &String| self.material.attributes.get(a).is_some_and(|v| v.iter().any(|x| *x != 0.0));
                let controlled = rule.controlled_with.as_ref().is_some_and(nonzero);
                return Ok(Live { name: name.clone(), component: None, class: LiveClass::Parameter, foldable: !controlled, sqrt: false });
            }
        }
        if let (Some(rule), None) = (self.table.virtual_inputs.get(leaf), field) {
            return Ok(Live { name: rule.input.clone(), component: None, class: LiveClass::Parameter, foldable: true, sqrt: false });
        }
        if let (Some(fields), Some((shift, width))) = (self.member(leaf).and_then(|m| self.table.material_words.get(m)), field) {
            let f = fields.iter().find(|f| (f.shift, f.width) == (shift, width)).ok_or_else(no_rule)?;
            return Ok(Live { name: f.name.clone(), component: f.component, class: LiveClass::PackedField, foldable: true, sqrt: false });
        }
        if let (Some(word), Some((shift, width))) = (self.table.palette.palette_words.get(leaf), field) {
            let f = word.fields.iter().find(|f| (f.shift, f.width) == (shift, width)).ok_or_else(no_rule)?;
            return Ok(palette_live(word.entry, f));
        }
        match (self.classify(leaf), field) {
            (Leaf::LayerWord { layer, word }, Some((shift, width))) => {
                let fields = self.table.layer_words.get(word).ok_or_else(no_rule)?;
                let f = fields.iter().find(|f| (f.shift, f.width) == (shift, width)).ok_or_else(no_rule)?;
                Ok(Live {
                    name: format!("{layer} {}", f.name),
                    component: f.component,
                    class: LiveClass::PackedField,
                    foldable: true,
                    sqrt: false,
                })
            }
            (Leaf::Param { name, component }, None) => Ok(match component {
                Some(3) => Live { name: format!("{name} W"), component: None, class: LiveClass::Parameter, foldable: true, sqrt: false },
                c => Live { name: name.to_owned(), component: c, class: LiveClass::Parameter, foldable: true, sqrt: false },
            }),
            (Leaf::Palette { entry, word }, Some((shift, width))) => {
                let fields = self.table.palette.words.get(word).ok_or_else(no_rule)?;
                let f = fields.iter().find(|f| (f.shift, f.width) == (shift, width)).ok_or_else(no_rule)?;
                // Entry 1 is the first entry of the palette buffer.
                Ok(palette_live(entry + 1, f))
            }
            (Leaf::Other, Some((shift, width))) => {
                let rule = self.table.instance_words.get(leaf).ok_or_else(no_rule)?;
                let f = rule.fields.iter().find(|f| (f.shift, f.width) == (shift, width)).ok_or_else(no_rule)?;
                Ok(Live { name: f.name.clone(), component: f.component, class: LiveClass::Parameter, foldable: f.fold, sqrt: false })
            }
            (Leaf::Other, None) => {
                let name = match self.material.mesh.get(leaf) {
                    Some(MeshSource::Instance(name)) => name.clone(),
                    _ if self.table.instance_floats.contains_key(leaf) => leaf.to_owned(),
                    _ => return Err(no_rule()),
                };
                Ok(match self.table.instance_inputs.get(&name) {
                    Some(input) => Live { name: input.clone(), component: None, class: LiveClass::Parameter, foldable: false, sqrt: false },
                    None => Live { name, component: None, class: LiveClass::Parameter, foldable: true, sqrt: false },
                })
            }
            _ => Err(no_rule()),
        }
    }

    fn constant_texture(&self, image: &str) -> Option<[f32; 4]> {
        self.material.constant_textures.get(image).or_else(|| self.table.instance_textures.get(image)).copied()
    }

    fn derivative(&self) -> Option<f32> {
        self.table.screen_derivative.as_ref().map(|rule| rule.value)
    }

    /// The screen x axis follows the tangent of the surface, the y axis the
    /// bitangent: the derivatives of the position are the tangent frame
    /// (one axis for each texture coordinate), so they are not parallel.
    fn derivative_input(&self, which: Deriv, leaf: &str) -> Option<String> {
        let MeshSource::Attribute { attribute: MeshAttribute::Position, component } = self.material.mesh.get(leaf)? else {
            return None;
        };
        let axis = match which {
            Deriv::Dx => MeshAttribute::Tangent,
            Deriv::Dy => MeshAttribute::Bitangent,
            Deriv::Width => return None,
        };
        let wanted = MeshSource::Attribute { attribute: axis, component: *component };
        self.material.mesh.iter().find(|(_, source)| **source == wanted).map(|(name, _)| name.clone())
    }

    fn structural(&self, leaf: &str) -> bool {
        self.member(leaf).is_some_and(|member| self.table.texture_ids.contains_key(member))
    }

    fn packed_float(&self, leaf: &str) -> bool {
        self.member(leaf).is_some_and(|member| self.table.material_words.contains_key(member))
    }

    fn array_image(&self, image: &str, index: u32) -> Option<String> {
        let suffix = self.table.texture_arrays.get(image)?;
        Some(format!("{}_{suffix}", self.table.layer_names.get(index as usize)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fold::half_to_f32;

    #[test]
    fn half_floats_round_to_the_nearest() {
        assert_eq!(f32_to_half(1.0), 0x3C00);
        assert_eq!(f32_to_half(-2.0), 0xC000);
        assert_eq!(f32_to_half(1.5), 0x3E00);
        assert_eq!(f32_to_half(0.0), 0);
        assert_eq!(f32_to_half(65536.0), 0x7C00);
        assert_eq!(f32_to_half(2.0f32.powi(-24)), 0x0001);
        // 0.1 is between two halves: the nearest is 0x2E66.
        assert_eq!(f32_to_half(0.1), 0x2E66);
        // A tie goes to the even mantissa, and a carry goes into the exponent.
        assert_eq!(f32_to_half(1.0 + 1.0 / 2048.0), 0x3C00);
        assert_eq!(f32_to_half(2.0 - 1.0 / 4096.0), 0x4000);
        // Each half goes to itself.
        for h in (0..0x7C00u32).step_by(7) {
            assert_eq!(f32_to_half(half_to_f32(h)), h, "{h:#x}");
        }
    }
}
