//! The binding table of a shader family, and the values of one material by
//! the leaf names of its shader.
//!
//! The compiled shader gives the bit layout of each packed word (its own
//! unpack code). It does not say which material attribute the game puts in
//! each field: that rule runs outside the shader. [`Table`] is that rule, as
//! data (`data/<family>.json`, [`tables`], [`table_of`]). It holds format rules only: which
//! attribute goes into which bits and with which encoding. It holds no value
//! of a material.
//!
//! - [`MaterialValues`]: what the caller read from the material files:
//!   public parameters, the sources of each layer, and what each pixel input
//!   is ([`MeshSource`], from the vertex stage).
//! - [`TableBinding`]: a [`Binding`] for [`crate::variant::specialize`], from
//!   a table and the values of one material.
//! - Texture-matrix prefixes expand to slot-specific attribute rules. Static
//!   affine UV sources keep their exact coefficients for specialization.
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
//! Numeric lookup and packing in `values` distinguish invalid authored values
//! from absent sources before applying any binding defaults.
//! `engine_slots` is the engine's default texture of a slot with no picture,
//! by the `TexUsage` of the texture declaration ([`declaration_default`]), and
//! of a slot whose file does not load ([`failed_load_default`]).
//! `object` has the rules for the values that the object gives and for the
//! cover of a second material ([`ObjectRule`], [`CoverRule`]).

mod engine_slots;
mod object;
mod values;

pub use engine_slots::{NO_TEXTURE, SlotDefault, USAGE_DEFAULTS, USAGE_FALL_THROUGH, declaration_default, failed_load_default};
pub use object::{BitsAs, CoverRule, ObjectRule, ObjectValue, PlacedBuild, WordBits};

use values::{Source, pack, source};

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

use crate::contract::{LightingType, MeshAttribute, PalettePart};
use crate::graph::{Deriv, Kind};
use crate::picture::{PictureInput, PictureValue};
use crate::variant::{Binding, Live, LiveClass, Unpack};
use crate::vertex::{Assumption, Component};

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
    /// texture slot of the material names it; and `mtl_flags.<hex mask>`: 1
    /// if the material's `MtlFlags` has a bit of the mask. In a layer word
    /// also `texture_average.TexSlot<N>`: the header average brightness of
    /// the file of that slot of the layer material, 1 for a slot with no
    /// file ([`MaterialValues::texture_averages`]).
    #[serde(default)]
    pub factors: Vec<String>,
    /// The value of a field that the game data does not give, in place of
    /// the factors.
    #[serde(default)]
    pub constant: Option<ViewConstant>,
    /// The value when a factor is absent; an invalid authored factor refuses.
    /// It is for a field that the shader reads only with a generation flag
    /// that also gives the factor its parameter, in a word with other fields
    /// that are always read.
    #[serde(default)]
    pub if_missing: Option<ViewConstant>,
    /// The product is divided by this number.
    #[serde(default)]
    pub divide: Option<f32>,
    /// Source to number: the field is 0 when a source has its number. For a
    /// field that a mode of the layer turns off.
    #[serde(default)]
    pub zero_when: BTreeMap<String, f32>,
    /// The tint of a diffuse colour of a layer, `layer.<attribute>.<index>`:
    /// one more factor, which is 1 if the layer's `TintMode` is not 0 or 1
    /// (WOR-2877; LIVE 5.0 `StarCitizen.exe`, `0x14066bd09` in the packer
    /// `0x14066bc90`).
    #[serde(default)]
    pub diffuse_tint: Option<String>,
    /// The tint that the engine puts on a specular colour of a layer.
    #[serde(default)]
    pub metal_tint: Option<MetalTint>,
}

/// The tint of a specular colour of a layer, on top of the factors of the
/// field (WOR-2860; LIVE 5.0 `StarCitizen.exe`, `0x14066be24` in the packer
/// `0x14066bc90`). The layer's `TintMode` must be 0 or 2 (1 tints the albedo
/// only). With `ShadingModel` 4 the factor is the tint. With each other model
/// it is the tint over its largest channel, and only for a metal: the largest
/// channel of `specular` is above 0.25 and the tint is not black.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetalTint {
    /// The specular colour that the metal test reads, before the average of
    /// the spec map.
    pub specular: String,
    /// The tint colour of the layer.
    pub tint: String,
}

impl FieldRule {
    /// The names of all sources that the field can read.
    pub fn sources(&self) -> impl Iterator<Item = &str> {
        let tint = self.metal_tint.iter().flat_map(|t| [&*t.specular, &*t.tint, values::TINT_MODE, values::SHADING_MODEL]);
        let diffuse = self.diffuse_tint.iter().flat_map(|t| [&**t, values::TINT_MODE]);
        self.factors.iter().chain(self.zero_when.keys()).map(String::as_str).chain(tint).chain(diffuse)
    }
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

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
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

/// How the game adds the colour of a forward pass to what is behind the
/// surface: the blend state of the pass in the technique of the shader. `c`
/// is the first render target, `o` the second.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Blend {
    /// No blend state: `c.rgb`, in place of what is behind.
    Opaque,
    /// `SrcBlend = ONE, DestBlend = ONE`: `c.rgb + behind`.
    Additive,
    /// `SrcBlend = ONE, DestBlend = InvSrcAlpha`: `c.rgb + (1 - c.a) * behind`.
    Premultiplied,
    /// `SrcBlend = SrcAlpha, DestBlend = InvSrcAlpha`: `c.a * c.rgb + (1 - c.a) * behind`.
    Alpha,
    /// `SrcBlend = ONE, DestBlend = INV_SRC1_COLOR`: `c.rgb + (1 - o.rgb) * behind`.
    DualSource,
    /// `SrcBlend = SRC1_ALPHA, DestBlend = ONE_MINUS_SRC1_ALPHA`:
    /// `o.a * c.rgb + (1 - o.a) * behind`. The first target's alpha can
    /// carry depth metadata and is not the opacity (old Hair).
    Source1Alpha,
    /// `SrcBlend = ONE, DestBlend = SRC_ALPHA`: `c.rgb + c.a * behind` (the
    /// wet layer of `Eye`, `%EYE_SPECULAR_OVERLAY`).
    OneSrcAlpha,
}

/// The lighting of a family whose forward pass lights the surface itself
/// (lighting type `glass`). The export cuts the lit colour at the lighting
/// ([`crate::translate_lit`], [`crate::tidy::lit`]) and gives Blender the
/// surface values. A shader that does not fit the rules has no graph.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LitRule {
    /// The resources whose reads are light ([`crate::light::LightRule`]).
    pub light: Vec<String>,
    /// The generation flag that turns the lighting of the pass on (`UIMesh`:
    /// `SCENE_LIGHTING`). A material without it has the forward pass with no
    /// lighting (lighting type `unlit`). No flag: each material is lit.
    #[serde(default)]
    pub flag: Option<String>,
    /// The generation flag that turns the lighting off: its technique draws
    /// another pass with no lighting (ScopePBR `%MASK` draws
    /// `ScopePBRMaskPS`, which writes no light).
    #[serde(default)]
    pub not_flag: Option<String>,
    /// The names of the values at the cut.
    pub roles: crate::tidy::lit::Roles,
}

impl LitRule {
    /// True if a material with the generation flags `flags` is lit.
    pub fn lights(&self, flags: &[String]) -> bool {
        self.flag.as_ref().is_none_or(|flag| flags.contains(flag))
            && self.not_flag.as_ref().is_none_or(|flag| !flags.contains(flag))
    }
}

/// One forward pass of a family with no G-buffer pass.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForwardPass {
    /// The entry point of the pixel shader.
    pub entry: String,
    /// Alpha-only pass drawn before the additive colour pass. Together they
    /// form a premultiplied blend. Both entries must exist in the cache.
    #[serde(default)]
    pub alpha_entry: Option<String>,
    /// Vertex entry of this pass, when different from the G-buffer entry.
    #[serde(default)]
    pub vertex_entry: Option<String>,
    /// The generation flag that selects this pass (`#if %FLAG` around the
    /// pass in the technique). No flag: the pass of all other materials.
    #[serde(default)]
    pub flag: Option<String>,
    /// A material with this generation flag is not drawn in this pass. The
    /// transparent pass of `Illum` has `DECAL`: the shader script of such a
    /// material declares it a `Decal` (`STANDARDSGLOBAL`), and the engine
    /// draws it as a decal, so it keeps the G-buffer pass.
    #[serde(default)]
    pub not_flag: Option<String>,
    /// The blend of the pass for a material with the additive flag, or for
    /// all materials if the pass has no `alpha_blend_flag`.
    pub blend: Blend,
    /// The runtime flag that the game adds for a material that is not
    /// additive. Then the blend is [`Blend::Alpha`].
    #[serde(default)]
    pub alpha_blend_flag: Option<String>,
    /// The pass has no blend state and no `IgnoreMaterialState`, so the
    /// engine blends as the material says: [`Blend::Additive`] with the
    /// additive flag, [`Blend::Alpha`] with an opacity below 1, else `blend`.
    #[serde(default)]
    pub material_state: bool,
    /// The runtime flags of an object in the transparent pass of a G-buffer
    /// family (the G-buffer has its own). Only the flags that the cache
    /// compiles into the pass's entry point. A pure forward pass takes the
    /// table's `runtime_flags`, so it has none here.
    #[serde(default)]
    pub runtime_flags: Vec<String>,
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
    /// False: the material controls this value, so it stays an input at 0.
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

impl AttributeEncode {
    /// The shader value the game makes from the attribute number `v`.
    pub fn encode(self, v: f32) -> f32 {
        match self {
            AttributeEncode::Plain => v,
            AttributeEncode::LinearGlow => 400.0 * v * v,
        }
    }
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
    /// A present attribute without the requested component is invalid and
    /// cannot use this absent default.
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

/// The variants of a family that read the mesh steps ([`Table::mesh_steps`]).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeshSteps {
    /// Shader flags (`%NAME`) that a variant has all of.
    pub flags: Vec<String>,
    /// Where the shader takes these derivatives.
    pub why: String,
}

impl MeshSteps {
    /// True when the flags of a material (its `StringGenMask`) have each
    /// flag of the rule.
    pub fn applies(&self, string_gen_mask: &str) -> bool {
        let tokens: Vec<&str> = string_gen_mask.split('%').filter(|t| !t.is_empty()).collect();
        self.flags.iter().all(|flag| tokens.iter().any(|t| t.eq_ignore_ascii_case(flag.trim_start_matches('%'))))
    }
}

