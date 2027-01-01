//! The inputs of one variant for the tidy pass.
//!
//! The tidy pass does not know what a leaf of the scalar graph is.
//! [`bindings`] says it ([`Bindings`]), from what the exporter knows
//! ([`Sources`]):
//!
//! - A live input of the variant is a `parameter`, `packed_field` or
//!   `palette_entry` input.
//! - A pixel input is the `mesh_attribute` that the vertex stage says it is
//!   ([`MeshSource`]). The side of the face is always a mesh attribute. The
//!   distance from the camera is the float `view` input [`VIEW_DISTANCE`],
//!   the depth of the point the float `view` input [`VIEW_DEPTH`], the
//!   vector to the camera in the tangent frame the vector `view` input
//!   [`VIEW_TANGENT`], the position on the screen the vector `view`
//!   input [`SCREEN_POSITION`], and the camera's right direction (a uniform
//!   with a table rule) the vector `view` input [`CAMERA_RIGHT`]. A
//!   half-float field of a view word with a table rule is its float `view`
//!   input ([`NAMED_VIEW_INPUTS`], the season at the camera [`SEASON`]); so
//!   is a view value with a table rule `view_inputs`, the exposure state of
//!   the frame ([`ADAPTED_LUMINANCE`], [`MEAN_LOG_LUMINANCE`]).
//!   The value of a dither texture is the float `view` input
//!   [`crate::reads::VIEW_DITHER`]. The vector to the viewer in the axes of the
//!   object ([`VIEW_OBJECT`]) and those axes ([`OBJECT_AXES`]) are vector
//!   `view` inputs. A leaf [`mesh_leaf`] is a component of a
//!   mesh attribute that no pixel input carries.
//! - A leaf with a rule in `object_values` of the table is a component of an
//!   `object_value` input ([`crate::binding::ObjectValue`]).
//! - A leaf of the view is a `view` input. `<name>.x`, `.y` and `.z` are the
//!   components of the vector input `<name>`.
//! - A texture is the input of its image ([`TextureInput`]). The graph must
//!   read images already ([`crate::reads::plain_reads`]).
//!
//! A leaf or a texture with no source is refused with the reason.

use std::collections::BTreeMap;

use rspirv::spirv::BuiltIn;

use crate::Error;
use crate::binding::MeshSource;
use crate::contract::{GraphInput, InputClass, MeshAttribute, PalettePart, Ref, ValueType};
use crate::graph::{Graph, NodeId, Op};
use crate::reads::TextureInput;
use crate::tidy::{Bindings, LeafBinding, TextureBinding};
use crate::variant::{LIVE_PREFIX, LiveClass, LiveValue};

/// What the exporter knows about the leaves and the textures of a variant.
pub struct Sources<'a> {
    /// [`crate::variant::Variant::live`].
    pub live: &'a BTreeMap<String, LiveValue>,
    /// Leaf name of a pixel input to what it is.
    pub mesh: &'a BTreeMap<String, MeshSource>,
    /// Prefixes of the leaves that are data of the view.
    pub view_prefixes: &'a [String],
    /// Shader texture name to its image.
    pub textures: &'a BTreeMap<String, TextureInput>,
}

fn unsupported(why: String) -> Error {
    Error::Unsupported(why)
}

/// The name of the input of a mesh attribute.
pub fn attribute_name(attribute: MeshAttribute) -> &'static str {
    match attribute {
        MeshAttribute::Uv => "uv",
        MeshAttribute::Uv2 => "uv2",
        MeshAttribute::Tangent => "tangent",
        MeshAttribute::Bitangent => "bitangent",
        MeshAttribute::Normal => "normal",
        MeshAttribute::Position => "position",
        MeshAttribute::Color => "color",
        MeshAttribute::ColorAlpha => "color_alpha",
        MeshAttribute::FrontFacing => "front_facing",
        MeshAttribute::PositionStepX => "position_step_x",
        MeshAttribute::PositionStepY => "position_step_y",
        MeshAttribute::UvStepX => "uv_step_x",
        MeshAttribute::UvStepY => "uv_step_y",
        MeshAttribute::Uv2StepX => "uv2_step_x",
        MeshAttribute::Uv2StepY => "uv2_step_y",
        MeshAttribute::UvPixelX => "uv_pixel_x",
        MeshAttribute::UvPixelY => "uv_pixel_y",
        MeshAttribute::UnpackedColor => "unpacked_color",
        MeshAttribute::UnpackedColorAlpha => "unpacked_color_alpha",
        MeshAttribute::BoxPoint => "box_point",
        MeshAttribute::BoxSize => "box_size",
    }
}

