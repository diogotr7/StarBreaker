//! The vertex stage: what each input of a pixel shader is.
//!
//! The export index of `starbreaker-3d` does not see a change here: a change
//! to what [`classify`] or [`bind`] gives needs a new `SELECT_VERSION` in
//! `starbreaker-3d/src/shader_graph/select.rs`.
//!
//! A pixel shader names its inputs `TEXCOORD0..n`. A name is only the label
//! of a link location: the same name is a UV in one shader and a tangent in
//! another. The vertex shader that feeds the pixel shader decides it.
//!
//! [`classify`] translates one vertex shader and runs it on a few probe
//! vertices with known mesh streams: a tangent frame (packed as the mesh
//! stores it), a position, a colour and two UV sets. Each output scalar gets
//! the name of the probe value that it is equal to on all probes
//! ([`Component`]): a mesh value, the handedness sign, the distance from the
//! camera (the length of the position), the vector to the camera in the
//! tangent frame, the position on the screen (from the clip-space position
//! that the shader writes), or a constant. Three names come from the form of
//! the value, not from its numbers: the clip-space `w` that the shader writes
//! again (the depth of the point), a product of uniforms and constants, and
//! such a product times one mesh value. Explicit material matrix cells also
//! permit a structural affine UV/UV2 proof (vertex_affine.rs). A value that
//! is only a function of the view angle, with the material's own values, keeps
//! that function (vertex_facing.rs).
//! [`bind`] puts the results of all vertex shaders that link to one pixel
//! shader together, and gives no binding if they do not agree.
//!
//! What the probe assumes, and does not read from the shader:
//!
//! - The names of the vertex streams (`POSITION`, `TANGENT`, `BINORMAL`,
//!   `TEXCOORD0`, `SECOND_UV`, `COLOR`, and the unpacked `NORMAL`, which the
//!   probe fills with the normal of its tangent frame) and the packing of a tangent frame
//!   vector are those of the mesh format.
//! - The object is not moved and the material does not move its UV: a
//!   uniform that is a matrix row (`...[row].xyzw`) is that row of the
//!   identity matrix. A massive instance (`%_RT_MASSIVE_INSTANCING_ATTR`)
//!   is moved by a rotation and a position-scale instead
//!   (`transform_quatts_pos` in the shader include `QuatCommon`: rotate by
//!   `quatWorld`, scale by `posWorld.w`, add `posWorld.xyz`): the `w` of
//!   `quatWorld`, `quatWorldPrev` and `posWorld` is 1 ([`INSTANCE_ONES`]).
//!   The rotation of its zone comes after that (`ReferenceRotationToCR` in
//!   `FXConstantDefs`), and is the identity too: the include `vertexLib` makes
//!   the tangent frame from the matrix of the two (WOR-4833).
//! - A uniform whose name ends in `Scale` is 1, and all other uniforms and
//!   built-in inputs are 0. So the position passes through, and the probe is
//!   one instance in its first state.
//! - The view and the projection are not moved either: the clip-space
//!   position that the shader writes is the position. So a value that is
//!   `0.5 * x + 0.5` of the position is named a screen axis.
//! - A product of uniforms, including one multiplied by a mesh value,
//!   keeps its uniform inputs even when the probe makes it constant.
//!   A different constant that reads uniforms records their probe values
//!   as assumptions, so the material can be probed with its own values.
//! - A name that the probe values give (a mesh value, a view value, a
//!   screen axis, a constant) holds only for a material whose uniforms have
//!   the probe's values. The layout keeps, for each such scalar, the uniform
//!   leaves that it reads and the value that the probe gave each
//!   ([`VertexLayout::assumed`], WOR-975). The binding of a material
//!   compares them with the material's own values; where one differs, the
//!   shader decides: [`Probed::layout_with`] probes it again with the
//!   material's values. A name that comes from the form of the value (a
//!   product of uniforms, a mesh value times one, a derived value) keeps
//!   none: its value is the material's.
//! - The camera is at the origin (its position is a uniform, so it is 0). So
//!   the distance from the camera to the point is the length of the probe
//!   position. The probe positions have different lengths, and no other
//!   probe value is equal to them on all probes. The vector from the point to
//!   the camera is minus the position.
//!
//! One exception has no position: the vertex shader of a model that is a grid
//! of pictures ([`crate::picture`], [`Probed::of_pictures`], WOR-4939) makes
//! its one face from the number of the vertex. Only the table of such a model
//! asks for this probe. A value made from that number is
//! [`Component::Derived`], whatever its probe values: the export writes no
//! such face, so the table has a rule for each.
//!
//! Only the vertex shaders of a static mesh are probed: the streams
//! above with a position, no texture (also no array of textures or
//! samplers) and no storage buffer ([`buffers`] names those). A skinned or
//! deformed mesh has more streams, or reads its shape from a texture or a
//! buffer. A vertex shader with no position draws no mesh (a full-screen
//! pass).
//!
//! One buffer is probed too: the vertex that compute skinning wrote
//! ([`SKINNED_BUFFER`]). For some material flags a family has only vertex
//! shaders that read it (for example `HumanSkin_V2` with
//! `%CUSTOMISATION_ADVANCED`). The compute shader `Deformer_BShapes_DQSkinning`
//! writes each vertex as its position (`pos`) and its tangent frame as a
//! quaternion of four halves (`packedQTangent = PackHalf4(q)`, the sign of `w`
//! the handedness). The probe fills it with the probe vertex in its bind
//! pose: Blender deforms the mesh with the armature, as the game does before
//! this stage. The buffer is indexed by the vertex number, so the translator
//! reads this vertex's element (`[*]`). Its other members (`packedVelocity`)
//! are 0, as all uniforms: the vertex does not move.
//!
//! When no vertex shader of a static mesh links to a pixel shader, the
//! caller can probe those that read a stream no mesh file has
//! ([`Probed::with_absent_streams`], [`classify_with_absent_streams`];
//! WOR-1239). Such an input is 0 in every component. This is the engine's
//! rule, not a choice: the renderer binds no buffer to a stream that the
//! shader declares and the mesh does not have
//! (`CRenderMesh::BindStreamsToRenderPipeline` in the public CryEngine
//! source: `FX_SetVStream(i, NULL, 0, 0)`), and the input assembler reads 0
//! from a stream with no buffer. UIPlane `%ANTI_ALIASED_BORDERS` reads
//! `AACOORDS`, four distances to the edges (all components are data, so
//! none is filled with 1); its only cached vertex shaders are rigid-skinned
//! (`%_RT_SKINNING_RIGID`), which read the bone index `RIGIDSKIN`: 0, so
//! bone 0, whose rotation and translation (`g_RigidSkinQuat_Cur[0]`, a dual
//! quaternion) are those of a bone that is not moved, as the object of the
//! probe ([`RIGID_SKIN_QUATS`]). Only a fallback: a family whose pixel
//! shader has a static vertex shader is probed as before, so a rigid-skin
//! or other-format vertex shader never joins its probe.
//!
//! The last fallback, when neither probe above links: the vertex shaders
//! that also read a texture ([`Probed::with_vertex_textures`],
//! [`classify_with_vertex_textures`]; WOR-1335). Each output scalar that
//! reads a texture is [`Component::VertexTexture`], whatever its probe
//! values; every other output is named as before. A texture gather
//! (`OpImageGather`, which no graph has) is read there as such a value. The binding has a source
//! for such a value only if the table makes it a value of the object
//! (`vertex_texture` of `object_values`: Illum's ground colour, WOR-4759). Else
//! the material's own values decide whether its graph still reads it: HardSurface `%TERRAIN_BLENDING` with `BlendEcoSystemColor`
//! 0 mixes in none of the planet's ground colour.
//!
//! A texture that only moves the mesh is not one of those: the table names it
//! (`still_textures`, [`Probed::at_rest`]) and it reads 0 in the first two
//! probes, so its shader is that of a static mesh (WOR-4424). Illum
//! `%OCEAN_SWAY` and `%FLOAT_OCEAN_SURFACE` move a vertex by the displacement
//! in `WaterBuffer`, which is 0 for a point with no water region
//! (`GetWaterBufferDisplacementFromZonePos` of the include WaterBuffer).
//!
//! A value that the shader makes only from uniforms and from a word that each
//! object has for itself is no constant: a re-probe that names those bits
//! keeps the calculation ([`Component::OfObject`], vertex_object.rs, WOR-4833).