/// The materials of a family whose vertex shader unpacks the bits of the vertex
/// colour ([`Table::packed_color`]).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackedColor {
    /// The shader flag (`%NAME`) of such a material.
    pub flag: String,
    /// A public parameter that also has to be other than 0, if there is one.
    /// Its default in the shader is 0.
    #[serde(default)]
    pub parameter: Option<String>,
    /// Where the shader unpacks the colour.
    pub why: String,
}

impl PackedColor {
    /// True for a material with these flags (its `StringGenMask`).
    /// `parameter` gives the authored value of a public parameter.
    pub fn applies(&self, string_gen_mask: &str, parameter: impl Fn(&str) -> Option<f32>) -> bool {
        let flag = self.flag.trim_start_matches('%');
        string_gen_mask.split('%').any(|token| token.eq_ignore_ascii_case(flag))
            && self.parameter.as_deref().is_none_or(|name| parameter(name).is_some_and(|value| value != 0.0))
    }
}

/// The materials that draw a model as a grid of pictures of the object, one for
/// each direction ([`Table::pictures`], [`crate::picture`]).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pictures {
    /// The shader flag (`%NAME`) of such a material.
    pub flag: String,
    /// Which shaders the game draws them with.
    pub why: String,
}

impl Pictures {
    /// True for a material with these flags (its `StringGenMask`).
    pub fn applies(&self, string_gen_mask: &str) -> bool {
        let flag = self.flag.trim_start_matches('%');
        string_gen_mask.split('%').any(|token| token.eq_ignore_ascii_case(flag))
    }
}

/// The rule [`Table::pixel_derivatives`].
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PixelDerivatives {
    /// Where the shader takes these derivatives, and what for.
    pub why: String,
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

/// One channel of a texture that the game fills at run time, with the value
/// it has at each point ([`crate::variant::Binding::constant_channel`]).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConstantChannel {
    pub channel: u8,
    pub value: f32,
    /// Why this value. The note starts with the word "assumed".
    pub assumed: String,
}

/// A layer that the shader reads and the material does not have. With an
/// empty `copy`, the graph uses the table's [`DefaultLayer`] for its words and
/// its own images (each the `absent` value of its slot). Else it uses the
/// words and the images of the first layer of `copy` that the material has or
/// that is a default layer. `channel`: the channel of a texture that weights
/// the layer in the blend, with its value for a missing layer (0: the layer
/// has no effect, so its copied values do not change the result).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MissingLayer {
    #[serde(default)]
    pub copy: Vec<String>,
    #[serde(default)]
    pub channel: Option<LayerChannel>,
    /// Why. The note starts with "assumed", or with "engine" when it states
    /// what the game executable does.
    pub why: String,
}

/// The sources (`layer.`, `material.`, `param.` as in [`LayerValues`]) of a
/// layer that the material does not have: the values that the engine packs
/// for it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DefaultLayer {
    pub sources: BTreeMap<String, Vec<f32>>,
    /// Where the engine gives these values. The note starts with "engine".
    pub engine: String,
}

/// What the engine draws for a layer that the material has and whose file is
/// not in the archive: the layer keeps its own attributes over the engine's
/// default block. Not the [`DefaultLayer`]: that layer is not there at all.
/// With `no_path` the same is true for a layer entry with no file name.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MissingLayerFile {
    /// The `material.` and `param.` sources of the default block.
    pub sources: BTreeMap<String, Vec<f32>>,
    /// Each name of `layer_textures` to the engine's default texture of the
    /// slot, from the root of the game data.
    pub textures: BTreeMap<String, String>,
    /// A layer entry with an empty `Path` is such a layer too. False: the
    /// layer counts as not there, and the engine was not read for this case.
    #[serde(default)]
    pub no_path: bool,
    /// Where the engine gives these values. The note starts with "engine".
    pub engine: String,
}

/// One channel of a texture, at a value, for a missing layer.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerChannel {
    pub image: String,
    pub channel: u8,
    pub value: f32,
}

/// A uniform that is a value of the mesh or the view at the shaded point.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UniformSource {
    pub source: MeshSource,
    /// Why the uniform is this value. The note starts with the word "assumed".
    pub assumed: String,
}

/// A half-float field of a view word that the shader reads by its bits
/// (`UnpackHalf2(asuint(word))`), and the `view` input that it is (WOR-1269).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewField {
    pub shift: u32,
    pub width: u32,
    /// The name of the float `view` input ([`crate::bind::NAMED_VIEW_INPUTS`]).
    pub input: String,
    /// What the field is in the engine, and why the material gives it.
    pub why: String,
}

/// A float view value that the engine sets for each frame from the state of
/// the scene, and the `view` input that it is (the exposure state, WOR-1547).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewInput {
    /// The name of the float `view` input ([`crate::bind::NAMED_VIEW_INPUTS`]).
    pub input: String,
    /// What the value is in the engine, and why the material gives it.
    pub why: String,
}