/// The leaf of one component of a mesh attribute that no pixel input
/// carries. The translator makes it for the screen derivative of the
/// position ([`crate::variant::Binding::derivative_input`]): a pixel shader
/// can read the position and not the tangent.
pub fn mesh_leaf(attribute: MeshAttribute, component: u8) -> String {
    format!("{MESH_PREFIX}{}.{}", attribute_name(attribute), crate::module::COMPONENTS[component as usize])
}

const MESH_PREFIX: &str = "mesh.";

/// The attribute and the component of a [`mesh_leaf`].
pub fn parse_mesh_leaf(name: &str) -> Option<(MeshAttribute, u8)> {
    let (attribute, c) = name.strip_prefix(MESH_PREFIX)?.rsplit_once('.')?;
    let component = crate::module::COMPONENTS[..3].iter().position(|x| c.len() == 1 && c.starts_with(*x))? as u8;
    use MeshAttribute::*;
    [Uv, Uv2, Tangent, Bitangent, Normal, Position, Color, PositionStepX, PositionStepY, UvStepX, UvStepY, Uv2StepX, Uv2StepY, UvPixelX, UvPixelY, BoxPoint, BoxSize]
        .into_iter()
        .find(|a| attribute_name(*a) == attribute)
        .map(|a| (a, component))
}

/// The name of the `view` input that is the distance from the camera to the
/// shaded point (`docs/shader-graph-contract.md`).
pub const VIEW_DISTANCE: &str = "view_distance";
/// The `view` input of the position of the point on the screen (a vector),
/// before the divide by the clip-space `w` ([`VIEW_DEPTH`]): after the
/// divide, 0 to 1 from the left edge, 0 to 1 from the top edge; then 0.
pub const SCREEN_POSITION: &str = "screen_position";
/// The `view` input of the depth of the point along the camera axis, in
/// metres: the clip-space `w` of a perspective camera (a float).
pub const VIEW_DEPTH: &str = "view_depth";
/// The `view` input of the vector from the point to the camera in the
/// tangent frame, not normalised (a vector): the dot products with the
/// tangent, the bitangent and the normal.
pub const VIEW_TANGENT: &str = "view_tangent";
/// The leaf of the component of [`VIEW_TANGENT`] along the normal. The variant
/// reads it and [`VIEW_DISTANCE`] by these names for a function of the view
/// angle ([`crate::vertex::FacingExpr`]); no pixel input carries them.
pub const VIEW_NORMAL: &str = "view_tangent.z";
/// The `view` input of the camera's right direction in the world, length 1
/// (a vector), in the frame of the mesh attribute `position`.
pub const CAMERA_RIGHT: &str = "camera_right";
/// The `view` input of the vector from the point to the viewer, not normalised
/// (a vector), in the axes and the lengths of the object. The viewer is where
/// the ray comes from. For a ray that finds the shadow of the object it is the
/// light: the game draws a shadow as the light sees the object.
pub const VIEW_OBJECT: &str = "view_object";
/// The `view` inputs of the axes of the object in the world, length 1 (vectors).
pub const OBJECT_AXES: [&str; 3] = ["object_x", "object_y", "object_z"];
/// The `view` input of the season at the camera (a float, 0 to 1): the
/// engine's `GetSeasonAtCamera()`, the low 16 bits of `g_PlanetData.y`, which
/// it sets for each frame from the state of the planet (WOR-1269).
pub const SEASON: &str = "season";
/// The `view` input of the adapted luminance of the frame (a float, linear):
/// the engine's `ExposureState[0].adaptedLuminance`, which its auto exposure
/// sets for each frame; settled, `0.18 / exposure` (WOR-1547).
pub const ADAPTED_LUMINANCE: &str = "adapted_luminance";
/// The `view` input of the mean log2 luminance of the frame (a float): the
/// engine's `ExposureState[0].logLumAvg`, the metered value of its auto
/// exposure (WOR-1547).
pub const MEAN_LOG_LUMINANCE: &str = "mean_log_luminance";
/// The float `view` inputs that a table's `view_fields` or `view_inputs`
/// rule can name.
pub const NAMED_VIEW_INPUTS: &[&str] = &[SEASON, ADAPTED_LUMINANCE, MEAN_LOG_LUMINANCE];