use std::collections::{BTreeMap, BTreeSet};

#[path = "vertex_affine.rs"]
mod affine;
pub use affine::OBJECT_SIZE;
#[path = "vertex_facing.rs"]
mod facing;
pub use facing::FacingExpr;
#[path = "vertex_object.rs"]
mod object;
pub use object::{ObjectBits, ObjectExpr};

use rspirv::spirv::{BuiltIn, StorageClass};

use crate::contract::{MeshAttribute, unpack_color};
use crate::graph::{Graph, Inputs, Kind, NodeId, Op, ScalarOp, TexRead};
use crate::module::{Module, Type};
use crate::translate::{Translation, translate, translate_vertex_number, translate_vertex_textures};
use crate::Error;

/// What one scalar of a vertex shader output is.
#[derive(Debug, Clone, PartialEq)]
pub enum Component {
    /// One component of a mesh attribute.
    Mesh { attribute: MeshAttribute, component: u8 },
    /// The same value on all probes.
    Constant(f32),
    /// The handedness sign of the tangent frame (1 or -1).
    Handedness,
    /// The distance from the camera to the point.
    ViewDistance,
    /// The clip-space `w` that the shader writes: the depth of the point
    /// along the camera axis (perspective). Found by form: the scalar is the
    /// same graph node as the fourth scalar of the clip-space position, and
    /// that is not a constant.
    ViewDepth,
    /// One axis of the vector from the point to the camera in the tangent
    /// frame, not normalised: axis 0 is `dot(tangent, camera - point)`, 1 is
    /// with the bitangent, 2 with the normal (the normal with the handedness
    /// sign, as [`MeshAttribute::Normal`]).
    ViewTangent(u8),
    /// One axis of the position of the point on the screen, before the
    /// divide by the clip-space `w`: axis 0 is `0.5 * x + 0.5 * w`, axis 1
    /// is `-0.5 * y + 0.5 * w` of the clip-space position that the shader
    /// writes. After the divide: 0 to 1 from the left and from the top edge.
    Screen(u8),
    /// A value that reads no vertex stream and is only a product of float
    /// constants and uniforms: `factor` times the product of the uniforms
    /// `leaves` (leaf names, sorted, a repeat is kept). It is one number for
    /// each material.
    Uniforms { factor: f32, leaves: Vec<String> },
    /// One component of a mesh attribute times a product of uniforms
    /// ([`Component::Uniforms`]), for example the vertex colour alpha times
    /// the opacity of the material. Found by form, as the product.
    ScaledMesh { attribute: MeshAttribute, component: u8, factor: f32, leaves: Vec<String> },
    /// Not one of the above. The names say what the shader makes it from:
    /// vertex streams by variable name, other inputs by leaf name. Sorted.
    Derived(Vec<String>),
    /// A structurally proven affine combination of UV.x/y and UV2.x/y,
    /// followed by an offset. Every uniform in it has a material value.
    UvAffine([f32; 5]),
    /// An affine combination of UV.x/y and UV2.x/y whose coefficients read
    /// texture matrix cells that the material moves with time
    /// ([`AffineCells`]). Only a re-probe that names such cells gives it.
    UvAffineCells(AffineCells),
    /// A function of the view angle alone (vertex_facing.rs): the alpha
    /// cut-off that Illum and Vegetation raise with `OpacityViewFalloff` on a
    /// surface seen from the side (WOR-4065). Only a re-probe gives one that
    /// reads a uniform: it needs the material's values.
    Facing(FacingExpr),
    /// A calculation with a word that each object has for itself, and with no
    /// mesh value (vertex_object.rs): the season of a plant. Only a re-probe
    /// that names the bits of such words gives it ([`Probed::layout_of_object`]).
    OfObject(ObjectExpr),
    /// A value that the vertex shader reads from these textures (variable
    /// names, sorted) for each vertex, in the last probe
    /// ([`Probed::with_vertex_textures`]): HardSurface `%TERRAIN_BLENDING`,
    /// the planet's ground colour under the vertex. The engine binds the
    /// textures at run time, so the graph has no input for it, unless the
    /// table makes it a value of the object (`object_values`).
    VertexTexture(Vec<String>),
}

/// Affine UV/UV2 coefficients and offset (as [`Component::UvAffine`]) that
/// are `base` plus, for each matrix cell leaf in `cells`, the cell's value
/// times its five coefficients.
#[derive(Debug, Clone, PartialEq)]
pub struct AffineCells {
    pub base: [f32; 5],
    pub cells: BTreeMap<String, [f32; 5]>,
}

/// The outputs of one vertex shader of a static mesh: link location to the
/// scalars of the output.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct VertexLayout {
    pub outputs: BTreeMap<u32, Vec<Component>>,
    /// For each scalar of `outputs`: the uniforms whose probe value its name
    /// assumes (see the module text). Empty for a name that comes from the
    /// form of the value. A location that is not here assumes nothing.
    pub assumed: BTreeMap<u32, Vec<Vec<Assumption>>>,
}

/// A uniform leaf that a scalar reads, and the value that the probe gave it.
/// The name of the scalar holds for a material that gives the leaf this
/// value.
#[derive(Debug, Clone, PartialEq)]
pub struct Assumption {
    /// The leaf name, as the binding names a uniform.
    pub leaf: String,
    /// How the shader reads it: a packed field of a word is read as `Kind::I`.
    pub kind: Kind,
    /// The probe value, as the bits of a value of `kind`.
    pub bits: u32,
}

/// The value that the probe gives a uniform (see the module text): a cell
/// of the diagonal of a matrix and a uniform whose name ends in `Scale` are
/// 1. The rotation and scale members in [`INSTANCE_ONES`] are 1 too, and a
/// bone of [`RIGID_SKIN_QUATS`] is the identity; all other uniforms are 0.
fn probe_uniform(kind: Kind, name: &str) -> u32 {
    if kind != Kind::F {
        return 0;
    }
    if RIGID_SKIN_QUATS.iter().any(|q| name.contains(*q)) {
        // The rotation (`[0]`) of each bone (`[*]` or a constant index,
        // AuxMesh reads bone `[0]`, WOR-1135) is the identity quaternion, the
        // translation (`[1]`) is 0: a bone that is not moved.
        return if name.ends_with("][0].w") { 1.0f32.to_bits() } else { 0 };
    }
    let one = match matrix_cell(name) {
        Some((row, column)) => row == column,
        None => {
            name.rsplit_once('.').is_some_and(|(rest, _)| rest.ends_with("Scale"))
                || INSTANCE_ONES.iter().any(|member| name.ends_with(member))
        }
    };
    if one { 1.0f32.to_bits() } else { 0.0f32.to_bits() }
}

/// A value is equal to a probe value inside this difference. The packed
/// tangent frame has 15 bits for each component.
const TOLERANCE: f32 = 2e-3;
/// Number of probe vertices.
const PROBES: usize = 4;
/// The smallest third component of a probe tangent or bitangent. The shader
/// makes that component from the two others, and near 0 the 15 bits of
/// those are not enough for [`TOLERANCE`].
const MIN_THIRD: f32 = 0.25;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Stream {
    Position,
    Color,
    Uv,
    Uv2,
    Tangent,
    Bitangent,
    /// The normal stream of the mesh file (`IVONORMALS`), unpacked: AuxMesh
    /// `AuxMeshVS` reads it (WOR-1135).
    Normal,
    /// The tangent frame as a quaternion of four halves in two words (the
    /// compute-skinned vertex, [`SKINNED_BUFFER`]).
    QTangent,
    /// A stream that no mesh file has ([`MESH_FILE_STREAMS`]): 0 in every
    /// component. Only with [`Probed::with_absent_streams`] (see the module
    /// text).
    Absent,
    /// The number of the vertex ([`Probed::of_pictures`]): each value that
    /// reads it is [`Component::Derived`].
    VertexNumber,
}

/// The storage buffer of the compute-skinned vertex, and the names of its
/// members that the probe fills (see the module text).
const SKINNED_BUFFER: (&str, [(&str, Stream); 2]) =
    ("ComputeSkinningInputBuffer", [("pos", Stream::Position), ("packedQTangent", Stream::QTangent)]);

impl Stream {
    /// The stream of a vertex input semantic; with `absent`, a semantic that
    /// no mesh file has is [`Stream::Absent`].
    fn of(semantic: &str, absent: bool) -> Option<Self> {
        match MESH_FILE_STREAMS.iter().find(|(name, _)| *name == semantic) {
            Some((_, stream)) => *stream,
            None => absent.then_some(Stream::Absent),
        }
    }
}