/// The channels of a texture whose slot has no file. The game binds a default
/// texture then, and the game data does not say which one. So the value is
/// not read from the game: it is assumed.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Absent {
    pub channels: [f32; 4],
    /// Why this value. It starts with the word "assumed" and names the place
    /// in the hand-made shader that does the same thing. A path of `blender_addon/` in it is that
    /// of the tag `last-material-builder`.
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
    /// A family with no G-buffer pass has [`Table::forward`] in its place.
    #[serde(default)]
    pub gbuffer_entry: Option<String>,
    /// The vertex entry point that the game pairs with `gbuffer_entry` (its
    /// technique in the shader file). Only its shaders give the pixel inputs.
    /// None: each vertex entry point of the family that fits.
    #[serde(default)]
    pub vertex_entry: Option<String>,
    /// The domain entry point of the pass, for a technique with tessellation
    /// (a hull and a domain shader after the vertex shader). Its shaders give
    /// the pixel inputs of a pixel shader that they link to. None: the pass
    /// has no tessellation.
    #[serde(default)]
    pub domain_entry: Option<String>,
    /// The passes of a family that the game draws with no lighting, in one
    /// pass that writes the final colour (group B of the plan: no G-buffer).
    /// A material uses the first pass whose `flag` it has, or a pass with no
    /// `flag`. In a G-buffer family each forward pass has a flag, and a
    /// material with that flag uses the pass in place of the G-buffer pass.
    #[serde(default)]
    pub forward: Vec<ForwardPass>,
    /// The forward pass of a G-buffer family for a material that the engine
    /// draws in its transparent pass: a material with the additive flag or
    /// with an opacity below 1 (`Illum`: technique `General`, pass `p0`,
    /// `IlluminationPS`). The pass has `material_state`. Its runtime flags
    /// are its own (`ForwardPass::runtime_flags`), not the G-buffer's: the
    /// cache compiles `IlluminationPS` with `%_RT_OBJECT_TINT` and
    /// `%_RT_DISSOLVE`, never with `%_RT_MOTION_VECTORS` or `%_RT_EMISSIVE`.
    #[serde(default)]
    pub transparent: Option<ForwardPass>,
    /// Main-view representation used if the preferred cache entry is absent:
    /// DisplayScreen's General pass, or the alpha/additive representation of
    /// UIMesh's default forward technique. Flag-selected entries stay separate.
    #[serde(default)]
    pub fallback: Option<ForwardPass>,
    /// For a family whose forward passes light the surface: the light and
    /// the role rules. None: the forward passes have no lighting.
    #[serde(default)]
    pub lit: Option<LitRule>,
    /// The runtime flags of an object when the game draws it in that pass.
    /// The export selects the compiled shader with the nearest flags.
    #[serde(default)]
    pub runtime_flags: Vec<String>,
    /// The compiled shader for an object that a planet places.
    #[serde(default)]
    pub placed_build: Option<PlacedBuild>,
    /// The runtime flag that the game adds for a material with an alpha test.
    #[serde(default)]
    pub alpha_test_flag: Option<String>,
    /// The runtime flag of a compiled shader that blends the material onto
    /// the surface below (a decal). Its targets have an opacity in place of
    /// the lighting model ([`crate::tidy::surface::blended`]).
    #[serde(default)]
    pub alpha_blend_flag: Option<String>,
    /// The generation flag of a material that the G-buffer pass always
    /// blends onto the surface below: the technique blends and the shader
    /// calls `SetGBufferBlending` (Eye `EYE_CARUNCLE_BLEND_OVERLAY`). Its
    /// targets are those of [`Table::alpha_blend_flag`].
    #[serde(default)]
    pub decal_flag: Option<String>,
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
    /// The variants whose screen derivatives of the position and of the UV
    /// sets are the mesh steps (`position_step_x` and so on): a variant
    /// with each flag of [`MeshSteps::flags`]. The exporter writes the steps
    /// into each mesh with a second UV set that has such a submaterial
    /// (`docs/decomposed-export-contract.md`, mesh steps).
    #[serde(default)]
    pub mesh_steps: Option<MeshSteps>,
    /// The materials whose vertex colour has packed values. The exporter writes
    /// the unpacked values of each vertex (`MeshAttribute::UnpackedColor`).
    #[serde(default)]
    pub packed_color: Option<PackedColor>,
    /// This table is only for the materials of the family with this flag, which
    /// draw a model as a grid of pictures ([`table_of`]). The exporter writes
    /// the box of such a model (`MeshAttribute::BoxPoint`), and the shader makes
    /// the normal in the axes of the object.
    #[serde(default)]
    pub pictures: Option<Pictures>,
    /// The screen derivatives of the first UV set are exact, per pixel of
    /// the render (`uv_pixel_x`, `uv_pixel_y`), with why. The exporter writes
    /// the UV metric into each mesh with a submaterial of the family
    /// (`docs/decomposed-export-contract.md`, UV metric).
    #[serde(default)]
    pub pixel_derivatives: Option<PixelDerivatives>,
    /// Word name to its fields, for each layer of the material block.
    #[serde(default)]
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
    #[serde(default)]
    pub palette: PaletteRule,
    /// Leaf name to the word of the instance.
    #[serde(default)]
    pub instance_words: BTreeMap<String, InstanceWord>,
    /// Leaf name to the attribute of the material that the game puts there.
    #[serde(default)]
    pub material_attributes: BTreeMap<String, AttributeRule>,
    /// Matrix uniform prefix to authored texture slot. Parsing expands each
    /// row/component to a material attribute of that slot.
    #[serde(default)]
    pub texture_matrices: BTreeMap<String, String>,
    /// Leaf name to the virtual input that makes it 1. It is 0 for a
    /// material that does not name that virtual input.
    #[serde(default)]
    pub virtual_inputs: BTreeMap<String, VirtualInputRule>,
    /// Leaf name of a uniform or a pixel input to the source that the graph
    /// reads in its place: a value of the mesh or the view (an input of the
    /// graph), or a constant. A rule here replaces the source that the
    /// vertex stage gives. For example, the engine's matrix from the pixel
    /// position to the world, read at pixel 0, 0, is the direction from the
    /// camera to the point; the `LayerBlend_V2` input `in.var.DECAL_TC.x`,
    /// which the graph cannot decode, is the constant 0.
    #[serde(default)]
    pub uniform_sources: BTreeMap<String, UniformSource>,
    /// Name of a value that the object gives, to its rule. As in
    /// `uniform_sources`, it replaces the source of the vertex stage.
    #[serde(default)]
    pub object_values: BTreeMap<String, ObjectRule>,
    /// The cover of a second material that the caller names.
    #[serde(default)]
    pub cover: Option<CoverRule>,
    /// Float values of the instance in its first state, by leaf name or by
    /// the name that the mesh binding gives ([`MeshSource::Instance`]).
    #[serde(default)]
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
    #[serde(default)]
    pub instance_textures: BTreeMap<String, [f32; 4]>,
    /// Textures of the view (a volume of the scene that the engine renders
    /// for each frame) that are one colour for each graph: the four channels,
    /// with why.
    #[serde(default)]
    pub view_textures: BTreeMap<String, Absent>,
    /// Texture name suffix (after `<layer>_`) to the slot of the layer's material.
    #[serde(default)]
    pub layer_textures: BTreeMap<String, TextureSlot>,
    /// Texture name to one of its channels that is a constant.
    #[serde(default)]
    pub constant_channels: BTreeMap<String, ConstantChannel>,
    /// Layer name to what the graph uses when the material does not have
    /// that layer ([`MissingLayer`]).
    #[serde(default)]
    pub missing_layers: BTreeMap<String, MissingLayer>,
    /// The words of a missing layer whose rule copies nothing.
    #[serde(default)]
    pub default_layer: Option<DefaultLayer>,
    /// What a layer has whose file is not in the archive.
    #[serde(default)]
    pub missing_layer_file: Option<MissingLayerFile>,
    /// Texture name to the slot of the material.
    #[serde(default)]
    pub material_textures: BTreeMap<String, TextureSlot>,
    /// Texture name to the path of a file that is the same for all materials.
    #[serde(default)]
    pub engine_textures: BTreeMap<String, String>,
    /// Texture name to why it has no file: the engine binds it at run time
    /// from the state of the scene (the picture behind a lens). A graph
    /// that reads one gets the shared missing-data graph (cause
    /// `runtime_value`).
    #[serde(default)]
    pub runtime_textures: BTreeMap<String, String>,
    /// Leaf name of a value to why no data has it: the engine sets it at run
    /// time from the state of the world (Vegetation: the season at the
    /// camera, `g_PlanetData.y`). A graph that still reads one with the
    /// material's values gets the shared missing-data graph (cause
    /// `runtime_value`).
    #[serde(default)]
    pub runtime_values: BTreeMap<String, String>,
    /// Storage buffer that a vertex shader of the family reads, to why the
    /// export has no data for it: the engine fills it at run time (Lightning:
    /// the atmosphere's out-scattering, `ScatteringQueryResults`). Such a
    /// vertex shader computes a value for each vertex that the graph has no
    /// input for (cause `per_vertex_value`). A buffer that is not listed
    /// stays a refusal, so a buffer that the export could fill shows up
    /// (WOR-1293).
    #[serde(default)]
    pub runtime_buffers: BTreeMap<String, String>,
    /// Leaf name of a view word that the shader reads by its bits, to its
    /// half-float fields that are `view` inputs (Vegetation: the season at
    /// the camera, the low half of `g_PlanetData.y`, is the input `season`).
    /// A field of the word with no rule here has no input.
    #[serde(default)]
    pub view_fields: BTreeMap<String, Vec<ViewField>>,
    /// Leaf name of a float view value to the `view` input that it is (the
    /// exposure state of the frame, `ExposureState[0].adaptedLuminance`, is
    /// the input `adapted_luminance`). The variant reads the input in its place.
    #[serde(default)]
    pub view_inputs: BTreeMap<String, ViewInput>,
    /// Names of the samplers that do not repeat the image.
    #[serde(default)]
    pub clamp_samplers: Vec<String>,
    /// Names of the samplers that give one texel, with no filter.
    #[serde(default)]
    pub point_samplers: Vec<String>,
    /// Texture name to why its texel fetch is the `view` input
    /// `view_dither`: a texture of noise that the game gives for each pixel
    /// and frame ([`crate::reads::plain_reads`]). The note starts with
    /// "assumed".
    #[serde(default)]
    pub dither_textures: BTreeMap<String, String>,
    /// Prefix of material leaves that only bend the mesh in the vertex stage
    /// (wind), to why the vertex stage has them at the probe's rest value: the
    /// export writes the mesh unbent, so the inputs of the pixel shader are
    /// those of the unbent mesh ([`TableBinding::vertex_value`]). The note
    /// starts with "assumed".
    #[serde(default)]
    pub still_uniforms: BTreeMap<String, String>,
    /// Name of a texture that only moves the mesh in the vertex stage (the
    /// water surface), to why it reads 0 there: the export writes the mesh at
    /// rest ([`crate::vertex::Probed::at_rest`]). The note starts with
    /// "assumed".
    #[serde(default)]
    pub still_textures: BTreeMap<String, String>,
    /// An integer parameter of the material that is the number of steps of a
    /// loop, to what the loop does. The graph has no loop, so the shader is
    /// translated for each number that a material has
    /// ([`crate::translate_pixel_with_counts`]). The note starts with "engine".
    #[serde(default)]
    pub loop_counts: BTreeMap<String, String>,
    /// The lighting model number that the shader writes, to the contract word.
    #[serde(default)]
    pub lighting_models: BTreeMap<String, LightingType>,
    /// The image branch that supplies screen emission and the diagnostic
    /// for a representative powered draw with unavailable glow.
    #[serde(default)]
    pub screen_emission: Option<ScreenEmission>,
}

/// How a screen pass obtains its emissive image.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ScreenEmission {
    /// Texture name in `material_textures`.
    pub texture: String,
    /// Generation flag that enables this image branch in the shader.
    pub generation_flag: String,
    /// Missing runtime glow diagnostic.
    pub missing_glow: String,
}