pub use crate::time::TIME;

const COMPONENTS: [&str; 3] = ["x", "y", "z"];

/// The vector `view` input and the component that the leaf `name` is, for the
/// inputs that the translator reads by name: [`VIEW_OBJECT`] and [`OBJECT_AXES`].
pub(crate) fn vector_view(name: &str) -> Option<(&'static str, u8)> {
    let (base, c) = name.rsplit_once('.')?;
    let input = [VIEW_OBJECT].into_iter().chain(OBJECT_AXES).find(|input| *input == base)?;
    Some((input, COMPONENTS.iter().position(|x| *x == c)? as u8))
}

fn blank(name: &str, class: InputClass) -> GraphInput {
    GraphInput { name: name.to_owned(), class, value_type: None, encoding: None, attribute: None, entry: None, part: None, default: None }
}

struct Binder<'a> {
    s: &'a Sources<'a>,
    b: Bindings,
}

impl Binder<'_> {
    /// Declare the input, or check that it is the same as before.
    fn declare(&mut self, input: GraphInput) -> Result<(), Error> {
        match self.b.inputs.iter().find(|i| i.name == input.name) {
            Some(known) if *known == input => Ok(()),
            Some(known) if known.value_type != input.value_type && known.class == input.class => {
                Err(Error::Malformed(format!("the input {} is read as a float and as a vector", input.name)))
            }
            Some(_) => Err(Error::Malformed(format!("two different inputs have the name {}", input.name))),
            None => {
                self.b.inputs.push(input);
                Ok(())
            }
        }
    }

    /// The binding of a value input, or of one component of a vector input.
    /// The type of a mesh attribute and of a palette part is fixed. Another
    /// input is a vector if the leaf is a component.
    fn value(&mut self, mut input: GraphInput, component: Option<u8>) -> Result<LeafBinding, Error> {
        let fixed = match (input.attribute, input.part) {
            (Some(a), _) => Some(a.value_type()),
            (_, Some(p)) => Some(p.value_type()),
            _ => None,
        };
        let ty = fixed.unwrap_or(if component.is_some() { ValueType::Vector } else { ValueType::Float });
        input.value_type = Some(ty);
        let name = input.name.clone();
        self.declare(input)?;
        let component = match (ty, component) {
            (ValueType::Vector, Some(c)) if c < 3 => Some(c),
            (ValueType::Float, None | Some(0)) => None,
            _ => return Err(Error::Malformed(format!("the input {name} is read as a float and as a vector"))),
        };
        Ok(LeafBinding { input: name, component })
    }

    fn leaf(&mut self, name: &str) -> Result<LeafBinding, Error> {
        if name.starts_with(LIVE_PREFIX) {
            let live = &self.s.live.get(name).ok_or_else(|| Error::Malformed(format!("no input for {name}")))?.live;
            let mut input = blank(&live.name, InputClass::Parameter);
            match live.class {
                LiveClass::Parameter => {}
                LiveClass::PackedField => input.class = InputClass::PackedField,
                LiveClass::Palette { entry, part } => {
                    (input.class, input.entry, input.part) = (InputClass::PaletteEntry, Some(entry), Some(part));
                    if (part == PalettePart::Gloss) != live.component.is_none() {
                        return Err(Error::Malformed(format!("the palette input {} has the wrong type", live.name)));
                    }
                }
            }
            return self.value(input, live.component);
        }
        let front_facing = format!("builtin.{}", BuiltIn::FrontFacing as u32);
        let source = match self.s.mesh.get(name) {
            Some(MeshSource::Attribute { attribute, component }) => Some((*attribute, *component)),
            Some(MeshSource::ViewDistance) => return self.value(blank(VIEW_DISTANCE, InputClass::View), None),
            Some(MeshSource::ViewDepth) => return self.value(blank(VIEW_DEPTH, InputClass::View), None),
            Some(MeshSource::ViewTangent(axis)) => {
                return self.value(blank(VIEW_TANGENT, InputClass::View), Some(*axis));
            }
            Some(MeshSource::Screen(axis)) => {
                return self.value(blank(SCREEN_POSITION, InputClass::View), Some(*axis));
            }
            Some(MeshSource::CameraRight(axis)) => {
                return self.value(blank(CAMERA_RIGHT, InputClass::View), Some(*axis));
            }
            Some(MeshSource::Object(value)) => {
                let mut input = blank(&value.name, InputClass::ObjectValue);
                input.default = match value.default[..] {
                    [x] => Some(Ref::Float(x)),
                    [x, y, z] => Some(Ref::Vector([x, y, z])),
                    _ => return Err(Error::Malformed(format!("the default of {} is not a float or a vector", value.name))),
                };
                return self.value(input, value.component);
            }
            None if name == VIEW_DISTANCE => return self.value(blank(VIEW_DISTANCE, InputClass::View), None),
            None if name == VIEW_NORMAL => return self.value(blank(VIEW_TANGENT, InputClass::View), Some(2)),
            None if name == TIME => return self.value(blank(TIME, InputClass::View), None),
            None if NAMED_VIEW_INPUTS.contains(&name) => return self.value(blank(name, InputClass::View), None),
            None if name == front_facing => Some((MeshAttribute::FrontFacing, 0)),
            None if vector_view(name).is_some() => {
                let (input, component) = vector_view(name).expect("checked above");
                return self.value(blank(input, InputClass::View), Some(component));
            }
            None if name == crate::reads::VIEW_DITHER => return self.value(blank(name, InputClass::View), None),
            None => parse_mesh_leaf(name),
            _ => None,
        };
        if let Some((attribute, component)) = source {
            let mut input = blank(attribute_name(attribute), InputClass::MeshAttribute);
            input.attribute = Some(attribute);
            return self.value(input, Some(component));
        }
        if self.s.view_prefixes.iter().any(|p| name.starts_with(p.as_str())) {
            return match name.rsplit_once('.') {
                Some((base, c)) if COMPONENTS.contains(&c) => {
                    let component = COMPONENTS.iter().position(|x| *x == c).map(|i| i as u8);
                    self.value(blank(base, InputClass::View), component)
                }
                Some((_, "w")) => Err(unsupported(format!("fourth component of a view value: {name}"))),
                _ => self.value(blank(name, InputClass::View), None),
            };
        }
        Err(unsupported(format!("pixel input without a binding: {name}")))
    }

    fn texture(&mut self, image: &str) -> Result<TextureBinding, Error> {
        let t = self.s.textures.get(image).ok_or_else(|| unsupported(format!("texture without a file: {image}")))?;
        self.declare(GraphInput { encoding: Some(t.encoding), ..blank(&t.name, t.class) })?;
        Ok(TextureBinding { unorm: t.unorm, input: t.name.clone(), layer: t.layer.clone() })
    }
}

/// The inputs that the part of `g` below `roots` reads, in the order of the
/// first read, and the input of each leaf and of each texture.
pub fn bindings(g: &Graph, roots: &[NodeId], s: &Sources) -> Result<Bindings, Error> {
    let mut binder = Binder { s, b: Bindings::default() };
    for n in g.live(roots) {
        match &g.node(n).op {
            Op::Leaf(name) if !binder.b.leaves.contains_key(name) => {
                let binding = binder.leaf(name)?;
                binder.b.leaves.insert(name.clone(), binding);
            }
            Op::Tex(read) if !binder.b.textures.contains_key(&read.image) => {
                let binding = binder.texture(&read.image)?;
                binder.b.textures.insert(read.image.clone(), binding);
            }
            _ => {}
        }
    }
    Ok(binder.b)
}