/// The mesh values of one probe vertex.
struct Probe {
    tangent: [f32; 3],
    bitangent: [f32; 3],
    normal: [f32; 3],
    sign: f32,
    position: [f32; 3],
    color: [f32; 4],
    uv: [f32; 2],
    uv2: [f32; 2],
}

/// Pseudo-random numbers for the probes (a 64-bit linear generator).
struct Random(u64);

impl Random {
    fn between(&mut self, low: f32, high: f32) -> f32 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        low + (high - low) * ((self.0 >> 40) as f32 / (1u64 << 24) as f32)
    }

    fn vec3(&mut self, low: f32, high: f32) -> [f32; 3] {
        [0; 3].map(|_| self.between(low, high))
    }
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn length(v: [f32; 3]) -> f32 {
    v.iter().map(|x| x * x).sum::<f32>().sqrt()
}

fn unit(v: [f32; 3]) -> Option<[f32; 3]> {
    let length = length(v);
    (length > 1e-3).then(|| v.map(|x| x / length))
}

/// The probe vertices. The ranges keep the values of two streams apart: a
/// colour and the first UV set are below 1, the second UV set is above 1.
fn probes() -> Vec<Probe> {
    let mut random = Random(7);
    let mut out = Vec::new();
    while out.len() < PROBES {
        let Some(tangent) = unit(random.vec3(-1.0, 1.0)) else { continue };
        let Some(bitangent) = unit(random.vec3(-1.0, 1.0)).and_then(|v| unit(cross(v, tangent))) else { continue };
        if tangent[2].abs() < MIN_THIRD || bitangent[2].abs() < MIN_THIRD {
            continue;
        }
        let sign = if out.len() % 2 == 1 { -1.0 } else { 1.0 };
        let mask = matches!(out.len(), 0 | 3);
        out.push(Probe {
            tangent,
            bitangent,
            normal: cross(tangent, bitangent).map(|x| sign * x),
            sign,
            position: random.vec3(-3.0, 3.0),
            color: with_mask([0; 4].map(|_| random.between(0.1, 0.9)), mask),
            uv: [0; 2].map(|_| random.between(0.1, 0.9)),
            uv2: [0; 2].map(|_| random.between(1.1, 1.9)),
        });
    }
    out
}

/// The colour with the displacement mask of its bits ([`unpack_color`]) set to
/// `mask`. The mask has two values only: it is 1 on some probes and 0 on
/// others, else each constant 0 or 1 of a shader has its name.
fn with_mask(mut color: [f32; 4], mask: bool) -> [f32; 4] {
    let is_set = unpack_color(color.map(|c| (c * 255.0) as u8))[3] == 1.0;
    if is_set != mask {
        // The mask is bit 1 of the blue byte.
        color[2] += if mask { 2.0 } else { -2.0 } / 255.0;
    }
    color
}

/// A unit vector as the mesh packs it: two components of 15 bits, bit 30 if
/// the third is negative, and bit 31 for the handedness (tangent only).
fn pack(v: [f32; 3], top: bool) -> u32 {
    let part = |x: f32| ((x * 16383.0).round() as i32 + 0x3FFF) as u32 & 0x7FFF;
    part(v[0]) | part(v[1]) << 15 | u32::from(v[2] < 0.0) << 30 | u32::from(top) << 31
}

/// A float as a half (`f32tof16`): round to nearest even, with subnormals.
fn half(x: f32) -> u32 {
    let bits = x.to_bits();
    let sign = (bits >> 16) & 0x8000;
    let magnitude = x.abs();
    if magnitude >= 65520.0 {
        return sign | 0x7C00;
    }
    // Below 2^-14 the half is subnormal: steps of 2^-24.
    if magnitude < 6.103_515_6e-5 {
        return sign | (magnitude * 16_777_216.0).round_ties_even() as u32;
    }
    let exponent = ((bits >> 23) & 0xFF) as i32 - 127 + 15;
    let mantissa = bits & 0x7F_FFFF;
    let mut out = ((exponent as u32) << 10) | (mantissa >> 13);
    let rest = mantissa & 0x1FFF;
    if rest > 0x1000 || (rest == 0x1000 && out & 1 == 1) {
        out += 1;
    }
    sign | out
}

/// The tangent frame of a probe as the compute-skinned vertex stores it: the
/// rotation whose columns are the tangent, the bitangent and their cross
/// product, as a unit quaternion `(x, y, z, w)`, with `w` negative for the
/// handedness -1, packed as `PackHalf4` (`CIGMathLib`): `x << 16 | y`,
/// `z << 16 | w`. The vertex shader decodes it with `QTangentToTangentFrame`:
/// the tangent and the bitangent are the first two columns of the rotation,
/// the handedness the sign of `w`.
fn pack_qtangent(p: &Probe) -> [u32; 2] {
    let (t, b) = (p.tangent, p.bitangent);
    let n = cross(t, b);
    // The column-major rotation m[row][column].
    let m = [[t[0], b[0], n[0]], [t[1], b[1], n[1]], [t[2], b[2], n[2]]];
    let trace = m[0][0] + m[1][1] + m[2][2];
    let q = if trace > 0.0 {
        let s = 0.5 / (trace + 1.0).sqrt();
        [(m[2][1] - m[1][2]) * s, (m[0][2] - m[2][0]) * s, (m[1][0] - m[0][1]) * s, 0.25 / s]
    } else if m[0][0] > m[1][1] && m[0][0] > m[2][2] {
        let s = 2.0 * (1.0 + m[0][0] - m[1][1] - m[2][2]).sqrt();
        [0.25 * s, (m[0][1] + m[1][0]) / s, (m[0][2] + m[2][0]) / s, (m[2][1] - m[1][2]) / s]
    } else if m[1][1] > m[2][2] {
        let s = 2.0 * (1.0 + m[1][1] - m[0][0] - m[2][2]).sqrt();
        [(m[0][1] + m[1][0]) / s, 0.25 * s, (m[1][2] + m[2][1]) / s, (m[0][2] - m[2][0]) / s]
    } else {
        let s = 2.0 * (1.0 + m[2][2] - m[0][0] - m[1][1]).sqrt();
        [(m[0][2] + m[2][0]) / s, (m[1][2] + m[2][1]) / s, 0.25 * s, (m[1][0] - m[0][1]) / s]
    };
    // q and -q are one rotation: the sign of w is free for the handedness.
    let flip = if (q[3] < 0.0) != (p.sign < 0.0) { -1.0 } else { 1.0 };
    let q = q.map(|x| half(x * flip));
    [q[0] << 16 | q[1], q[2] << 16 | q[3]]
}

/// The value of a uniform leaf for a probe run, as the bits of a value of
/// the kind, or nothing for the probe's value.
pub type UniformValue<'a> = &'a dyn Fn(Kind, &str) -> Option<u32>;

/// The inputs of one probe run.
struct ProbeInputs<'a> {
    probe: &'a Probe,
    /// Variable name of each vertex stream.
    streams: &'a [(String, Stream)],
    uniform: UniformValue<'a>,
}

/// The stream of a leaf: its variable name, the stream, and the component
/// that the leaf is.
fn stream_of<'a>(streams: &'a [(String, Stream)], leaf: &str) -> Option<(&'a str, Stream, usize)> {
    streams.iter().find_map(|(name, stream)| {
        let rest = leaf.strip_prefix(name.as_str())?;
        let component = match rest.strip_prefix('.') {
            Some(component) => "xyzw".find(component)?,
            None if rest.is_empty() => 0,
            None => return None,
        };
        Some((name.as_str(), *stream, component))
    })
}

/// The members of a massive instance (`SMassiveInstanceData` in the shader
/// include `FXConstantDefs`) and of its zone (`ReferencePosition` there) that
/// are 1 for an instance that is not moved: the `w` of the rotation
/// quaternions, and the scale in `posWorld.w`.
const INSTANCE_ONES: [&str; 5] =
    ["].quatWorld.w", "].quatWorldPrev.w", "].posWorld.w", "].vZoneRotation.w", "].vPrevZoneRotation.w"];