impl Table {
    /// Read and check a table.
    pub fn parse(json: &str) -> Result<Self, String> {
        let mut table: Table = serde_json::from_str(json).map_err(|e| e.to_string())?;
        for (prefix, slot) in &table.texture_matrices {
            for row in 0..4 {
                for (column, component) in ["x", "y", "z", "w"].into_iter().enumerate() {
                    let leaf = format!("{prefix}[{row}].{component}");
                    let rule = AttributeRule {
                        attribute: format!("{slot}.TexCoordMatrix.{}", row * 4 + column),
                        encode: AttributeEncode::Plain, divide: None, input: None,
                        controlled_with: None, absent: None,
                    };
                    if table.material_attributes.insert(leaf.clone(), rule).is_some() {
                        return Err(format!("duplicate texture matrix rule: {leaf}"));
                    }
                }
            }
        }
        // A G-buffer family can have forward passes that a flag selects (a
        // HairPBR `%HAIR_CAP` material draws only `HairPS`).
        let flagged = table.forward.iter().all(|p| p.flag.is_some());
        if table.gbuffer_entry.is_none() && table.forward.is_empty() || table.gbuffer_entry.is_some() && !flagged {
            return Err(format!(
                "{}: a table has a G-buffer entry or forward passes, not neither, and both only if each forward pass has a flag",
                table.family
            ));
        }
        for (word, fields) in table.layer_words.iter().chain(&table.material_words) {
            check_fields(word, fields.iter().map(|f| (f.shift, f.width)))?;
            let layer_word = table.layer_words.contains_key(word);
            for f in fields {
                if let Some(bad) = f.factors.iter().find(|n| layer_word && (n.starts_with("mtl_flags.") || n.starts_with("virtual."))) {
                    return Err(format!("{word}: the factor {bad} of {} is for a word of the material itself, not of a layer", f.name));
                }
                let slot = |t: &str| t.strip_prefix("TexSlot").is_some_and(|n| n.parse::<u8>().is_ok());
                let average = |n: &String| n.strip_prefix("texture_average.").map(|t| layer_word && slot(t));
                if let Some(bad) = f.factors.iter().find(|n| average(n) == Some(false)) {
                    return Err(format!("{word}: the factor {bad} of {} is texture_average.TexSlot<N> in a layer word", f.name));
                }
                if f.metal_tint.is_some() && !(layer_word && f.component.is_some_and(|c| c < 3)) {
                    return Err(format!("{word}: the metal_tint of {} is for a colour component 0 to 2 of a layer word", f.name));
                }
                if f.diffuse_tint.as_ref().is_some_and(|t| !(layer_word && t.starts_with("layer."))) {
                    return Err(format!("{word}: the diffuse_tint of {} is a layer.<attribute> in a layer word", f.name));
                }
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
                if let Some(bad) = f.factors.iter().find(|n| n.strip_prefix("mtl_flags.").is_some_and(|m| mtl_flags_mask(m).is_none())) {
                    return Err(format!("{word}: the factor {bad} of {} is mtl_flags.0x<mask>, a mask that is not 0", f.name));
                }
                if f.if_missing.as_ref().is_some_and(|c| !c.assumed.starts_with("assumed") || !c.value.is_finite()) {
                    return Err(format!("{word}: the value of {} for a missing source has a note that starts with \"assumed\"", f.name));
                }
            }
        }
        if let Some(rule) = &table.screen_emission
            && (table.gbuffer_entry.is_none() || !table.material_textures.contains_key(&rule.texture))
        {
            return Err(format!("{}: screen emission requires a G-buffer pass and a material texture", table.family));
        }
        if let Some(pass) = &table.transparent {
            if table.gbuffer_entry.is_none() || !pass.material_state || pass.flag.is_some() {
                return Err(format!(
                    "{}: a transparent pass is for a G-buffer family, blends as the material says and has no flag",
                    table.family
                ));
            }
        }
        if table.fallback.is_some() && table.gbuffer_entry.is_none() && table.forward.iter().all(|p| p.flag.is_some()) {
            return Err(format!("{}: a fallback needs a G-buffer or an unflagged default forward entry", table.family));
        }
        for pass in table.forward.iter().chain(&table.transparent).chain(&table.fallback) {
            if pass.alpha_entry.as_ref().is_some_and(|e| e.is_empty() || *e == pass.entry)
                || pass.alpha_entry.is_some() && (pass.blend != Blend::Premultiplied || pass.material_state || pass.alpha_blend_flag.is_some())
            {
                return Err(format!("{}: an alpha entry needs a distinct entry and a fixed premultiplied blend", table.family));
            }
        }
        if table.forward.iter().chain(table.fallback.iter().filter(|_| table.gbuffer_entry.is_none())).any(|p| !p.runtime_flags.is_empty()) {
            return Err(format!("{}: only a G-buffer family's forward pass has its own runtime flags", table.family));
        }
        if table.lit.is_some() && table.forward.is_empty() && table.transparent.is_none() && table.fallback.is_none() {
            return Err(format!("{}: a lit rule is for forward passes", table.family));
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
        for (image, rule) in &table.constant_channels {
            if !rule.assumed.starts_with("assumed") || !rule.value.is_finite() || rule.channel > 3 {
                return Err(format!("{image}: a constant channel is 0 to 3, a finite number with a note that starts with \"assumed\""));
            }
        }
        for (layer, rule) in &table.missing_layers {
            let bad_channel = rule.channel.as_ref().is_some_and(|c| c.channel > 3 || !c.value.is_finite());
            let noted = rule.why.starts_with("assumed") || rule.why.starts_with("engine");
            let filled = !rule.copy.is_empty() || table.default_layer.is_some();
            if !noted || !filled || bad_channel {
                return Err(format!(
                    "{layer}: a missing layer copies a layer or has the default layer, has a channel 0 to 3 at a finite value, and a note that starts with \"assumed\" or \"engine\""
                ));
            }
            if !table.layer_names.is_empty() && rule.copy.iter().chain([layer]).any(|l| !table.layer_names.contains(l)) {
                return Err(format!("{layer}: a missing layer and its copies are in layer_names"));
            }
        }
        if let Some(default) = &table.default_layer {
            if !default.engine.starts_with("engine") || default.sources.values().flatten().any(|v| !v.is_finite()) {
                return Err("default_layer: finite sources with a note that starts with \"engine\"".to_owned());
            }
        }
        if let Some(rule) = &table.missing_layer_file {
            let own = |name: &String| name.starts_with("material.") || name.starts_with("param.");
            if !rule.engine.starts_with("engine")
                || !rule.sources.iter().all(|(name, v)| own(name) && v.iter().all(|v| v.is_finite()))
                || !rule.textures.keys().eq(table.layer_textures.keys())
            {
                return Err("missing_layer_file: finite material and param sources, a texture for each of layer_textures, and a note that starts with \"engine\"".to_owned());
            }
        }
        for (image, rule) in &table.view_textures {
            if !rule.assumed.starts_with("assumed") || rule.channels.iter().any(|c| !c.is_finite()) {
                return Err(format!("{image}: a view texture is four finite numbers with a note that starts with \"assumed\""));
            }
        }
        for (image, why) in &table.runtime_textures {
            if why.trim().is_empty() || table.engine_textures.contains_key(image) {
                return Err(format!("{image}: a run-time texture says why it has no file and is not an engine texture"));
            }
        }
        for (buffer, why) in &table.runtime_buffers {
            if why.trim().is_empty() {
                return Err(format!("{buffer}: a run-time buffer says why the export has no data for it"));
            }
        }
        for (leaf, why) in &table.runtime_values {
            if why.trim().is_empty() || table.uniform_sources.contains_key(leaf) || table.view_constants.contains_key(leaf) {
                return Err(format!("{leaf}: a run-time value says why no data has it and has no other rule"));
            }
        }
        for (leaf, fields) in &table.view_fields {
            let other_rule = table.runtime_values.contains_key(leaf) || table.uniform_sources.contains_key(leaf);
            let bad = |f: &ViewField| {
                f.why.trim().is_empty()
                    || !crate::bind::NAMED_VIEW_INPUTS.contains(&f.input.as_str())
                    || f.width == 0
                    || f.shift + f.width > 32
            };
            if fields.is_empty() || other_rule || fields.iter().any(bad) || !table.view_prefixes.iter().any(|p| leaf.starts_with(p.as_str())) {
                return Err(format!(
                    "{leaf}: a view field is a field of a view word with no other rule, a known view input and a reason"
                ));
            }
        }
        for (leaf, rule) in &table.view_inputs {
            let other_rule = table.runtime_values.contains_key(leaf)
                || table.uniform_sources.contains_key(leaf)
                || table.view_constants.contains_key(leaf)
                || table.view_fields.contains_key(leaf);
            if rule.why.trim().is_empty() || other_rule || !crate::bind::NAMED_VIEW_INPUTS.contains(&rule.input.as_str()) {
                return Err(format!("{leaf}: a view input is a view value with no other rule, a known view input and a reason"));
            }
        }
        for (leaf, rule) in &table.uniform_sources {
            if !rule.assumed.starts_with("assumed") {
                return Err(format!("{leaf}: a uniform source has a note that starts with \"assumed\""));
            }
            let fits = match &rule.source {
                MeshSource::Picture(picture) => table.pictures.is_some() && picture.is_valid(),
                MeshSource::Dither(scale) => scale.is_finite(),
                _ => true,
            };
            if !fits {
                return Err(format!("{leaf}: a value of the picture grid has that component and is in a table with pictures; a dither is finite"));
            }
        }
        let mut object_leaves = BTreeSet::new();
        for (name, rule) in &table.object_values {
            rule.check(name)?;
            if let Some(leaf) = rule.leaves.iter().find(|leaf| table.has_rule(leaf) || !object_leaves.insert(*leaf)) {
                return Err(format!("{leaf}: a leaf of the value {name} of the object has no other rule"));
            }
            if let Some(field) = rule.field.as_ref().filter(|field| !table.instance_words.contains_key(&field.word)) {
                return Err(format!("{}: the word of the value {name} of the object is not in instance_words", field.word));
            }
        }
        if table.placed_build.as_ref().is_some_and(|build| table.gbuffer_entry.is_none() || build.why.trim().is_empty()) {
            return Err("the shader of a placed object is of a family with a G-buffer pass, and says why the game draws with it".to_owned());
        }
        if let Some(cover) = &table.cover {
            if let Some(leaf) = cover.words.keys().find(|leaf| table.has_rule(leaf) || object_leaves.contains(leaf)) {
                return Err(format!("{leaf}: a word of the cover has no other rule"));
            }
            if cover.why.trim().is_empty() {
                return Err("the cover says what its words are in the engine".to_owned());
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
        for (prefix, note) in &table.still_uniforms {
            if !note.starts_with("assumed") || !prefix.starts_with(table.material_block.as_str()) || *prefix == table.material_block {
                return Err(format!("{prefix}: a still uniform is a named part of the material block with a note that starts with \"assumed\""));
            }
        }
        for (texture, note) in &table.still_textures {
            if !note.starts_with("assumed") {
                return Err(format!("{texture}: the note of a still texture starts with \"assumed\""));
            }
        }
        for (leaf, note) in &table.loop_counts {
            if !note.starts_with("engine") || !leaf.starts_with(table.material_block.as_str()) || *leaf == table.material_block {
                return Err(format!("{leaf}: a loop count is a named part of the material block with a note that starts with \"engine\""));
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

impl ForwardPass {
    /// True if the pass draws a material with the generation flags `flags`.
    fn draws(&self, flags: &[String]) -> bool {
        self.flag.as_ref().is_none_or(|flag| flags.contains(flag))
            && self.not_flag.as_ref().is_none_or(|flag| !flags.contains(flag))
    }
}

/// The pass of a material in the forward pass `pass`: the runtime flags
/// `runtime_flags` and those that the blend adds.
fn forward_pass(pass: &ForwardPass, mut runtime_flags: Vec<String>, additive: bool, opacity: f32) -> Pass {
    let blend = match &pass.alpha_blend_flag {
        _ if pass.material_state && additive => Blend::Additive,
        _ if pass.material_state && opacity < 1.0 => Blend::Alpha,
        Some(flag) if !additive => {
            runtime_flags.push(flag.clone());
            Blend::Alpha
        }
        _ => pass.blend,
    };
    Pass { entry: pass.entry.clone(), alpha_entry: pass.alpha_entry.clone(), vertex_entry: pass.vertex_entry.clone(), runtime_flags, blend: Some(blend), selector: pass.flag.clone() }
}

/// The mask of a `mtl_flags.0x<mask>` factor; `None` if it is not hex or 0.
fn mtl_flags_mask(mask: &str) -> Option<u64> {
    u64::from_str_radix(mask.strip_prefix("0x")?, 16).ok().filter(|m| *m != 0)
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

/// The pass of one material: its entry point, the runtime flags of the
/// object in that pass (without the alpha test flag), and the blend (no
/// blend: the G-buffer).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pass {
    pub entry: String,
    pub alpha_entry: Option<String>,
    pub vertex_entry: Option<String>,
    pub runtime_flags: Vec<String>,
    pub blend: Option<Blend>,
    /// The generation flag by which the table picks this pass
    /// ([`ForwardPass::flag`]).
    pub selector: Option<String>,
}

impl Table {
    /// The pass of a material with these generation flags. `additive`: the
    /// material has the additive flag. `opacity`: the opacity of the
    /// material. `None`: the table has no pass for these flags.
    pub fn pass(&self, flags: &[String], additive: bool, opacity: f32) -> Option<Pass> {
        if let Some(entry) = &self.gbuffer_entry {
            // A flag can select a forward pass in place of the G-buffer pass:
            // the technique of the shader has no Z pass for that flag.
            if let Some(pass) = self.forward.iter().find(|p| p.draws(flags)) {
                return Some(forward_pass(pass, self.runtime_flags.clone(), additive, opacity));
            }
            // The engine draws a material with the additive flag or an
            // opacity below 1 in the transparent pass, not in the G-buffer.
            return Some(match &self.transparent {
                Some(pass) if (additive || opacity < 1.0) && pass.draws(flags) => {
                    forward_pass(pass, pass.runtime_flags.clone(), additive, opacity)
                }
                _ => Pass { entry: entry.clone(), alpha_entry: None, vertex_entry: self.vertex_entry.clone(), runtime_flags: self.gbuffer_flags(flags), blend: None, selector: None },
            });
        }
        let pass = self.forward.iter().find(|p| p.draws(flags))?;
        Some(forward_pass(pass, self.runtime_flags.clone(), additive, opacity))
    }

    /// The runtime flags of the G-buffer pass of a material with the
    /// generation flags `flags`.
    fn gbuffer_flags(&self, flags: &[String]) -> Vec<String> {
        let placed = self.placed_build.as_ref().filter(|build| !flags.contains(&build.not_flag));
        self.runtime_flags.iter().chain(placed.map(|build| &build.runtime_flag)).cloned().collect()
    }

    /// The transparent pass of a G-buffer family for these flags, for any
    /// opacity. The export uses it only when the shader cache has no
    /// G-buffer shader for the flags but has this one: the cache holds only
    /// the shaders that the game used, so the game draws the material only
    /// in this pass (WOR-964).
    pub fn transparent_pass(&self, flags: &[String], additive: bool, opacity: f32) -> Option<Pass> {
        let pass = self.transparent.as_ref().filter(|p| self.gbuffer_entry.is_some() && p.draws(flags))?;
        Some(forward_pass(pass, pass.runtime_flags.clone(), additive, opacity))
    }

    /// A main-view representation that can replace an absent preferred
    /// cache entry. A flagged forward pass has its own technique and cannot
    /// borrow the fallback of the unflagged default pass.
    pub fn fallback_pass(&self, flags: &[String], additive: bool, opacity: f32) -> Option<Pass> {
        self.transparent_pass(flags, additive, opacity).or_else(|| {
            if self.gbuffer_entry.is_none() && self.forward.iter().find(|p| p.draws(flags)).is_some_and(|p| p.flag.is_some()) {
                return None;
            }
            let pass = self.fallback.as_ref().filter(|p| p.draws(flags))?;
            let runtime = if self.gbuffer_entry.is_some() { pass.runtime_flags.clone() } else { self.runtime_flags.clone() };
            Some(forward_pass(pass, runtime, additive, opacity))
        })
    }

    /// The source of a pixel input scalar that the vertex stage found, or
    /// nothing if the input has no binding: the handedness sign, and a
    /// derived value that is not from exactly one named member of the
    /// instance. A product of uniforms that is one named member of the
    /// instance alone is that instance value.
    pub fn mesh_source(&self, component: &Component) -> Option<MeshSource> {
        match component {
            Component::Mesh { attribute, component } => {
                Some(MeshSource::Attribute { attribute: *attribute, component: *component })
            }
            Component::Constant(v) => Some(MeshSource::Constant(*v)),
            Component::UvAffine(coefficients) => Some(MeshSource::UvAffine(*coefficients)),
            Component::UvAffineCells(a) => Some(MeshSource::UvAffineCells(a.clone())),
            Component::Facing(expr) => Some(MeshSource::Facing(expr.clone())),
            Component::OfObject(expr) => Some(MeshSource::OfObject(expr.clone())),
            Component::ViewDistance => Some(MeshSource::ViewDistance),
            Component::ViewDepth => Some(MeshSource::ViewDepth),
            Component::ViewTangent(axis) => Some(MeshSource::ViewTangent(*axis)),
            Component::Screen(axis) => Some(MeshSource::Screen(*axis)),
            Component::Uniforms { factor, leaves } => match &leaves[..] {
                [leaf] if *factor == 1.0 && self.vertex_instance.contains_key(leaf) => {
                    Some(MeshSource::Instance(self.vertex_instance[leaf].clone()))
                }
                _ => Some(MeshSource::Uniforms { factor: *factor, leaves: leaves.clone() }),
            },
            // Two leaves: see `mesh_sources`. A texture that the vertex
            // shader reads is bound by the engine at run time (WOR-1335).
            Component::Handedness | Component::ScaledMesh { .. } | Component::VertexTexture(_) => None,
            Component::Derived(from) => {
                crate::vertex::instance_value(from, &self.vertex_instance).map(|name| MeshSource::Instance(name.clone()))
            }
        }
    }
}

impl Table {
    /// The sources of the leaves of a pixel shader: the inputs that the
    /// vertex stage found ([`Table::mesh_sources`]), and the uniforms with a
    /// rule in [`Table::uniform_sources`].
    pub fn pixel_sources(&self, inputs: &BTreeMap<String, Component>) -> BTreeMap<String, MeshSource> {
        let uniforms = self.uniform_sources.iter().map(|(leaf, rule)| (leaf.clone(), rule.source.clone()));
        let object = self.object_values.iter().flat_map(|(name, rule)| rule.sources(name, inputs));
        let object = object.map(|(leaf, value)| (leaf, MeshSource::Object(value)));
        inputs.iter().flat_map(|(leaf, c)| self.mesh_sources(leaf, c)).chain(uniforms).chain(object).collect()
    }

    /// True if a rule makes `leaf` a value of the object.
    pub fn is_object_value(&self, leaf: &str) -> bool {
        self.object_values.values().any(|rule| rule.leaves.iter().any(|l| l == leaf))
    }

    /// The bits of a word that each object has for itself and that a shader
    /// reads as a float ([`BitsAs`]): what a vertex shader makes of them is no
    /// constant. 0 for a leaf with none.
    pub fn object_word_bits(&self, leaf: &str) -> u32 {
        let fields = self.object_values.values().filter_map(|rule| rule.field.as_ref());
        fields.filter(|f| f.word == leaf && f.read != BitsAs::Integer).fold(0, |bits, f| bits | ((1 << f.width) - 1) << f.shift)
    }

    /// True for a leaf that a rule of the table gives a value or a source.
    fn has_rule(&self, leaf: &str) -> bool {
        self.uniform_sources.contains_key(leaf)
            || self.view_constants.contains_key(leaf)
            || self.runtime_values.contains_key(leaf)
            || self.view_fields.contains_key(leaf)
            || self.view_inputs.contains_key(leaf)
    }

    /// True for a pixel input that the graph does not take from the vertex
    /// stage: a rule of the table replaces it.
    pub fn replaces_input(&self, leaf: &str) -> bool {
        self.uniform_sources.contains_key(leaf)
            || self.view_constants.contains_key(leaf)
            || self.is_object_value(leaf)
    }

    /// The sources of the pixel input scalar `leaf`: the leaf and its
    /// [`Table::mesh_source`], or nothing. A mesh value times a product of
    /// uniforms ([`Component::ScaledMesh`]) is two leaves: the mesh value
    /// (`<leaf>*mesh`) and the product (`<leaf>*uniforms`). The variant reads
    /// `leaf` as the product of the two ([`Binding::product`]).
    pub fn mesh_sources(&self, leaf: &str, component: &Component) -> Vec<(String, MeshSource)> {
        let Component::ScaledMesh { attribute, component, factor, leaves } = component else {
            return self.mesh_source(component).map(|s| (leaf.to_owned(), s)).into_iter().collect();
        };
        let uniforms = Component::Uniforms { factor: *factor, leaves: leaves.clone() };
        let Some(uniforms) = self.mesh_source(&uniforms) else { return Vec::new() };
        let [mesh, product] = scaled_leaves(leaf);
        vec![(mesh, MeshSource::Attribute { attribute: *attribute, component: *component }), (product, uniforms)]
    }
}

/// The names of the two leaves of a [`Component::ScaledMesh`] input: the
/// mesh value and the product of uniforms.
fn scaled_leaves(leaf: &str) -> [String; 2] {
    [format!("{leaf}*mesh"), format!("{leaf}*uniforms")]
}

/// The place in `tables` of the table for a material of `family` with the flags
/// `string_gen_mask`: the one for its pictures ([`Table::pictures`]), else the one
/// of the family. The engine looks up a shader by name without case (a material
/// file may name `HologramCIG` `Hologramcig`).
pub fn table_of(tables: &[Table], family: &str, string_gen_mask: &str) -> Option<usize> {
    let find = |pictures: bool| {
        tables.iter().position(|t| {
            t.family.eq_ignore_ascii_case(family) && t.pictures.as_ref().map_or(!pictures, |rule| pictures && rule.applies(string_gen_mask))
        })
    };
    find(true).or_else(|| find(false))
}

/// The tables that the crate ships: one for each family that has one, and one
/// for the materials of a family that draw pictures ([`table_of`]).
pub fn tables() -> Result<Vec<Table>, String> {
    [
        include_str!("../data/HardSurface.json"),
        include_str!("../data/Illum.json"),
        include_str!("../data/MeshDecal.json"),
        include_str!("../data/LayerBlend_V2.json"),
        include_str!("../data/HumanSkin_V2.json"),
        include_str!("../data/Eye.json"),
        include_str!("../data/HairPBR.json"),
        include_str!("../data/Hair.json"),
        include_str!("../data/Hologram.json"),
        include_str!("../data/HologramCIG.json"),
        include_str!("../data/UIPlane.json"),
        include_str!("../data/UIMesh.json"),
        include_str!("../data/Cloth.json"),
        include_str!("../data/Layer.json"),
        include_str!("../data/GlassPBR.json"),
        include_str!("../data/Monitor.json"),
        include_str!("../data/DisplayScreen.json"),
        include_str!("../data/Organic.json"),
        include_str!("../data/HolographicProjection.json"),
        include_str!("../data/Shield.json"),
        include_str!("../data/Shield_Holo.json"),
        include_str!("../data/Vegetation.json"),
        include_str!("../data/Vegetation.pictures.json"),
        include_str!("../data/ScopePBR.json"),
        include_str!("../data/Scopes.json"),
        include_str!("../data/AuxMesh.json"),
        include_str!("../data/CharCustomizerHighlighting.json"),
        include_str!("../data/JumpPointTunnel.json"),
        include_str!("../data/Lightning.json"),
        include_str!("../data/QuantumDriveInternal.json"),
        include_str!("../data/SDFImpactGlow.json"),
    ]
    .iter()
    .map(|json| Table::parse(json))
    .collect()
}

/// What a pixel shader input is. The vertex stage decides it.
///
/// In JSON: `{"attribute": "uv", "component": 0}`, `{"constant": 1.0}`,
/// `{"instance": "<name>"}`, `{"view": "distance"}`, `{"view": "depth"}`,
/// `{"view_tangent": 0}`, `{"screen": 0}`, `{"camera_right": 0}` or
/// `{"uniforms": ["<leaf>", ...], "factor": 1.0}` ([`MeshSource::to_json`]).
/// A static UV transform is `{"uv_affine": [u, v, u2, v2, offset]}`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(from = "MeshSourceJson")]
pub enum MeshSource {
    /// One component of a mesh attribute.
    Attribute { attribute: MeshAttribute, component: u8 },
    /// The vertex shader writes this constant.
    Constant(f32),
    /// Static affine UV/UV2 coefficients followed by the offset.
    UvAffine([f32; 5]),
    /// The vertex shader makes it from data of the instance. The name is a
    /// key of [`Table::instance_floats`] and the name of the input.
    Instance(String),
    /// The distance from the camera to the point. The material gives it: the `view` input
    /// `view_distance` of the graph.
    ViewDistance,
    /// The depth of the point along the camera axis: the clip-space `w`
    /// ([`Component::ViewDepth`]). The material gives it: the `view` input `view_depth` of the
    /// graph.
    ViewDepth,
    /// One axis of the vector from the point to the camera in the tangent
    /// frame ([`Component::ViewTangent`]). The material gives it: the `view` input `view_tangent`
    /// of the graph.
    ViewTangent(u8),
    /// One axis of the position of the point on the screen
    /// ([`Component::Screen`]). The material gives it: the `view` input `screen_position` of the
    /// graph.
    Screen(u8),
    /// One axis of the camera's right direction in the world, length 1
    /// (a uniform of the view, [`Table::uniform_sources`]). The material gives it: the `view` input
    /// `camera_right` of the graph.
    CameraRight(u8),
    /// Affine UV coefficients whose texture matrix cells the material moves
    /// with time ([`crate::vertex::AffineCells`]): the variant writes each
    /// cell as its [`MaterialValues::moving`] expression of the `time` input,
    /// or as the value of the object ([`crate::vertex::OBJECT_SIZE`]).
    UvAffineCells(crate::vertex::AffineCells),
    /// A function of the view angle ([`Component::Facing`]): the variant
    /// computes it from the `view` inputs `view_tangent` and `view_distance`.
    /// Its JSON form is for a survey to print; a table cannot name one.
    Facing(crate::vertex::FacingExpr),
    /// A calculation of the vertex shader with a word of the object
    /// ([`Component::OfObject`]): the variant does it. As for
    /// [`MeshSource::Facing`], a table cannot name one.
    OfObject(crate::vertex::ObjectExpr),
    /// The vertex shader writes `factor` times the product of these uniform
    /// leaves of the vertex shader ([`Component::Uniforms`]). It is one
    /// number for each material: the binding gives each leaf the value that
    /// it gives a leaf of that name. A leaf with no value gives the product
    /// no value, except when another leaf is 0: then the product is 0 (the
    /// time 0 times a parameter that the material does not have).
    Uniforms { factor: f32, leaves: Vec<String> },
    /// A value that the object gives ([`Table::object_values`]). As for
    /// [`MeshSource::Facing`], a table cannot name one here.
    Object(ObjectValue),
    /// A value of the picture grid ([`crate::picture`]): the variant computes it.
    Picture(PictureInput),
    /// This number times the `view` input `view_dither`: the place of the pixel
    /// on the screen, in a shader that makes noise from it.
    Dither(f32),
}

impl MeshSource {
    /// The JSON form (see the type).
    pub fn to_json(&self) -> serde_json::Value {
        use serde_json::json;
        match self {
            MeshSource::Attribute { attribute, component } => json!({"attribute": attribute, "component": component}),
            MeshSource::Constant(v) => json!({"constant": v}),
            MeshSource::UvAffine(coefficients) => json!({"uv_affine": coefficients}),
            MeshSource::Instance(name) => json!({"instance": name}),
            MeshSource::ViewDistance => json!({"view": "distance"}),
            MeshSource::ViewDepth => json!({"view": "depth"}),
            MeshSource::ViewTangent(axis) => json!({"view_tangent": axis}),
            MeshSource::Screen(axis) => json!({"screen": axis}),
            MeshSource::CameraRight(axis) => json!({"camera_right": axis}),
            MeshSource::UvAffineCells(a) => json!({"uv_affine": a.base, "cells": a.cells}),
            MeshSource::Facing(expr) => json!({"facing": format!("{expr:?}")}),
            MeshSource::OfObject(expr) => json!({"of_object": format!("{expr:?}")}),
            MeshSource::Uniforms { factor, leaves } => json!({"uniforms": leaves, "factor": factor}),
            MeshSource::Object(value) => json!({"object": value.name, "component": value.component}),
            MeshSource::Picture(p) => json!({"picture": format!("{:?}", p.value), "component": p.component, "count": p.count}),
            MeshSource::Dither(scale) => json!({"dither": scale}),
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum MeshSourceJson {
    Attribute { attribute: MeshAttribute, component: u8 },
    Constant { constant: f32 },
    UvAffineCells { uv_affine: [f32; 5], cells: BTreeMap<String, [f32; 5]> },
    UvAffine { uv_affine: [f32; 5] },
    Instance { instance: String },
    View { view: ViewValue },
    ViewTangent { view_tangent: u8 },
    Screen { screen: u8 },
    CameraRight { camera_right: u8 },
    Uniforms { uniforms: Vec<String>, factor: f32 },
    Picture { picture: PictureValue, component: u8, count: String },
    Dither { dither: f32 },
}

/// The values of the view that a pixel input can be.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ViewValue {
    Distance,
    Depth,
}

impl From<MeshSourceJson> for MeshSource {
    fn from(j: MeshSourceJson) -> Self {
        match j {
            MeshSourceJson::Attribute { attribute, component } => MeshSource::Attribute { attribute, component },
            MeshSourceJson::Constant { constant } => MeshSource::Constant(constant),
            MeshSourceJson::UvAffineCells { uv_affine, cells } => {
                MeshSource::UvAffineCells(crate::vertex::AffineCells { base: uv_affine, cells })
            }
            MeshSourceJson::UvAffine { uv_affine } => MeshSource::UvAffine(uv_affine),
            MeshSourceJson::Instance { instance } => MeshSource::Instance(instance),
            MeshSourceJson::View { view: ViewValue::Distance } => MeshSource::ViewDistance,
            MeshSourceJson::View { view: ViewValue::Depth } => MeshSource::ViewDepth,
            MeshSourceJson::ViewTangent { view_tangent } => MeshSource::ViewTangent(view_tangent),
            MeshSourceJson::Screen { screen } => MeshSource::Screen(screen),
            MeshSourceJson::CameraRight { camera_right } => MeshSource::CameraRight(camera_right),
            MeshSourceJson::Uniforms { uniforms, factor } => MeshSource::Uniforms { factor, leaves: uniforms },
            MeshSourceJson::Picture { picture, component, count } => MeshSource::Picture(PictureInput { value: picture, component, count }),
            MeshSourceJson::Dither { dither } => MeshSource::Dither(dither),
        }
    }
}

/// The sources of one layer: `layer.<attribute>`, `material.<attribute>` and
/// `param.<public parameter>` to the numbers.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LayerValues {
    /// Empty vectors preserve invalid authored values, distinct from absence.
    pub sources: BTreeMap<String, Vec<f32>>,
    /// The layer has a material file that was read. Its `material.<attribute>`
    /// that the file does not have is then the engine's default, 0, as for the
    /// material itself ([`TableBinding`] `material_source`).
    pub has_material: bool,
}

/// What the caller read for one material.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MaterialValues {
    /// Public parameters of the material, with the defaults of the shader
    /// for those that the material file does not have. Empty vectors mark
    /// invalid authored values and must not select an absent default.
    pub params: BTreeMap<String, Vec<f32>>,
    /// Layer name (as in the shader's material block) to its sources.
    pub layers: BTreeMap<String, LayerValues>,
    /// Attributes of the material itself that are numbers. An empty vector
    /// marks an authored value that is unavailable, rather than absent.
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
    /// The material's authored `MtlFlags` bits (0 if it has none), for the
    /// `mtl_flags.<mask>` factors of its own words.
    pub mtl_flags: u64,
    /// Image name (as in the shader) to the width and height in texels of
    /// level 0 of the file that the material has for it. An image with no
    /// file has no entry: its size is not invented.
    pub texture_sizes: BTreeMap<String, (u32, u32)>,
    /// `<layer>_<texture slot>` (`Wear_TexSlot6`) of each slot of a layer
    /// material that names a file, to the average brightness in the header
    /// of the file (`None` if it is not known). The engine bakes it into the
    /// layer's words: the factor `texture_average.<slot>` (WOR-2129).
    pub texture_averages: BTreeMap<String, Option<f32>>,
    /// Attribute name (as in `attributes`, or its prefix before a `.<index>`
    /// of one element) to why the material has no value for it, for example
    /// a texture matrix that moves with time. The refusal of a graph that
    /// needs the value names this cause.
    pub unavailable: BTreeMap<String, String>,
    /// Attribute name with its element (`<slot>.TexCoordMatrix.<index>`) to
    /// the expression of the time that the engine gives it each frame: a
    /// texture matrix cell that a TexMod animates (WOR-1111). The cells of
    /// such a matrix that do not move are in `attributes`, each under its
    /// own name with the element.
    pub moving: BTreeMap<String, crate::time::TimeExpr>,
    /// Public parameters (names as in `params`) that the add-on controls
    /// after import: each stays an input also when its value is 0
    /// ([`crate::variant::Live::foldable`]). The caller fills it for one
    /// material (the controls of the character customizer, WOR-1670).
    pub live_params: BTreeSet<String>,
    /// The material has a cover ([`Table::cover`]).
    pub cover: bool,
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

/// The graph input of a palette field. It is never folded: the material connects it.
fn palette_live(entry: u32, f: &PaletteField) -> Live {
    let part = match f.part {
        PalettePart::Diffuse => "Diffuse",
        PalettePart::Specular => "Specular",
        PalettePart::Gloss => "Gloss",
        PalettePart::Decal => "Decal",
        PalettePart::Glass => "Glass",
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

    /// A layer that the material does not have and whose words are the
    /// table's [`DefaultLayer`].
    fn is_default(&self, layer: &str) -> bool {
        !self.material.layers.contains_key(layer)
            && self.table.default_layer.is_some()
            && self.table.missing_layers.get(layer).is_some_and(|rule| rule.copy.is_empty())
    }

    /// The layer whose values the graph uses for `layer`: itself (a layer of
    /// the material, or a default layer), or the first layer of its
    /// `missing_layers` copy list that is one of those.
    fn present<'s>(&'s self, layer: &'s str) -> Option<&'s str> {
        if self.material.layers.contains_key(layer) || self.is_default(layer) {
            return Some(layer);
        }
        let rule = self.table.missing_layers.get(layer)?;
        rule.copy.iter().map(String::as_str).find(|l| self.material.layers.contains_key(*l) || self.is_default(l))
    }

    /// Each layer that the material does not have and that the table fills,
    /// to the layer that it copies (itself for a default layer).
    pub fn copied_layers(&self) -> BTreeMap<String, String> {
        let missing = self.table.missing_layers.keys().filter(|l| !self.material.layers.contains_key(*l));
        missing.filter_map(|l| Some((l.clone(), self.present(l)?.to_owned()))).collect()
    }

    /// The layer that a leaf (or `leaf[shift:width]`) of the material block
    /// belongs to: a word of the layer, or the image indices of the layer.
    pub fn leaf_layer(&self, leaf: &str) -> Option<String> {
        let leaf = leaf.rsplit_once('[').filter(|(_, field)| field.ends_with(']') && field.contains(':')).map_or(leaf, |(l, _)| l);
        if let Some(layer) = self.member(leaf).and_then(|m| self.table.texture_ids.get(m)) {
            return Some(layer.clone());
        }
        match self.classify(leaf) {
            Leaf::LayerWord { layer, .. } => Some(layer.to_owned()),
            _ => None,
        }
    }

    fn layer_word(&self, layer: &str, word: &str) -> Option<u32> {
        let present = self.present(layer)?;
        let (sources, has_material) = match self.material.layers.get(present) {
            Some(values) => (&values.sources, values.has_material),
            None => (&self.table.default_layer.as_ref()?.sources, false),
        };
        pack(self.table.layer_words.get(word)?, &|name| match name.strip_prefix("texture_average.") {
            // A slot with no file: the engine keeps the constant alone.
            Some(slot) => match self.material.texture_averages.get(&format!("{present}_{slot}")) {
                Some(Some(value)) => Source::Value(*value),
                Some(None) => Source::Invalid,
                None => Source::Value(1.0),
            },
            None => match source(sources, name) {
                Source::Missing if has_material && name.starts_with("material.") => Source::Value(0.0),
                value => value,
            },
        })
    }

    /// A source of a word of the material itself. An attribute that the
    /// material file does not have is 0: the engine's material loader reads
    /// each lighting attribute over a default of 0 (Lumberyard
    /// `CInputLightMaterial`, `m_Smoothness(0)`; `MaterialHelpers` reads
    /// `Shininess` with `getAttr` and writes it only when it is not the
    /// default, so a file without it has 0). A present invalid attribute
    /// cannot select that default or a packed field's `if_missing` rule.
    fn material_source(&self, name: &str) -> Source {
        if let Some(param) = name.strip_prefix("param.") {
            return source(&self.material.params, param);
        }
        if let Some(attribute) = name.strip_prefix("material.") {
            return match source(&self.material.attributes, attribute) {
                Source::Missing => Source::Value(0.0),
                value => value,
            };
        }
        if let Some(mask) = name.strip_prefix("mtl_flags.") {
            return match mtl_flags_mask(mask) {
                Some(mask) => Source::Value((self.material.mtl_flags & mask != 0) as u32 as f32),
                None => Source::Missing,
            };
        }
        let Some(virtual_input) = name.strip_prefix("virtual.") else { return Source::Missing };
        Source::Value(self.material.virtual_inputs.contains(&virtual_input.to_ascii_lowercase()) as u32 as f32)
    }

    /// The word of a member of the material block that has rules of its own.
    fn block_word(&self, member: &str) -> Option<u32> {
        if let Some(fields) = self.table.material_words.get(member) {
            return pack(fields, &|name| self.material_source(name));
        }
        let layer = self.table.texture_ids.get(member)?;
        // A missing layer reads the images of the layer that it copies.
        let layer = self.present(layer).unwrap_or(layer);
        let index = self.table.layer_names.iter().position(|name| name == layer)? as u32;
        Some(index * 0x0101_0101)
    }

    /// The instance value of a pixel leaf, of a member of the instance in
    /// the vertex shader (`vertex_instance`), or of a leaf by its name.
    fn instance_float(&self, leaf: &str) -> Option<f32> {
        let key = match self.material.mesh.get(leaf) {
            Some(MeshSource::Instance(name)) => name.as_str(),
            Some(_) => return None,
            None => self.table.vertex_instance.get(leaf).map_or(leaf, String::as_str),
        };
        self.table.instance_floats.get(key).copied()
    }

    /// The value of a uniform in the vertex stage: [`Binding::value`], but
    /// nothing (the probe's value) for a leaf that bends a mesh which the
    /// export writes unbent (`still_uniforms`).
    pub fn vertex_value(&self, kind: Kind, leaf: &str) -> Option<u32> {
        let still = self.table.still_uniforms.keys().any(|prefix| leaf.starts_with(prefix.as_str()));
        if still { None } else { self.value(kind, leaf) }
    }

    /// The pixel inputs whose binding does not hold for this material, each
    /// with the reason (WOR-975). `assumed`: for each pixel input scalar, the
    /// uniforms whose probe value its name assumes ([`crate::vertex::assumed`]).
    /// The binding does not hold if the binding gives one of them another
    /// value than the probe. A uniform that the binding gives no value keeps
    /// the probe's value, as before: the view and the object are not moved,
    /// and a uniform that the engine sets and the table has no rule for (the
    /// texture matrix of a material, its vertex deform) is the probe's. The
    /// WOR-975 census lists those leaves.
    pub fn assumption_failures(&self, assumed: &BTreeMap<String, Vec<Assumption>>) -> BTreeMap<String, String> {
        let mut failures = BTreeMap::new();
        for (input, assumptions) in assumed {
            let show = |kind: Kind, bits: u32| match kind {
                Kind::F | Kind::Tex => f32::from_bits(bits).to_string(),
                Kind::I | Kind::B => (bits as i32).to_string(),
            };
            let failure = assumptions.iter().find_map(|a| {
                if self.table.object_word_bits(&a.leaf) != 0 {
                    return Some(format!("the vertex stage binds the pixel input {input} for one value of {}, and each object has its own", a.leaf));
                }
                let material = match self.vertex_value(a.kind, &a.leaf) {
                    Some(bits) if a.kind == Kind::F && f32::from_bits(bits) == f32::from_bits(a.bits) => return None,
                    Some(bits) if a.kind != Kind::F && bits == a.bits => return None,
                    Some(bits) => show(a.kind, bits),
                    None => {
                        self.table.material_attributes.get(&a.leaf)?;
                        return Some(match self.unavailable(&a.leaf) {
                            Some(why) => format!("the vertex stage binds the pixel input {input} for {}: {why}", a.leaf),
                            None => format!("the vertex stage binds the pixel input {input} for {}, but its material attribute has no value", a.leaf),
                        });
                    }
                };
                Some(format!(
                    "the vertex stage binds the pixel input {input} for {} = {}; the material has {material}",
                    a.leaf,
                    show(a.kind, a.bits)
                ))
            });
            if let Some(failure) = failure {
                failures.insert(input.clone(), failure);
            }
        }
        failures
    }

    /// Why the material attribute of `leaf` (`material_attributes`) has no
    /// value, if the material says (`MaterialValues::unavailable`, by the
    /// attribute or, for one cell `<name>.<i>`, by `<name>`).
    fn unavailable(&self, leaf: &str) -> Option<&String> {
        let attribute = self.table.material_attributes.get(leaf)?.attribute.as_str();
        let base = attribute.rsplit_once('.').filter(|(_, i)| i.parse::<u32>().is_ok()).map_or(attribute, |(b, _)| b);
        self.material.unavailable.get(attribute).or_else(|| self.material.unavailable.get(base))
    }

    /// The leaf of the value of the object in these bits, if its rule is for
    /// this use of them ([`BitsAs`]).
    fn object_bits(&self, leaf: &str, shift: u32, width: u32, unpack: Option<Unpack>) -> Option<String> {
        let mut fields = self.table.object_values.values().filter_map(|rule| rule.field.as_ref());
        let named = fields.any(|f| f.word == leaf && (f.shift, f.width) == (shift, width) && f.read.unpack() == unpack);
        let input = object::field_leaf(leaf, shift, width);
        (named && matches!(self.material.mesh.get(&input), Some(MeshSource::Object(_)))).then_some(input)
    }

    /// The bits of a word that switches the cover ([`CoverRule::words`]).
    fn cover_word(&self, leaf: &str) -> Option<u32> {
        let word = *self.table.cover.as_ref()?.words.get(leaf)?;
        Some(if self.material.cover { word } else { 0 })
    }

    /// The value of a [`MeshSource::Uniforms`] product (see there).
    fn uniforms(&self, factor: f32, leaves: &[String]) -> Option<f32> {
        let values: Vec<Option<f32>> = leaves.iter().map(|l| self.value(Kind::F, l).map(f32::from_bits)).collect();
        if values.contains(&Some(0.0)) {
            return Some(0.0);
        }
        values.into_iter().try_fold(factor, |product, v| Some(product * v?))
    }
}

impl Binding for TableBinding<'_> {
    fn uv_affine(&self, leaf: &str) -> Option<[f32; 5]> {
        match self.material.mesh.get(leaf) {
            Some(MeshSource::UvAffine(coefficients)) => Some(*coefficients),
            _ => None,
        }
    }

    fn uv_affine_cells(&self, leaf: &str) -> Option<crate::vertex::AffineCells> {
        match self.material.mesh.get(leaf) {
            Some(MeshSource::UvAffineCells(a)) => Some(a.clone()),
            _ => None,
        }
    }

    fn facing(&self, leaf: &str) -> Option<crate::vertex::FacingExpr> {
        match self.material.mesh.get(leaf) {
            Some(MeshSource::Facing(expr)) => Some(expr.clone()),
            _ => None,
        }
    }

    fn of_object(&self, leaf: &str) -> Option<crate::vertex::ObjectExpr> {
        match self.material.mesh.get(leaf) {
            Some(MeshSource::OfObject(expr)) => Some(expr.clone()),
            _ => None,
        }
    }

    fn picture(&self, leaf: &str) -> Option<PictureInput> {
        match self.material.mesh.get(leaf) {
            Some(MeshSource::Picture(picture)) => Some(picture.clone()),
            _ => None,
        }
    }

    fn dither(&self, leaf: &str) -> Option<f32> {
        match self.material.mesh.get(leaf) {
            Some(MeshSource::Dither(scale)) => Some(*scale),
            _ => None,
        }
    }

    fn moving(&self, leaf: &str) -> Option<crate::time::TimeExpr> {
        let rule = self.table.material_attributes.get(leaf)?;
        self.material.moving.get(&rule.attribute).cloned()
    }

    fn no_value_reason(&self, leaf: &str) -> Option<String> {
        self.unavailable(leaf).cloned()
    }

    fn product(&self, leaf: &str) -> Option<[String; 2]> {
        let names = scaled_leaves(leaf);
        names.iter().all(|n| self.material.mesh.contains_key(n)).then_some(names)
    }

    fn packed_word(&self, leaf: &str) -> bool {
        self.table.instance_words.contains_key(leaf) || self.table.view_fields.contains_key(leaf) || self.cover_word(leaf).is_some()
    }

    fn flag_input(&self, leaf: &str) -> bool {
        matches!(self.material.mesh.get(leaf), Some(MeshSource::Object(_)))
    }

    fn number_field(&self, leaf: &str, shift: u32, width: u32) -> Option<String> {
        self.object_bits(leaf, shift, width, None)
    }

    fn object_float(&self, leaf: &str, shift: u32, width: u32, unpack: Unpack) -> Option<String> {
        self.object_bits(leaf, shift, width, Some(unpack))
    }

    fn view_field(&self, leaf: &str, shift: u32, width: u32) -> Option<String> {
        let fields = self.table.view_fields.get(leaf)?;
        fields.iter().find(|f| (f.shift, f.width) == (shift, width)).map(|f| f.input.clone())
    }

    fn view_input(&self, leaf: &str) -> Option<String> {
        self.table.view_inputs.get(leaf).map(|rule| rule.input.clone())
    }

    fn external(&self, leaf: &str) -> bool {
        if self.cover_word(leaf).is_some() {
            return false;
        }
        match self.material.mesh.get(leaf) {
            Some(
                MeshSource::Attribute { .. }
                | MeshSource::ViewDistance
                | MeshSource::ViewDepth
                | MeshSource::ViewTangent(_)
                | MeshSource::Screen(_)
                | MeshSource::CameraRight(_)
                | MeshSource::Object(_),
            ) => true,
            Some(_) => false,
            None => {
                [crate::time::TIME, crate::bind::VIEW_DISTANCE, crate::bind::VIEW_NORMAL, crate::reads::VIEW_DITHER].contains(&leaf)
                    || crate::bind::vector_view(leaf).is_some()
                    || self.table.view_fields.values().flatten().any(|f| f.input == leaf)
                    || self.table.view_inputs.values().any(|rule| rule.input == leaf)
                    || leaf.starts_with(self.table.stage_input_prefix.as_str())
                    || leaf.starts_with("builtin.")
                    || crate::bind::parse_mesh_leaf(leaf).is_some()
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
        let as_kind = |v: f32| match kind {
            Kind::F | Kind::Tex => v.to_bits(),
            Kind::I => v as i32 as u32,
            Kind::B => (v != 0.0) as u32,
        };
        if let Some(MeshSource::Uniforms { factor, leaves }) = self.material.mesh.get(leaf) {
            return self.uniforms(*factor, leaves).map(as_kind);
        }
        if let Some(word) = self.cover_word(leaf) {
            return Some(word);
        }
        if let Some(rule) = self.table.view_constants.get(leaf) {
            return Some(as_kind(rule.value));
        }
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
            // A member that a build declares as a float holds the word, and
            // the shader converts it to an integer: the variant reads the
            // word itself there (`packed_float`). A float read of it is
            // exact only up to 2^24; above, no source says which float the
            // game holds, so it has no value (WOR-648 review).
            // Block words are scalars; Kind::Tex is only kept exhaustive for
            // the Binding trait and uses its float representation here.
            return Some(match kind {
                Kind::F | Kind::Tex if word > 1 << 24 => return None,
                Kind::F | Kind::Tex => (word as f32).to_bits(),
                Kind::I => word,
                Kind::B => (word != 0) as u32,
            });
        }
        if let Some(rule) = self.table.material_attributes.get(leaf) {
            let attributes = &self.material.attributes;
            let v = match source(attributes, &rule.attribute) {
                Source::Missing => rule.absent.as_ref()?.value,
                value => value.value()?,
            };
            let v = rule.encode.encode(v) / rule.divide.unwrap_or(1.0);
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
                let controlled = match rule.controlled_with.as_ref().and_then(|a| self.material.attributes.get(a)) {
                    Some(v) if v.is_empty() || !v.iter().all(|x| x.is_finite()) => {
                        return Err(format!("input without a value: {leaf} (invalid controlling attribute)"));
                    }
                    Some(v) => v.iter().any(|x| *x != 0.0),
                    None => false,
                };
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
            (Leaf::Param { name, component }, None) => {
                let foldable = !self.material.live_params.contains(name);
                Ok(match component {
                    Some(3) => Live { name: format!("{name} W"), component: None, class: LiveClass::Parameter, foldable, sqrt: false },
                    c => Live { name: name.to_owned(), component: c, class: LiveClass::Parameter, foldable, sqrt: false },
                })
            }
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
                    // The input of a product of uniforms is named by the product.
                    Some(MeshSource::Uniforms { factor, leaves }) => {
                        let product = leaves.join(" * ");
                        if *factor == 1.0 { product } else { format!("{factor} * {product}") }
                    }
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
        self.material
            .constant_textures
            .get(image)
            .or_else(|| self.table.instance_textures.get(image))
            .or_else(|| self.table.view_textures.get(image).map(|rule| &rule.channels))
            .copied()
    }

    fn constant_channel(&self, image: &str, channel: u8) -> Option<f32> {
        if let Some(rule) = self.table.constant_channels.get(image).filter(|rule| rule.channel == channel) {
            return Some(rule.value);
        }
        // The blend channel of a layer that the material does not have.
        let mut missing = self.table.missing_layers.iter().filter(|(layer, _)| !self.material.layers.contains_key(*layer));
        missing.find_map(|(_, rule)| rule.channel.as_ref().filter(|c| c.image == image && c.channel == channel)).map(|c| c.value)
    }

    fn derivative(&self) -> Option<f32> {
        self.table.screen_derivative.as_ref().map(|rule| rule.value)
    }

    /// With [`Table::mesh_steps`]: the derivative of the position or of a
    /// UV set is the mesh step of it (exact up to the handedness of the
    /// screen, which the material sets). Else, with [`Table::screen_derivative`]: the screen x axis
    /// follows the tangent of the surface, the y axis the bitangent: the derivatives of the
    /// position are the tangent frame (one axis for each texture coordinate), so they are not
    /// parallel.
    fn derivative_input(&self, which: Deriv, leaf: &str) -> Option<String> {
        let &MeshSource::Attribute { attribute, component } = self.material.mesh.get(leaf)? else {
            return None;
        };
        if self.table.mesh_steps.is_some() {
            use MeshAttribute::*;
            let step = match (attribute, which) {
                (Position, Deriv::Dx) => PositionStepX,
                (Position, Deriv::Dy) => PositionStepY,
                (Uv, Deriv::Dx) => UvStepX,
                (Uv, Deriv::Dy) => UvStepY,
                (Uv2, Deriv::Dx) => Uv2StepX,
                (Uv2, Deriv::Dy) => Uv2StepY,
                _ => return None,
            };
            return Some(crate::bind::mesh_leaf(step, component));
        }
        if attribute != MeshAttribute::Position || self.table.screen_derivative.is_none() {
            return None;
        }
        let component = &component;
        let axis = match which {
            Deriv::Dx => MeshAttribute::Tangent,
            Deriv::Dy => MeshAttribute::Bitangent,
            Deriv::Width => return None,
        };
        // The pixel input of that axis, else the mesh attribute itself: a
        // pixel shader can read the position and not the tangent (`HairPBR`
        // with no normal map). With a constant there, the normal of a hair
        // card `cross(ddy(P), ddx(P))` is a zero vector, and its normalize
        // is 0 / 0.
        let wanted = MeshSource::Attribute { attribute: axis, component: *component };
        let input = self.material.mesh.iter().find(|(_, source)| **source == wanted).map(|(name, _)| name.clone());
        Some(input.unwrap_or_else(|| crate::bind::mesh_leaf(axis, *component)))
    }

    /// With [`Table::pixel_derivatives`]: the derivative of the first UV set
    /// is its exact change for one pixel (`uv_pixel_x`, `uv_pixel_y`).
    fn pixel_derivative(&self, which: Deriv, leaf: &str) -> Option<String> {
        self.table.pixel_derivatives.as_ref()?;
        let (attribute, component) = match self.material.mesh.get(leaf) {
            Some(&MeshSource::Attribute { attribute, component }) => (attribute, component),
            _ => crate::bind::parse_mesh_leaf(leaf)?,
        };
        let pixel = match (attribute, which) {
            (MeshAttribute::Uv, Deriv::Dx) => MeshAttribute::UvPixelX,
            (MeshAttribute::Uv, Deriv::Dy) => MeshAttribute::UvPixelY,
            _ => return None,
        };
        Some(crate::bind::mesh_leaf(pixel, component))
    }

    fn structural(&self, leaf: &str) -> bool {
        self.member(leaf).is_some_and(|member| self.table.texture_ids.contains_key(member))
    }

    fn packed_float(&self, leaf: &str) -> bool {
        self.member(leaf).is_some_and(|member| self.table.material_words.contains_key(member))
    }

    fn array_image(&self, image: &str, index: u32) -> Option<String> {
        // The image of a cover has the name of its array.
        if index == 0 && self.table.cover.as_ref().is_some_and(|cover| cover.textures.contains_key(image)) {
            return Some(image.to_owned());
        }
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
