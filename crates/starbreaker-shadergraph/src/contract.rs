//! Serde types of the shader graph contract, version [`CONTRACT_VERSION`].
//!
//! [`ShaderGraph`] is one file: `inputs` ([`GraphInput`]), `regions`
//! ([`Region`]), the top-level `ops` ([`Op`], operands are [`Ref`]) and the
//! surface `outputs` ([`SurfaceOutputs`]). [`OpKind`] is the fixed operation
//! set; [`OpKind::signature`] gives the operand and result types of each.
//! The types hold the shape only. The rules between the parts (names,
//! references, types) are in `validate`.

use serde::{Deserialize, Serialize};

/// The contract version that this build reads and writes.
pub const CONTRACT_VERSION: u32 = 18;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueType {
    Float,
    Vector,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputClass {
    Parameter,
    PackedField,
    PaletteEntry,
    Texture,
    EngineTexture,
    MeshAttribute,
    View,
    /// A named value of the object, with the default for an object that does
    /// not have it. Since version 14.
    ObjectValue,
}

impl InputClass {
    /// A texture is read with `sample`; it is not a value.
    pub fn is_texture(self) -> bool {
        matches!(self, Self::Texture | Self::EngineTexture)
    }

    /// Material data differs between materials of one variant, so a region
    /// (a shared node group) cannot read it directly.
    pub fn is_material_data(self) -> bool {
        matches!(self, Self::Parameter | Self::PackedField | Self::PaletteEntry | Self::Texture)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Encoding {
    Srgb,
    Linear,
    Signed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeshAttribute {
    Uv,
    Uv2,
    Tangent,
    Bitangent,
    Normal,
    Position,
    Color,
    ColorAlpha,
    FrontFacing,
    /// A step on the surface along the screen x axis (object space): the
    /// screen derivative `ddx` of the position. Any pair of steps on the
    /// tangent plane gives the same frame (`docs/shader-graph-contract.md`,
    /// mesh steps); the material turns the pair so that it follows the screen. Since version 10.
    PositionStepX,
    /// The step along the screen y axis ([`MeshAttribute::PositionStepX`]).
    PositionStepY,
    /// The change of the UV set along [`MeshAttribute::PositionStepX`]
    /// (`(du, dv, 0)`, the game's UV convention).
    UvStepX,
    /// The change of the UV set along [`MeshAttribute::PositionStepY`].
    UvStepY,
    /// The change of the second UV set along [`MeshAttribute::PositionStepX`].
    Uv2StepX,
    /// The change of the second UV set along [`MeshAttribute::PositionStepY`].
    Uv2StepY,
    /// The change of the UV set (`(du, dv, 0)`, the game's UV convention)
    /// from one pixel of the render to the next along the screen x axis: the
    /// exact screen derivative `ddx` of the UV set. The material makes it from the camera and the
    /// UV metric of the mesh. Since version 12.
    UvPixelX,
    /// The same along the screen y axis (`ddy`).
    UvPixelY,
    /// The values that a plant packs in the bits of its vertex colour
    /// ([`unpack_color`]): the height of the blend layers 1 and 2, and the
    /// ambient occlusion. Each vertex has its own, so a graph cannot unpack
    /// them from the colour between the vertices. Since version 15.
    UnpackedColor,
    /// The displacement mask of the same bits.
    UnpackedColorAlpha,
    /// The point from the centre of the box of the model, in the axes and the
    /// lengths of the object. The exporter writes it, and the size after it,
    /// into the box of a model that is a grid of pictures of the object
    /// ([`crate::picture`]). Since version 18.
    BoxPoint,
    /// The size of that box: the same at each point.
    BoxSize,
}

/// The values of [`MeshAttribute::UnpackedColor`] and then
/// [`MeshAttribute::UnpackedColorAlpha`] of a stored vertex colour (red, green,
/// blue, alpha): `UnpackVertColorForWindBending` of the shader include
/// ModificatorVT, without the fields of the wind.
pub fn unpack_color([_, green, blue, alpha]: [u8; 4]) -> [f32; 4] {
    let bits = |byte: u8, shift: u32, most: u8| f32::from(byte >> shift & most) / f32::from(most);
    [bits(blue, 2, 15), bits(green, 1, 15), bits(alpha, 5, 7), bits(blue, 1, 1)]
}

impl MeshAttribute {
    /// True for a mesh step ([`MeshAttribute::PositionStepX`] and the five
    /// after it): the exporter writes these only for some meshes.
    pub fn is_step(self) -> bool {
        matches!(self, Self::PositionStepX | Self::PositionStepY | Self::UvStepX | Self::UvStepY | Self::Uv2StepX | Self::Uv2StepY)
    }

    /// True for a pixel derivative ([`MeshAttribute::UvPixelX`] and
    /// [`MeshAttribute::UvPixelY`]): the material needs the UV metric that the exporter writes only
    /// for some meshes.
    pub fn is_pixel(self) -> bool {
        matches!(self, Self::UvPixelX | Self::UvPixelY)
    }

    /// True for the unpacked vertex colour ([`MeshAttribute::UnpackedColor`]
    /// and the mask after it): the exporter writes it only for some meshes.
    pub fn is_unpacked_color(self) -> bool {
        matches!(self, Self::UnpackedColor | Self::UnpackedColorAlpha)
    }

    /// True for the values of the box of a model of pictures
    /// ([`MeshAttribute::BoxPoint`] and [`MeshAttribute::BoxSize`]): the exporter
    /// writes them only for such a model.
    pub fn is_box(self) -> bool {
        matches!(self, Self::BoxPoint | Self::BoxSize)
    }

    pub fn value_type(self) -> ValueType {
        match self {
            Self::ColorAlpha | Self::FrontFacing | Self::UnpackedColorAlpha => ValueType::Float,
            _ => ValueType::Vector,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PalettePart {
    Diffuse,
    Specular,
    Gloss,
    /// A decal colour of the palette. Entry 1, 2, 3 is the colour for the
    /// red, green and blue channel of a stencil texture.
    Decal,
    /// The glass colour of the palette (the palette word `Glass`). One per
    /// palette, not one per entry: the entry is 1.
    Glass,
}

impl PalettePart {
    pub fn value_type(self) -> ValueType {
        match self {
            Self::Gloss => ValueType::Float,
            _ => ValueType::Vector,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LightingType {
    Standard,
    Skin,
    Eye,
    Hair,
    Cloth,
    /// The standard lighting plus a clear coat (lighting model 5). Since version 7.
    ClearCoat,
    Glass,
    Unlit,
    /// A two-lobe hair compatibility graph (the old `Hair` table): a lit forward pass
    /// whose surface Blender lights itself with a diffuse lobe and two hair
    /// reflection lobes. Since version 9.
    HairLobes,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub spirv_hash: String,
    pub translator_version: String,
}

/// One input of the variant. Which optional fields are present follows from `class`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphInput {
    pub name: String,
    pub class: InputClass,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub value_type: Option<ValueType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<Encoding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribute: Option<MeshAttribute>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<PalettePart>,
    /// The value of an `object_value` for an object that does not have it: a
    /// constant of the input's type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Ref>,
}

/// An operand: a constant, the result of an earlier operation, a graph input
/// or (in a region) a region input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Ref {
    Float(f64),
    Vector([f64; 3]),
    Op {
        op: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
    },
    Input {
        input: String,
    },
    Socket {
        socket: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Op {
    pub id: String,
    pub op: OpKind,
    pub args: Vec<Ref>,
    /// `sample` only: the name of the texture input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture: Option<String>,
    /// `call` only: the name of the region.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    /// Label of the Blender node. It has no effect on the result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Socket {
    pub name: String,
    #[serde(rename = "type")]
    pub value_type: ValueType,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegionOutput {
    pub name: String,
    #[serde(rename = "type")]
    pub value_type: ValueType,
    pub value: Ref,
}

/// A named part of the graph. It becomes one node group; `call` uses it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Region {
    pub name: String,
    pub inputs: Vec<Socket>,
    pub ops: Vec<Op>,
    pub outputs: Vec<RegionOutput>,
}

/// The surface values before the G-buffer encode.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SurfaceOutputs {
    pub lighting_type: LightingType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub albedo: Option<Ref>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal: Option<Ref>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smoothness: Option<Ref>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reflectance: Option<Ref>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emission: Option<Ref>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alpha: Option<Ref>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discard: Option<Ref>,
    /// The cloth amount of lighting type `cloth`. Since version 4.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloth: Option<Ref>,
    /// The weight of the specular light, for each colour channel. Since version 5.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub specular_weight: Option<Ref>,
    /// The light that passes through the surface, for each colour channel. Since version 5.
    /// For lighting type `glass` since version 11: the blend share only (straight through).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transmission: Option<Ref>,
    /// The light of the reads of the picture behind, for each colour channel: the
    /// light that the surface bends on its way through. Lighting type `glass` only.
    /// Since version 11.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refraction: Option<Ref>,
    /// The transmittance of lighting type `skin`: the value that the
    /// G-buffer stores for it (0 is none). Since version 6.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transmittance: Option<Ref>,
    /// The colour of the light that goes through a thin sheet such as a leaf, without the
    /// albedo: the transmittance that the G-buffer stores for lighting model 11. Since version 16.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translucency: Option<Ref>,
    /// The share of the grass lighting: the value that the G-buffer stores for lighting model 6
    /// (0 is none). Since version 17.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grass: Option<Ref>,
    /// The clear coat amount of lighting type `clear_coat`: the value that
    /// the G-buffer stores for it (0 is none). Since version 7.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coat: Option<Ref>,
    /// The primary lobe's shifted hair tangent, in the space of `normal`. Since version 9.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hair_tangent: Option<Ref>,
    /// The primary lobe's Kajiya-Kay exponent as the game computes it (not a roughness). Since version 9.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hair_exponent: Option<Ref>,
    /// The primary lobe's colour (the light weight). Since version 9.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hair_colour: Option<Ref>,
    /// The secondary lobe's shifted hair tangent, in the space of `normal`. Since version 9.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hair_tangent_secondary: Option<Ref>,
    /// The secondary lobe's Kajiya-Kay exponent as the game computes it (not a roughness). Since version 9.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hair_exponent_secondary: Option<Ref>,
    /// The secondary lobe's colour (the light weight). Since version 9.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hair_colour_secondary: Option<Ref>,
}

impl SurfaceOutputs {
    /// Each surface value with its name and type, in the document's order.
    pub fn values(&self) -> [(&'static str, ValueType, Option<&Ref>); 21] {
        use ValueType::{Float, Vector};
        [
            ("albedo", Vector, self.albedo.as_ref()),
            ("normal", Vector, self.normal.as_ref()),
            ("smoothness", Float, self.smoothness.as_ref()),
            ("reflectance", Vector, self.reflectance.as_ref()),
            ("emission", Vector, self.emission.as_ref()),
            ("alpha", Float, self.alpha.as_ref()),
            ("discard", Float, self.discard.as_ref()),
            ("cloth", Float, self.cloth.as_ref()),
            ("specular_weight", Vector, self.specular_weight.as_ref()),
            ("transmission", Vector, self.transmission.as_ref()),
            ("refraction", Vector, self.refraction.as_ref()),
            ("transmittance", Float, self.transmittance.as_ref()),
            ("translucency", Vector, self.translucency.as_ref()),
            ("grass", Float, self.grass.as_ref()),
            ("coat", Float, self.coat.as_ref()),
            ("hair_tangent", Vector, self.hair_tangent.as_ref()),
            ("hair_exponent", Float, self.hair_exponent.as_ref()),
            ("hair_colour", Vector, self.hair_colour.as_ref()),
            ("hair_tangent_secondary", Vector, self.hair_tangent_secondary.as_ref()),
            ("hair_exponent_secondary", Float, self.hair_exponent_secondary.as_ref()),
            ("hair_colour_secondary", Vector, self.hair_colour_secondary.as_ref()),
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShaderGraph {
    pub contract_version: u32,
    pub source: Source,
    pub family: String,
    pub variant_key: String,
    pub inputs: Vec<GraphInput>,
    pub regions: Vec<Region>,
    pub ops: Vec<Op>,
    pub outputs: SurfaceOutputs,
}

/// The results of an operation: one value, or values that a reference selects with `output`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpOutputs {
    One(ValueType),
    Named(&'static [(&'static str, ValueType)]),
}

/// Operand and result types of an operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signature {
    Fixed(&'static [ValueType], OpOutputs),
    /// Operands and results are the inputs and outputs of the called region.
    Call,
}

const F: ValueType = ValueType::Float;
const V: ValueType = ValueType::Vector;

macro_rules! operations {
    ($($variant:ident: [$($arg:expr),*] => $out:expr,)* ; $($special:ident => $sig:expr,)*) => {
        /// The fixed operation set. Each one has a direct Blender node
        /// (the table is in `docs/shader-graph-contract.md`).
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum OpKind { $($variant,)* $($special,)* }

        impl OpKind {
            pub const ALL: &'static [OpKind] = &[$(OpKind::$variant,)* $(OpKind::$special,)*];

            pub fn signature(self) -> Signature {
                match self {
                    $(OpKind::$variant => Signature::Fixed(&[$($arg),*], OpOutputs::One($out)),)*
                    $(OpKind::$special => $sig,)*
                }
            }
        }
    };
}

impl OpKind {
    /// A texture read: `sample` or `sample_level`. Only these name a texture.
    pub fn is_sample(self) -> bool {
        matches!(self, OpKind::Sample | OpKind::SampleLevel)
    }
}

operations! {
    Add: [F, F] => F, Sub: [F, F] => F, Mul: [F, F] => F, Div: [F, F] => F,
    Min: [F, F] => F, Max: [F, F] => F, Pow: [F, F] => F, Lt: [F, F] => F, Gt: [F, F] => F,
    Sqrt: [F] => F, Abs: [F] => F, Floor: [F] => F, Fract: [F] => F,
    Sin: [F] => F, Cos: [F] => F, Sign: [F] => F,
    Frem: [F, F] => F, Exp: [F] => F, Log: [F, F] => F,
    Compare: [F, F, F] => F, Madd: [F, F, F] => F, Clamp: [F, F, F] => F,
    Mix: [F, F, F] => F, Smoothstep: [F, F, F] => F,
    Vadd: [V, V] => V, Vsub: [V, V] => V, Vmul: [V, V] => V, Vdiv: [V, V] => V,
    Vmin: [V, V] => V, Vmax: [V, V] => V,
    Vabs: [V] => V, Vfloor: [V] => V, Vfract: [V] => V, Normalize: [V] => V,
    Vmadd: [V, V, V] => V, Vmix: [V, V, V] => V,
    Scale: [V, F] => V, Dot: [V, V] => F, Combine: [F, F, F] => V,
    ;
    Separate => Signature::Fixed(&[V], OpOutputs::Named(&[("x", F), ("y", F), ("z", F)])),
    Sample => Signature::Fixed(&[V], OpOutputs::Named(&[("color", V), ("alpha", F)])),
    // Since version 13: the detail level after the coordinates, relative to
    // a texture one texel wide (WOR-2664).
    SampleLevel => Signature::Fixed(&[V, F], OpOutputs::Named(&[("color", V), ("alpha", F)])),
    Call => Signature::Call,
}