/// The bone dual quaternions of rigid skinning (`float2x4
/// g_RigidSkinQuat_Cur[MAX_BONES]` in the shader include `FXConstantDefs`,
/// read by `RigidSkinPosition` of `ModificatorVT`: row 0 the rotation, row 1
/// the translation). The probe gives each bone the identity: the object is
/// not moved (see the module text).
const RIGID_SKIN_QUATS: [&str; 2] = ["g_RigidSkinQuat_Cur", "g_RigidSkinQuat_Prev"];

/// True for `...[<row>].<component>`, with the row and the component.
fn matrix_cell(leaf: &str) -> Option<(usize, usize)> {
    let (rest, component) = leaf.rsplit_once('.')?;
    let row = rest.strip_suffix(']')?.rsplit_once('[')?.1.parse().ok()?;
    Some((row, "xyzw".find(component).filter(|_| component.len() == 1)?))
}

impl Inputs for ProbeInputs<'_> {
    fn leaf(&mut self, kind: Kind, name: &str) -> u32 {
        let p = self.probe;
        if let Some((_, stream, i)) = stream_of(self.streams, name) {
            let values: &[f32] = match stream {
                Stream::Tangent => return pack(p.tangent, p.sign < 0.0),
                Stream::Bitangent => return pack(p.bitangent, false),
                Stream::QTangent => return pack_qtangent(p).get(i).copied().unwrap_or(0),
                Stream::Absent | Stream::VertexNumber => return 0,
                Stream::Position => &p.position,
                Stream::Color => &p.color,
                Stream::Uv => &p.uv,
                Stream::Uv2 => &p.uv2,
                Stream::Normal => &p.normal,
            };
            // A stream with more components than the mesh value: a position
            // with four components has 1 in the fourth.
            return values.get(i).copied().unwrap_or(1.0).to_bits();
        }
        (self.uniform)(kind, name).unwrap_or_else(|| probe_uniform(kind, name))
    }

    fn texture(&mut self, _: &TexRead, _: &[f32], _: Option<f32>) -> [f32; 4] {
        [0.0; 4]
    }
}

fn leaf_name(graph: &Graph, n: NodeId) -> Option<&str> {
    match &graph.node(n).op {
        Op::Leaf(name) | Op::Field { leaf: name, .. } => Some(name),
        _ => None,
    }
}

/// The name of the values of one output scalar on the probes. `clips`: the
/// clip-space position that the shader writes on each probe.
fn name(values: &[f32], probes: &[Probe], clips: Option<&[[f32; 4]]>) -> Option<Component> {
    use MeshAttribute::*;
    if values.iter().any(|v| v.is_nan()) {
        return None;
    }
    let mesh = |attribute, component| Component::Mesh { attribute, component };
    let mut candidates: Vec<(Component, Box<dyn Fn(&Probe) -> f32>)> = Vec::new();
    for i in 0..3 {
        candidates.push((mesh(Tangent, i as u8), Box::new(move |p| p.tangent[i])));
        candidates.push((mesh(Bitangent, i as u8), Box::new(move |p| p.bitangent[i])));
        candidates.push((mesh(Normal, i as u8), Box::new(move |p| p.normal[i])));
        candidates.push((mesh(Position, i as u8), Box::new(move |p| p.position[i])));
        candidates.push((mesh(Color, i as u8), Box::new(move |p| p.color[i])));
    }
    for i in 0..2 {
        candidates.push((mesh(Uv, i as u8), Box::new(move |p| p.uv[i])));
        candidates.push((mesh(Uv2, i as u8), Box::new(move |p| p.uv2[i])));
    }
    candidates.push((mesh(ColorAlpha, 0), Box::new(|p| p.color[3])));
    // The shader makes the stored byte of each channel (`int(c * 255)`).
    let unpacked = |p: &Probe| unpack_color(p.color.map(|c| (c * 255.0) as u8));
    for i in 0..3 {
        candidates.push((mesh(UnpackedColor, i as u8), Box::new(move |p| unpacked(p)[i])));
    }
    candidates.push((mesh(UnpackedColorAlpha, 0), Box::new(move |p| unpacked(p)[3])));
    candidates.push((Component::Handedness, Box::new(|p| p.sign)));
    candidates.push((Component::ViewDistance, Box::new(|p| length(p.position))));
    // The camera is at the origin: the vector from the point to it is minus the position.
    for i in 0..3 {
        let row = move |p: &Probe| [p.tangent, p.bitangent, p.normal][i];
        candidates.push((Component::ViewTangent(i as u8), Box::new(move |p| -dot(row(p), p.position))));
    }
    let mut hits: Vec<Component> = candidates
        .into_iter()
        .filter(|(_, value)| values.iter().zip(probes).all(|(v, p)| (v - value(p)).abs() < TOLERANCE))
        .map(|(component, _)| component)
        .collect();
    if let Some(clips) = clips {
        let screen: [fn(&[f32; 4]) -> f32; 2] = [|c| 0.5 * c[0] + 0.5 * c[3], |c| -0.5 * c[1] + 0.5 * c[3]];
        for (axis, value) in screen.iter().enumerate() {
            if values.iter().zip(clips).all(|(v, c)| (v - value(c)).abs() < TOLERANCE) {
                hits.push(Component::Screen(axis as u8));
            }
        }
    }
    let mut hits = hits.into_iter();
    match (hits.next(), hits.next()) {
        (Some(hit), None) => Some(hit),
        (None, _) if values.iter().all(|v| (v - values[0]).abs() < 1e-6) => Some(Component::Constant(values[0])),
        _ => None,
    }
}

/// A value that is only a product of float constants, uniform leaves and at
/// most one component of a vertex stream: the factor, the sorted uniform
/// leaves (a leaf that is used two times is in the list two times), and the
/// mesh value. Nothing for another value, or with no uniform.
fn uniform_product(
    graph: &Graph,
    root: NodeId,
    streams: &[(String, Stream)],
) -> Option<(f32, Vec<String>, Option<(MeshAttribute, u8)>)> {
    let (mut factor, mut leaves, mut mesh, mut stack) = (1.0f32, Vec::new(), None, vec![root]);
    while let Some(n) = stack.pop() {
        let node = graph.node(n);
        if node.kind != Kind::F {
            return None;
        }
        match &node.op {
            Op::Const(bits) => factor *= f32::from_bits(*bits),
            Op::Leaf(name) => match stream_of(streams, name) {
                None => leaves.push(name.clone()),
                Some((_, stream, i)) if mesh.is_none() => mesh = Some(mesh_value(stream, i)?),
                Some(_) => return None,
            },
            Op::Scalar(ScalarOp::Mul) => stack.extend(&node.args),
            _ => return None,
        }
    }
    leaves.sort();
    (!leaves.is_empty()).then_some((factor, leaves, mesh))
}

/// The mesh value that component `i` of a stream is, as [`name`] names the
/// probe values. A packed stream (the tangent frame) is no mesh value.
fn mesh_value(stream: Stream, i: usize) -> Option<(MeshAttribute, u8)> {
    use MeshAttribute::*;
    let attribute = match (stream, i) {
        (Stream::Position, 0..3) => Position,
        (Stream::Color, 0..3) => Color,
        (Stream::Color, 3) => return Some((ColorAlpha, 0)),
        (Stream::Uv, 0..2) => Uv,
        (Stream::Uv2, 0..2) => Uv2,
        (Stream::Normal, 0..3) => Normal,
        _ => return None,
    };
    Some((attribute, i as u8))
}

/// The outputs of a vertex shader, or nothing if it is not the shader of a
/// static mesh (see the module text).
pub fn classify(module: &Module) -> Result<Option<VertexLayout>, Error> {
    Ok(Probed::new(module)?.map(|p| p.layout()))
}

/// [`classify`] with [`Probed::with_absent_streams`].
pub fn classify_with_absent_streams(module: &Module) -> Result<Option<VertexLayout>, Error> {
    Ok(Probed::with_absent_streams(module)?.map(|p| p.layout()))
}

/// [`classify`] with [`Probed::with_vertex_textures`].
pub fn classify_with_vertex_textures(module: &Module) -> Result<Option<VertexLayout>, Error> {
    Ok(Probed::with_vertex_textures(module)?.map(|p| p.layout()))
}

/// The vertex stage of a static mesh, translated, ready to probe.
pub struct Probed {
    graph: Graph,
    /// The scalars of each output variable in `graph`.
    outputs: BTreeMap<String, Vec<NodeId>>,
    /// The link location of each located output.
    locations: BTreeMap<String, u32>,
    /// The vertex streams that the probe fills.
    streams: Vec<(String, Stream)>,
    /// The textures of the vertex shader in the last probe
    /// ([`Probed::with_vertex_textures`]): an output that reads one is
    /// [`Component::VertexTexture`]. Any other texture reads 0 (one that only
    /// the domain shader of `crate::domain` reads), so in the other probes
    /// this is empty.
    textured: BTreeSet<String>,
}

impl Probed {
    /// The vertex shader `module`, or nothing if it is not the shader of a
    /// static mesh (see the module text).
    pub fn new(module: &Module) -> Result<Option<Self>, Error> {
        Self::at_rest(module, false, &BTreeMap::new())
    }

    /// [`Probed::new`], where a vertex input whose stream no mesh file has
    /// reads 0 (see the module text): for a pixel shader that no vertex
    /// shader of a static mesh feeds.
    pub fn with_absent_streams(module: &Module) -> Result<Option<Self>, Error> {
        Self::at_rest(module, true, &BTreeMap::new())
    }

    /// [`Probed::new`], where the shader can also read textures: each output
    /// scalar that reads one is [`Component::VertexTexture`] (see the module
    /// text). For a pixel shader that neither probe above feeds. A shader
    /// that the translator does not support yet ([`Error::Unsupported`]) is
    /// not one that this probe takes, as for a texture in the probes above:
    /// the pixel shader keeps the refusal that names the shaders' textures
    /// (`per_vertex_value`), not the translator's gap in a shader that it
    /// cannot use anyway.
    pub fn with_vertex_textures(module: &Module) -> Result<Option<Self>, Error> {
        let Some(streams) = streams_with(module, false, &|_, _| true)? else { return Ok(None) };
        let Some(t) = supported(translate_vertex_textures(module))? else { return Ok(None) };
        let textured = textures(module)?.into_iter().collect();
        Ok(Some(Probed { graph: t.graph, outputs: t.outputs, locations: output_locations(module), streams, textured }))
    }

    /// [`Probed::new`], or with `absent` [`Probed::with_absent_streams`],
    /// where the textures that `still` names (`still_textures` of the table)
    /// read 0 and do not stop the probe: they only move the mesh, and the
    /// export writes it at rest (see the module text). A sampler has no still
    /// name, as other textures can share it: it stops the probe unless the
    /// shader reads a still texture.
    pub fn at_rest(module: &Module, absent: bool, still: &BTreeMap<String, String>) -> Result<Option<Self>, Error> {
        let moves = module.vars.keys().any(|&id| still.contains_key(&module.var_name(id)));
        let allowed = |name: &str, ty: &Type| still.contains_key(name) || moves && matches!(ty, Type::Sampler);
        let Some(streams) = streams_with(module, absent, &allowed)? else { return Ok(None) };
        let t = translate(module)?;
        Ok(Some(Probed { graph: t.graph, outputs: t.outputs, locations: output_locations(module), streams, textured: BTreeSet::new() }))
    }

    /// The vertex shader of a model that is a grid of pictures: it reads no
    /// vertex stream, and makes its face from the number of the vertex (see
    /// the module text). Nothing for a shader that reads a stream, a texture
    /// or a run-time buffer.
    pub fn of_pictures(module: &Module) -> Result<Option<Self>, Error> {
        let reads_stream = module.vars.iter().any(|(&id, var)| var.class == StorageClass::Input && module.location(id).is_some());
        if reads_stream || !textures(module)?.is_empty() || !buffers(module)?.is_empty() {
            return Ok(None);
        }
        let t = translate_vertex_number(module)?;
        let streams = vec![(format!("builtin.{}", BuiltIn::VertexIndex as u32), Stream::VertexNumber)];
        Ok(Some(Probed { graph: t.graph, outputs: t.outputs, locations: output_locations(module), streams, textured: BTreeSet::new() }))
    }

    /// This vertex stage with the domain shader `domain` after it
    /// (`crate::domain`): its outputs put on the graph of this stage.
    pub(crate) fn with_domain(
        mut self,
        domain: &Module,
        compose: impl FnOnce(&mut Graph, &BTreeMap<String, Vec<NodeId>>) -> Result<BTreeMap<String, Vec<NodeId>>, Error>,
    ) -> Result<Self, Error> {
        self.outputs = compose(&mut self.graph, &self.outputs)?;
        self.locations = output_locations(domain);
        Ok(self)
    }

    #[cfg(test)]
    pub(crate) fn from_parts(
        graph: Graph,
        outputs: BTreeMap<String, Vec<NodeId>>,
        locations: BTreeMap<String, u32>,
        streams: Vec<(String, Stream)>,
        textured: BTreeSet<String>,
    ) -> Self {
        Probed { graph, outputs, locations, streams, textured }
    }

    /// The outputs, with the probe's uniform values.
    pub fn layout(&self) -> VertexLayout {
        self.layout_with(&|_, _| None)
    }

    /// The outputs, with the value `uniform` gives each uniform leaf that it
    /// has one for, and the probe's value for the others. The assumptions
    /// ([`VertexLayout::assumed`]) stay those of the probe.
    pub fn layout_with(&self, uniform: UniformValue) -> VertexLayout {
        self.layout_with_cells(uniform, &|_| false)
    }

    /// [`Probed::layout_with`], where each matrix cell leaf that `cell`
    /// names stays a symbol of an affine UV proof
    /// ([`Component::UvAffineCells`]): a cell that the material moves with
    /// time.
    pub fn layout_with_cells(&self, uniform: UniformValue, cell: &dyn Fn(&str) -> bool) -> VertexLayout {
        layout(&self.graph, &self.outputs, &self.locations, &self.streams, uniform, cell, &self.textured)
    }

    /// [`Probed::layout_with_cells`], where a value that changes with the bits
    /// `bits` of a leaf, and reads nothing of the mesh, stays a calculation
    /// ([`Component::OfObject`]).
    pub fn layout_of_object(&self, uniform: UniformValue, cell: &dyn Fn(&str) -> bool, bits: ObjectBits) -> VertexLayout {
        let mut layout = self.layout_with_cells(uniform, cell);
        for (name, scalars) in &self.outputs {
            let Some(location) = self.locations.get(name) else { continue };
            for (i, &root) in scalars.iter().enumerate() {
                if let Some(expr) = object::of_object(&self.graph, root, &self.streams, bits) {
                    layout.outputs.get_mut(location).expect("a located output")[i] = Component::OfObject(expr);
                    layout.assumed.get_mut(location).expect("a located output")[i] = Vec::new();
                }
            }
        }
        layout
    }
}

/// The translation, or nothing for a shader that the translator does not
/// support yet: the last probe does not take it ([`Probed::with_vertex_textures`]).
pub(crate) fn supported(translation: Result<Translation, Error>) -> Result<Option<Translation>, Error> {
    match translation {
        Err(Error::Unsupported(_)) => Ok(None),
        other => other.map(Some),
    }
}

/// The vertex streams of a vertex shader by variable name, or nothing if it
/// is not the shader of a static mesh (see the module text). With `absent`, a stream that no mesh file has is
/// [`Stream::Absent`]. A texture or a sampler that `allowed` takes, by its name
/// and its type, does not stop the probe.
fn streams_with(
    module: &Module,
    absent: bool,
    allowed: &dyn Fn(&str, &Type) -> bool,
) -> Result<Option<Vec<(String, Stream)>>, Error> {
    let mut streams = Vec::new();
    for (&id, var) in &module.vars {
        let name = module.var_name(id);
        match (var.class, module.location(id)) {
            (StorageClass::Input, Some(_)) => {
                let Some(stream) = Stream::of(name.rsplit('.').next().unwrap_or(&name), absent) else { return Ok(None) };
                streams.push((name, stream));
            }
            (StorageClass::Output, Some(_)) => {}
            (StorageClass::StorageBuffer, _) => match skinned_streams(module, &name, var.pointee)? {
                Some(skinned) => streams.extend(skinned),
                None => return Ok(None),
            },
            _ if is_texture(module, var.pointee)? && !allowed(&name, resource_type(module, var.pointee)?) => return Ok(None),
            _ => {}
        }
    }
    // A vertex shader that reads no position draws no mesh: for example the
    // triangle of a full-screen pass, made from the vertex number.
    if !streams.iter().any(|(_, stream)| *stream == Stream::Position) {
        return Ok(None);
    }
    Ok(Some(streams))
}

/// The streams of the compute-skinned vertex buffer ([`SKINNED_BUFFER`]):
/// leaf prefix (`<buffer>.<member>[*].<field>`) to the stream. Nothing for
/// another buffer, or one whose element has not both fields.
fn skinned_streams(module: &Module, name: &str, ty: u32) -> Result<Option<Vec<(String, Stream)>>, Error> {
    let (buffer, fields) = SKINNED_BUFFER;
    if name != buffer {
        return Ok(None);
    }
    // A block with one member: the runtime array of the vertices.
    let Type::Struct { members } = module.ty(ty)? else { return Ok(None) };
    let [array] = members.as_slice() else { return Ok(None) };
    let Type::RuntimeArray { elem } = module.ty(*array)? else { return Ok(None) };
    let Type::Struct { members: vertex } = module.ty(*elem)? else { return Ok(None) };
    let labels: Vec<String> = (0..vertex.len() as u32).map(|i| module.member_label(*elem, i)).collect();
    let prefix = format!("{name}.{}[*]", module.member_label(ty, 0));
    let streams: Vec<(String, Stream)> = fields
        .iter()
        .filter(|(field, _)| labels.iter().any(|l| l == field))
        .map(|(field, stream)| (format!("{prefix}.{field}"), *stream))
        .collect();
    Ok((streams.len() == fields.len()).then_some(streams))
}

/// The variables of a shader that are textures or samplers (also arrays of
/// them), by name, in order. A vertex shader with one reads a value for each
/// vertex from a texture, so it is not the shader of a static mesh
/// ([`Probed::new`]).
pub fn textures(module: &Module) -> Result<Vec<String>, Error> {
    let mut names = Vec::new();
    for (&id, var) in &module.vars {
        if is_texture(module, var.pointee)? {
            names.push(module.var_name(id));
        }
    }
    names.sort();
    Ok(names)
}

/// The storage buffers of a shader other than the compute-skinned vertex
/// ([`SKINNED_BUFFER`]), by name, sorted. The engine fills them at run time,
/// so a vertex shader that reads one is not the shader of a static mesh
/// ([`Probed::new`]): Lightning `LightningVS` reads the atmosphere's
/// out-scattering for each vertex from `ScatteringQueryResults` (WOR-1135).
pub fn buffers(module: &Module) -> Result<Vec<String>, Error> {
    let mut names = Vec::new();
    for (&id, var) in &module.vars {
        let name = module.var_name(id);
        if var.class == StorageClass::StorageBuffer && skinned_streams(module, &name, var.pointee)?.is_none() {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

/// The vertex input semantics that a stream of a mesh file gives: the
/// position and UV (`IVOVERTSUVS`), the colour, the second UV set
/// (`IVONORMALS2` of 4 bytes), the normal, the tangent frame
/// (`IVOTANGENTS`, `IVOQTANGENTS`) and the bones (`IVOBONEMAP`,
/// `IVOBONEMAP32`). The stream census of LIVE (`starbreaker skin
/// scan-streams`, 351,881 mesh files, WOR-1123) finds no other stream type
/// in more than one file except `0x9D51C5EE` (2 bytes, 20 files), which
/// cannot be a vector. Each other semantic has no stream in any mesh file.
/// With the stream that the probe fills for each; the bones have none here
/// (a skinned vertex is read through [`SKINNED_BUFFER`]). One list, so that
/// [`Stream::of`] and [`absent_streams`] cannot drift apart (WOR-1293).
const MESH_FILE_STREAMS: [(&str, Option<Stream>); 9] = [
    ("POSITION", Some(Stream::Position)),
    ("COLOR", Some(Stream::Color)),
    ("TEXCOORD0", Some(Stream::Uv)),
    ("SECOND_UV", Some(Stream::Uv2)),
    ("NORMAL", Some(Stream::Normal)),
    ("TANGENT", Some(Stream::Tangent)),
    ("BINORMAL", Some(Stream::Bitangent)),
    ("BLENDWEIGHT", None),
    ("BLENDINDICES", None),
];

/// The vertex inputs of a shader (semantic, the last part of the variable
/// name) that no mesh file has a stream for ([`MESH_FILE_STREAMS`]), in
/// order. The engine fills such a stream at run time or not at all, so a
/// vertex shader that reads one is not the shader of a static mesh
/// ([`Probed::new`]): UIPlane `%ANTI_ALIASED_BORDERS` reads `AACOORDS`
/// (`ModificatorVT`), the distances to the edges of the plane by which the
/// pixel shader fades the alpha (WOR-1123).
pub fn absent_streams(module: &Module) -> Vec<String> {
    let mut names: Vec<String> = module
        .vars
        .iter()
        .filter(|&(&id, var)| var.class == StorageClass::Input && module.location(id).is_some())
        .map(|(&id, _)| module.var_name(id).rsplit('.').next().unwrap_or_default().to_owned())
        .filter(|semantic| !MESH_FILE_STREAMS.iter().any(|(name, _)| name == semantic))
        .collect();
    names.sort();
    names.dedup();
    names
}

/// True for a texture, a sampler, or an array of them (bindless).
fn is_texture(module: &Module, ty: u32) -> Result<bool, Error> {
    Ok(matches!(resource_type(module, ty)?, Type::Image { .. } | Type::Sampler | Type::SampledImage))
}

/// The type `ty`, or for an array that of its elements.
fn resource_type(module: &Module, mut ty: u32) -> Result<&Type, Error> {
    loop {
        match module.ty(ty)? {
            Type::Array { elem, .. } | Type::RuntimeArray { elem } => ty = *elem,
            other => return Ok(other),
        }
    }
}

/// The link location of each located output of a shader, by variable name.
pub(crate) fn output_locations(module: &Module) -> BTreeMap<String, u32> {
    module
        .vars
        .iter()
        .filter(|(_, var)| var.class == StorageClass::Output)
        .filter_map(|(&id, _)| Some((module.var_name(id), module.location(id)?)))
        .collect()
}

/// The names of the located outputs of a stage: `outputs` are the scalars of
/// each output variable in `graph`, `locations` their link locations, and
/// `streams` the vertex streams that the probe fills. An output that reads one
/// of the textures `textured` (the last probe) is [`Component::VertexTexture`].
#[allow(clippy::too_many_arguments)]
pub(crate) fn layout(
    graph: &Graph,
    outputs: &BTreeMap<String, Vec<NodeId>>,
    locations: &BTreeMap<String, u32>,
    streams: &[(String, Stream)],
    uniform: UniformValue,
    cell: &dyn Fn(&str) -> bool,
    textured: &BTreeSet<String>,
) -> VertexLayout {
    let located: Vec<(u32, &Vec<NodeId>)> =
        outputs.iter().filter_map(|(name, scalars)| Some((*locations.get(name)?, scalars))).collect();
    let mut roots: Vec<NodeId> = located.iter().flat_map(|(_, scalars)| scalars.iter().copied()).collect();
    let count = roots.len();
    let clip_name = format!("builtin.{}", BuiltIn::Position as u32);
    let clip = outputs.iter().find(|(name, scalars)| **name == clip_name && scalars.len() == 4).map(|(_, c)| c);
    if let Some(clip) = clip {
        roots.extend(clip);
    }
    // The clip-space w. The graph is hash-consed, so a value that the shader
    // writes again is the same node. A constant w is no depth (no perspective).
    let clip_w = clip.map(|c| c[3]).filter(|&w| !matches!(graph.node(w).op, Op::Const(_)));
    let probes = probes();
    let runs: Vec<Vec<u32>> = probes.iter().map(|probe| graph.evaluate(&roots, &mut ProbeInputs { probe, streams, uniform })).collect();
    // The clip-space position on each probe, if the shader writes one.
    let clips: Option<Vec<[f32; 4]>> = (roots.len() == count + 4)
        .then(|| runs.iter().map(|run| [0, 1, 2, 3].map(|i| f32::from_bits(run[count + i]))).collect());
    let mut layout = VertexLayout::default();
    let mut k = 0;
    for (location, scalars) in located {
        let mut components = Vec::new();
        let mut assumed = Vec::new();
        for &root in scalars {
            let values: Vec<f32> = runs
                .iter()
                .map(|run| match graph.node(root).kind {
                    Kind::F => f32::from_bits(run[k]),
                    // An integer is its signed value, as the tidy pass reads
                    // it (`integer_op`); a boolean is 0 or 1.
                    _ => run[k] as i32 as f32,
                })
                .collect();
            k += 1;
            if Some(root) == clip_w {
                components.push(Component::ViewDepth);
                assumed.push(assumptions(graph, root, streams));
                continue;
            }
            // A value read from a texture (the last probe): the probe's
            // texture gives no name of it.
            let mut read = if textured.is_empty() { Vec::new() } else { vertex_textures(graph, root) };
            read.retain(|image| textured.contains(image));
            if !read.is_empty() {
                components.push(Component::VertexTexture(read));
                assumed.push(Vec::new());
                continue;
            }
            let leaves: Vec<&str> = graph.live(&[root]).into_iter().filter_map(|n| leaf_name(graph, n)).collect();
            let derived = || {
                let mut from: Vec<String> = leaves
                    .iter()
                    .map(|leaf| stream_of(streams, leaf).map_or(*leaf, |(name, ..)| name).to_owned())
                    .collect();
                from.sort();
                from.dedup();
                Component::Derived(from)
            };
            if leaves.iter().any(|leaf| stream_of(streams, leaf).is_some_and(|(_, stream, _)| stream == Stream::VertexNumber)) {
                components.push(derived());
                assumed.push(Vec::new());
                continue;
            }
            let product = uniform_product(graph, root, streams);
            if let Some((factor, leaves, None)) = &product {
                components.push(Component::Uniforms { factor: *factor, leaves: leaves.clone() });
                assumed.push(Vec::new());
                continue;
            }
            let reads_uniform = leaves.iter().any(|leaf| stream_of(streams, leaf).is_none());
            let scaled = product.and_then(|(factor, leaves, mesh)| {
                let (attribute, component) = mesh?;
                Some(Component::ScaledMesh { attribute, component, factor, leaves })
            });
            // A mesh value times uniforms only if the probe gives it no name:
            // a mesh value times a uniform named `...Scale` (1 on the probe)
            // stays that mesh value, as before. One exception: a value that is
            // the same on all probes and reads a uniform is that product if it
            // has the form, as the probe gives a uniform a value that is not
            // the material's (`COLOR.w * MatDifColor.w * opacity` would be 0).
            // Else it stays a constant (the Illum and LayerBlend_V2 vertex
            // shaders write constants that read uniforms).
            let named = match name(&values, &probes, clips.as_deref()) {
                Some(Component::Constant(_)) if reads_uniform && scaled.is_some() => None,
                other => other,
            };
            // A function of the view angle can be the same on all probes and
            // still change past the angle of each of them (a step).
            let facing = match named {
                None | Some(Component::Constant(_)) if scaled.is_none() => facing::facing(graph, root, streams, &probes, uniform),
                _ => None,
            };
            let named = named.filter(|_| facing.is_none());
            // Only a name from the probe values assumes the probe's uniforms.
            assumed.push(if named.is_some() || facing.is_some() { assumptions(graph, root, streams) } else { Vec::new() });
            // An exact affine proof takes precedence over tolerant numeric
            // names: a small authored scale must not become identity UV.
            let affine = affine::uv_affine(graph, root, streams, uniform, cell).and_then(|a| {
                if !a.cells.is_empty() { return Some(Component::UvAffineCells(a)) }
                let c = a.base;
                let identity = c[4] == 0.0 && c[..4].iter().filter(|v| **v == 1.0).count() == 1
                    && c[..4].iter().all(|v| *v == 0.0 || *v == 1.0);
                (!identity).then_some(Component::UvAffine(c))
            });
            components.push(affine.or(named).or(scaled).or(facing.map(Component::Facing)).unwrap_or_else(derived));
        }
        layout.outputs.insert(location, components);
        layout.assumed.insert(location, assumed);
    }
    layout
}

/// The textures (variable names, sorted) that the value at `root` reads: a
/// sample or fetch, a size query (`size(<image>).<c>`), or a gather
/// (`gather(<image>).<c>`, [`translate_vertex_textures`]).
fn vertex_textures(graph: &Graph, root: NodeId) -> Vec<String> {
    let mut names: Vec<String> = graph
        .live(&[root])
        .into_iter()
        .filter_map(|n| match &graph.node(n).op {
            Op::Tex(read) => Some(read.image.clone()),
            Op::Leaf(name) => crate::module::image_of_name(name).map(str::to_owned),
            _ => None,
        })
        .collect();
    names.sort();
    names.dedup();
    names
}

/// The uniforms that the value at `root` reads, each with the value that
/// the probe gives it, in the order of the graph.
fn assumptions(graph: &Graph, root: NodeId, streams: &[(String, Stream)]) -> Vec<Assumption> {
    let mut out: Vec<Assumption> = Vec::new();
    for n in graph.live(&[root]) {
        let (leaf, kind) = match &graph.node(n).op {
            Op::Leaf(name) => (name, graph.node(n).kind),
            // The probe reads the word of a packed field as an integer.
            Op::Field { leaf, .. } => (leaf, Kind::I),
            _ => continue,
        };
        if stream_of(streams, leaf).is_some() || kind == Kind::Tex {
            continue;
        }
        let assumption = Assumption { leaf: leaf.clone(), kind, bits: probe_uniform(kind, leaf) };
        if !out.contains(&assumption) {
            out.push(assumption);
        }
    }
    out
}

/// The leaf name of scalar `i` of a pixel input with `count` scalars.
pub fn input_leaf(name: &str, count: usize, i: usize) -> String {
    if count == 1 { name.to_owned() } else { format!("{name}.{}", ["x", "y", "z", "w"][i]) }
}

/// What the binding of each input scalar of `pixel` assumes (leaf name as
/// in [`bind`]): the assumptions of that scalar in all `layouts`. All of
/// them, not only those of the layout that [`bind`] takes: each of these
/// vertex shaders can draw the material. A scalar that assumes nothing is
/// not in the map.
pub fn assumed(pixel: &Module, layouts: &[&VertexLayout]) -> Result<BTreeMap<String, Vec<Assumption>>, String> {
    let mut out: BTreeMap<String, Vec<Assumption>> = BTreeMap::new();
    for (location, name, count) in pixel_inputs(pixel).map_err(|e| e.to_string())? {
        for layout in layouts {
            let Some(scalars) = layout.assumed.get(&location) else { continue };
            for (i, assumptions) in scalars.iter().take(count).enumerate() {
                for a in assumptions {
                    let known = out.entry(input_leaf(&name, count, i)).or_default();
                    if !known.contains(a) {
                        known.push(a.clone());
                    }
                }
            }
        }
    }
    Ok(out)
}

/// The instance value that a derived value made `from` these leaves is: the
/// one value of `vertex_instance` (member of the instance in the vertex
/// shader, to the name of the instance value) that its leaves name. Nothing
/// if it reads no member, or members of two values.
pub fn instance_value<'a>(from: &[String], vertex_instance: &'a BTreeMap<String, String>) -> Option<&'a String> {
    let mut names = from.iter().filter_map(|leaf| vertex_instance.get(leaf));
    let name = names.next()?;
    names.all(|other| other == name).then_some(name)
}

/// The located inputs of a pixel shader: (location, name, number of scalars).
pub fn pixel_inputs(module: &Module) -> Result<Vec<(u32, String, usize)>, Error> {
    let mut inputs = Vec::new();
    for (&id, var) in &module.vars {
        if let (StorageClass::Input, Some(location)) = (var.class, module.location(id)) {
            inputs.push((location, module.var_name(id), module.flat_len(var.pointee)?));
        }
    }
    inputs.sort();
    Ok(inputs)
}

/// The error of [`bind`] when no vertex shader links to the pixel shader.
pub const NO_VERTEX_SHADER: &str = "no vertex shader of a static mesh links to the pixel shader";

/// What each input scalar of `pixel` is: leaf name (`<input>.<component>`,
/// or `<input>` for a scalar input) to the component. `layouts` are the
/// vertex shaders of a static mesh that link to the pixel shader.
///
/// The vertex shaders must agree. Two derived values are equal here if they
/// are the same instance value, or both no instance value
/// ([`instance_value`] with `vertex_instance`, the table's members of the
/// instance): a variant of the shader for a deformed mesh changes how a
/// derived value is made, not what a mesh value is. A derived value that is
/// an instance value in one shader and not in another has two sources, and
/// the majority does not decide (WOR-640 review). Two products of uniforms
/// are equal only if they have the same factor and leaves. The result is that
/// of the layout that the most vertex shaders have. A function of the view
/// angle ([`Component::Facing`]) or a calculation of the object
/// ([`Component::OfObject`]) is a derived value here, and stays what it is
/// only if all vertex shaders have the same one.
pub fn bind(
    pixel: &Module,
    layouts: &[&VertexLayout],
    vertex_instance: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, Component>, String> {
    let inputs = pixel_inputs(pixel).map_err(|e| e.to_string())?;
    if layouts.is_empty() {
        return Err(NO_VERTEX_SHADER.to_owned());
    }
    let mut groups: Vec<(Vec<&Component>, usize)> = Vec::new();
    for layout in layouts {
        let mut signature = Vec::new();
        for (location, _, count) in &inputs {
            let components = layout.outputs.get(location).filter(|c| c.len() >= *count);
            let components = components.ok_or_else(|| format!("a vertex shader has no output for location {location}"))?;
            signature.extend(&components[..*count]);
        }
        match groups.iter_mut().find(|(known, _)| *known == signature) {
            Some((_, n)) => *n += 1,
            None => groups.push((signature, 1)),
        }
    }
    // `Uniforms` and `ScaledMesh` are not in the exception: a product agrees
    // only with itself.
    let derived = |c: &Component| match c {
        Component::Derived(from) => Some(instance_value(from, vertex_instance)),
        Component::Facing(_) | Component::OfObject(_) => Some(None),
        _ => None,
    };
    let same = |a: &Component, b: &Component| match (derived(a), derived(b)) {
        (Some(a), Some(b)) => a == b,
        _ => a == b,
    };
    let leaves: Vec<String> =
        inputs.iter().flat_map(|(_, name, count)| (0..*count).map(move |i| input_leaf(name, *count, i))).collect();
    let (first, _) = &groups[0];
    for (other, _) in &groups[1..] {
        if let Some(i) = first.iter().zip(other).position(|(a, b)| !same(a, b)) {
            return Err(format!(
                "the {} vertex shaders of a static mesh do not agree on the pixel inputs: {} is {:?} or {:?}",
                layouts.len(),
                leaves[i],
                first[i],
                other[i]
            ));
        }
    }
    // The first of the largest groups, so the result does not depend on a tie.
    let mut best = 0;
    for (i, (_, n)) in groups.iter().enumerate() {
        if *n > groups[best].1 {
            best = i;
        }
    }
    let agreed = |i: usize, component: &Component| {
        let agrees = |other: &Component| match (component, other) {
            (Component::Facing(a), Component::Facing(b)) => b.agrees(a),
            (Component::OfObject(a), Component::OfObject(b)) => b.agrees(a),
            _ => false,
        };
        if !matches!(component, Component::Facing(_) | Component::OfObject(_)) {
            return component.clone();
        }
        let other = groups.iter().map(|(g, _)| g[i]).find(|c| !agrees(c));
        match other {
            None => component.clone(),
            Some(Component::Derived(from)) => Component::Derived(from.clone()),
            Some(other) => Component::Derived(vec![format!("{other:?}")]),
        }
    };
    Ok(leaves.into_iter().zip(&groups[best].0).enumerate().map(|(i, (leaf, c))| (leaf, agreed(i, c))).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_probe_distances_are_different_and_equal_to_no_other_probe_value() {
        let probes = probes();
        let lengths: Vec<f32> = probes.iter().map(|p| length(p.position)).collect();
        for (i, a) in lengths.iter().enumerate() {
            for b in &lengths[i + 1..] {
                assert!((a - b).abs() >= TOLERANCE, "two probes have the same distance: {lengths:?}");
            }
        }
        // Only one probe value is equal to the distances on all probes.
        assert_eq!(name(&lengths, &probes, None), Some(Component::ViewDistance));
    }

    /// A vertex input whose stream no mesh file has (UIPlane `AACOORDS`, the
    /// rigid-skin bone `RIGIDSKIN`) reads 0 in every component, as the
    /// engine's unbound stream, but only in the fallback probe (WOR-1239). A
    /// normal or skinning stream that a mesh file has is never one.
    #[test]
    fn a_stream_that_no_mesh_file_has_reads_zero_only_in_the_fallback() {
        assert!(Stream::of("AACOORDS", false).is_none());
        assert!(Stream::of("RIGIDSKIN", false).is_none());
        assert!(Stream::of("AACOORDS", true) == Some(Stream::Absent));
        assert!(Stream::of("RIGIDSKIN", true) == Some(Stream::Absent));
        for semantic in ["BLENDWEIGHT", "BLENDINDICES"] {
            assert!(Stream::of(semantic, true).is_none(), "{semantic}");
        }
        // The normal stream is the mesh normal (WOR-1135), never absent.
        assert!(Stream::of("NORMAL", true) == Some(Stream::Normal));
        let probes = probes();
        let streams = vec![("in.var.AACOORDS".to_owned(), Stream::Absent)];
        let mut inputs = ProbeInputs { probe: &probes[0], streams: &streams, uniform: &|_, _| None };
        for c in ["x", "y", "z", "w"] {
            assert_eq!(inputs.leaf(Kind::F, &format!("in.var.AACOORDS.{c}")), 0.0f32.to_bits(), "{c}");
        }
    }

    /// Bone 0 of rigid skinning is not moved: rotation (0, 0, 0, 1),
    /// translation 0. The matrix-diagonal rule must not make `[0].x` 1.
    #[test]
    fn the_rigid_skin_bone_of_the_probe_is_the_identity() {
        let leaf = |row: usize, c: &str| format!("CB_RigidSkinQuat_Cur.g_RigidSkinQuat_Cur[*][{row}].{c}");
        for (row, c, want) in [(0, "x", 0.0f32), (0, "y", 0.0), (0, "z", 0.0), (0, "w", 1.0), (1, "x", 0.0), (1, "y", 0.0), (1, "w", 0.0)] {
            assert_eq!(probe_uniform(Kind::F, &leaf(row, c)), want.to_bits(), "[{row}].{c}");
        }
        assert_eq!(probe_uniform(Kind::F, "CB_RigidSkinQuat_Prev.g_RigidSkinQuat_Prev[*][0].w"), 1.0f32.to_bits());
    }

    fn unhalf(h: u32) -> f32 {
        let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
        let (exponent, mantissa) = ((h >> 10) & 0x1F, (h & 0x3FF) as f32);
        sign * match exponent {
            0 => mantissa * 2f32.powi(-24),
            e => (1.0 + mantissa / 1024.0) * 2f32.powi(e as i32 - 15),
        }
    }

    #[test]
    fn half_rounds_to_nearest_even() {
        assert_eq!(half(1.0), 0x3C00);
        assert_eq!(half(-0.5), 0xB800);
        assert_eq!(half(0.0), 0);
        // 1 + 2^-11 is half-way between two halves: to the even one.
        assert_eq!(half(1.0 + 2f32.powi(-11)), 0x3C00);
        assert_eq!(half(1.0 + 3.0 * 2f32.powi(-11)), 0x3C02);
        // Subnormal: 2^-20 is 16 steps of 2^-24.
        assert_eq!(half(2f32.powi(-20)), 16);
    }

    /// `UnpackHalf4` and `QTangentToTangentFrame` of `CIGMathLib`, as the
    /// vertex shader decodes the compute-skinned tangent frame.
    #[test]
    fn the_packed_qtangent_decodes_to_the_probe_frame() {
        for p in probes() {
            let [a, b] = pack_qtangent(&p);
            let q = [unhalf(a >> 16), unhalf(a & 0xFFFF), unhalf(b >> 16), unhalf(b & 0xFFFF)];
            let [x, y, z, w] = q;
            let reflection = if w < 0.0 { -1.0 } else { 1.0 };
            let tangent = [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y + w * z), 2.0 * (x * z - w * y)];
            let bitangent = [2.0 * (x * y - w * z), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z + w * x)];
            assert_eq!(reflection, p.sign);
            for i in 0..3 {
                assert!((tangent[i] - p.tangent[i]).abs() < TOLERANCE, "{tangent:?} {:?}", p.tangent);
                assert!((bitangent[i] - p.bitangent[i]).abs() < TOLERANCE, "{bitangent:?} {:?}", p.bitangent);
            }
        }
    }
}

#[cfg(test)]
#[path = "vertex_affine_tests.rs"]
mod affine_tests;
