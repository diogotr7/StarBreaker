//! The shared missing-data graph: which refusals are data that the game
//! really does not have ([`MissingCause::of`]).
//!
//! A material whose graph needs such data gets the sidecar field
//! [`SIDECAR_FIELD`] (`{"cause": <id>, "reason": <refusal>}`) in place of a graph, and its material
//! has the one shared group `SB_MissingData` with visibly synthetic values. The export report and
//! the census count these materials apart from refusals. Every other refusal stays a refusal. The
//! causes are registered in `docs/retirement/missing-data-register.md`; a cause is listed only
//! after the material, its layers, the DataCore record and the engine default (shader cache,
//! Data.p4k) have no value. [`runtime_loop`] names a loop over a value that the engine sets at run
//! time. [`with_undefined_math`] names a failed proof whose math is undefined with the material's
//! values ([`undefined_math`]).

use std::collections::BTreeMap;

use starbreaker_shadergraph::graph::{Graph, Kind, NodeId, Op, ScalarOp};

/// The field of a submaterial record for a material with missing data.
pub const SIDECAR_FIELD: &str = "missing_data";

/// The field of a `shader_graph` record whose graph is right only for an
/// object that no UI draws into. An object with a UI binding has missing
/// data, with this record in place of the graph (WOR-2761).
pub const UI_SIDECAR_FIELD: &str = "ui_image_missing_data";

/// Why a material uses the shared missing-data graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MissingCause {
    /// A texture file that the material (or the engine default of its slot)
    /// names is not in the game data.
    TextureFile,
    /// A layer file that the material names is not in the game data.
    LayerFile,
    /// The shader reads a layer that the material does not have, a layer
    /// entry with no file, or a layer whose file has a shader without a layer
    /// parameter that the shader reads (one missing is enough; an Illum or
    /// MeshDecal file as a layer, WOR-1114).
    Layer,
    /// The vertex stage computes a value of the material for each vertex
    /// (from the view, the mesh, or a texture that the vertex shader reads),
    /// or a geometry stage for each triangle, and the graph has no per-vertex
    /// input for it. Not absent game data; kept here until a per-vertex input exists
    /// (decision on WOR-1107).
    PerVertexValue,
    /// The engine gives the value a random number at run time (a TexMod
    /// jitter: a new `cry_random` offset each period). No game data and no
    /// expression of the time gives it.
    RandomValue,
    /// A screen with an emissive image (see `Table::screen_emission`) has no
    /// emission with the values of the material: the engine sets the value
    /// that would light it at run time from the state of the entity (the
    /// glow of the instance), and the game data has none. Also the fourth
    /// component of a view value, which the engine sets for each frame and
    /// the graph has no input for (a value that a whole picture fixes is a
    /// `view_constants` rule of the table: `g_RenderOffsetAndScale`,
    /// WOR-3875), and a
    /// texture that the engine binds from the scene at run time (the
    /// picture behind a lens, `runtime_textures` of the table; a slot
    /// whose source is a virtual input, `$OceanNormalMap`), and a value of the
    /// world that the engine sets at run time (`runtime_values` of the
    /// table: the season of Vegetation, WOR-1130).
    RuntimeValue,
    /// An empty texture slot names an engine slot that only Star Engine has
    /// (`$Custom5`), and no source gives its default texture: the public
    /// engine rule has none and the game data does not hold the rule
    /// (decision WOR-1191).
    EngineSlot,
    /// The shader cache has no compiled pixel shader of the pass for the
    /// flags of the material (`select::no_entry_reason`): no engine flag
    /// rule gives other flags, so the game data does not have the shader.
    /// No nearest shader takes its place (decision WOR-1197).
    ShaderVariant,
    /// With the values of the material the shader's math is not defined: it
    /// divides by 0 or gets a value that is not a finite number (Illum
    /// `AnimGlowNumFrames = 0` in the engine's flipbook `GetAnimGlowColour`).
    /// The GPU result is undefined, so the game has no value either. No clamp
    /// (decision WOR-1197).
    UndefinedValue,
}

/// The words of a refusal whose shader's math is undefined with the
/// material's values ([`with_undefined_math`]).
pub(crate) const UNDEFINED_VALUE: &str = "undefined value: ";

/// The reason of a texture that the engine binds at run time (a key of
/// `runtime_textures` of the table), after the texture name.
pub(crate) const RUNTIME_TEXTURE: &str = "(the engine binds it at run time: ";

/// The start of the reason of a value that the engine sets at run time (a key
/// of `runtime_values` of the table), before the leaf name.
pub(crate) const RUNTIME_VALUE: &str = "a value that the engine sets at run time: ";

/// The start of the leaf name of a stage input (DXC names a stage input
/// variable `in.var.<semantic>`): a value of each vertex in a vertex stage.
const STAGE_INPUT: &str = "in.var.";

/// The reason of a texture whose slot names a virtual input (`textures.rs`).
pub(crate) const VIRTUAL_INPUT: &str = "(the slot has the virtual input $";

/// What in the part of `graph` below `roots` the GPU leaves undefined, if
/// anything: a float division or remainder by a constant 0, or a float
/// constant that is not finite (`1 / sqrt(0)` folds to an infinity). An
/// integer division by 0 is not counted.
pub(crate) fn undefined_math(graph: &Graph, roots: &[NodeId]) -> Option<String> {
    graph.live(roots).into_iter().find_map(|n| {
        let node = graph.node(n);
        // `Div` and `FRem` are float ops: compare the value, so that -0.0 is
        // a zero divisor too (WOR-1199 review).
        let zero_divisor = |d: NodeId| graph.const_bits(d).is_some_and(|b| f32::from_bits(b) == 0.0);
        match &node.op {
            Op::Const(bits) if node.kind == Kind::F && !f32::from_bits(*bits).is_finite() => {
                Some(format!("gets a value that is not a finite number ({})", f32::from_bits(*bits)))
            }
            Op::Scalar(ScalarOp::Div | ScalarOp::FRem) if zero_divisor(node.args[1]) => {
                Some("divides by 0".to_owned())
            }
            _ => None,
        }
    })
}

/// The refusal `why` of a graph that did not give the shader's numbers, with
/// the cause [`MissingCause::UndefinedValue`] when its math is undefined with
/// the material's values ([`undefined_math`]). Else `why` as it is: only a
/// refusal that happens anyway is named this cause.
pub(crate) fn with_undefined_math(graph: &Graph, roots: &[NodeId], why: String) -> String {
    match undefined_math(graph, roots) {
        Some(what) => {
            format!("{UNDEFINED_VALUE}with the values of the material the shader {what}, which the GPU does not define ({why})")
        }
        None => why,
    }
}

/// The refusal of a translation that stopped at a loop whose trip count
/// reads a value that the engine sets at run time (a key of `runtime`, the
/// table's `runtime_values`), as a [`RUNTIME_VALUE`] reason: the graph needs
/// that value and no data has it (WOR-1135: SDFImpactGlow loops over the
/// particle emitter's SDF fields, `PerEmitterConstBuffer.g_sdfNodeCount`).
/// Nothing for another refusal.
pub(crate) fn runtime_loop(reason: &str, runtime: &BTreeMap<String, String>) -> Option<String> {
    let leaves = starbreaker_shadergraph::translate::loop_trip_leaves(reason)?;
    let (leaf, why) = leaves.into_iter().find_map(|leaf| runtime.get_key_value(leaf))?;
    Some(format!("{RUNTIME_VALUE}{leaf} ({why})"))
}

/// A [`super::select::VERTEX_BUFFER`] refusal whose buffers the table lists
/// as filled by the engine at run time (`runtime_buffers`, the table's
/// reasons follow), as a per-vertex value
/// ([`super::select::VERTEX_TEXTURE`]): the vertex shaders compute a value
/// for each vertex from run-time state (WOR-1135: Lightning
/// `ScatteringQueryResults`). Nothing when a buffer is not listed: that one
/// may be data the export could fill, so it stays a refusal (WOR-1293).
pub(crate) fn runtime_buffer(reason: &str, runtime: &BTreeMap<String, String>) -> Option<String> {
    use super::select::{VERTEX_BUFFER, VERTEX_TEXTURE};
    let (before, rest) = reason.split_once(VERTEX_BUFFER)?;
    let (names, after) = rest.split_once(')')?;
    let whys = names.split(", ").map(|name| runtime.get(name).map(|why| format!("{name}: {why}"))).collect::<Option<Vec<_>>>()?;
    Some(format!("{before}{VERTEX_TEXTURE}{}){after}", whys.join("; ")))
}

impl MissingCause {
    /// Every cause, in register order.
    pub const ALL: [Self; 9] = [
        Self::TextureFile,
        Self::LayerFile,
        Self::Layer,
        Self::PerVertexValue,
        Self::RandomValue,
        Self::RuntimeValue,
        Self::EngineSlot,
        Self::ShaderVariant,
        Self::UndefinedValue,
    ];

    /// The id in the sidecar, the report and the register.
    pub fn id(self) -> &'static str {
        match self {
            Self::TextureFile => "texture_file",
            Self::LayerFile => "layer_file",
            Self::Layer => "layer",
            Self::PerVertexValue => "per_vertex_value",
            Self::RandomValue => "random_value",
            Self::RuntimeValue => "runtime_value",
            Self::EngineSlot => "engine_slot",
            Self::ShaderVariant => "shader_variant",
            Self::UndefinedValue => "undefined_value",
        }
    }

    /// The cause of a refusal `reason`, if the refusal is missing data. The
    /// phrases are those that the export writes (`mod.rs`, `values.rs`,
    /// `binding.rs`).
    pub fn of(reason: &str) -> Option<Self> {
        if reason.contains("(the layer file ") && reason.ends_with(" is not in the game data)") {
            return Some(Self::LayerFile);
        }
        let no_layer = reason.contains("(the material has no layer ")
            || (reason.contains("(the layer ") && reason.ends_with(" has no file)"))
            // `values::layer_reason`: the layer file has a shader without a
            // layer parameter that the word reads (WOR-1114).
            || (reason.contains("(the shader ") && reason.contains(" of the layer material ") && reason.contains(" has no parameter "));
        if no_layer {
            return Some(Self::Layer);
        }
        // A texture that the engine binds at run time names the table's
        // reason, whose words are free: test it before the texture-file
        // words below, so that a reason that ends like them is not misfiled.
        let runtime_texture = reason.starts_with("texture without a file: ")
            && (reason.contains(RUNTIME_TEXTURE) || reason.contains(VIRTUAL_INPUT));
        if runtime_texture {
            return Some(Self::RuntimeValue);
        }
        // `values::layer_reason`: a layer word reads the average of a texture
        // of the layer material that the game data does not have (WOR-2703).
        let texture = reason.starts_with("texture without a file: ")
            || reason.contains("input without a value: size(")
            || reason.contains("(the layer texture ");
        if (texture && reason.ends_with(" is not in the game data)"))
            || reason.contains("engine texture that is not in the game data: ")
        {
            return Some(Self::TextureFile);
        }
        // `screen_emission` in `mod.rs`. A view value (`view_prefixes` of the
        // table) is set by the engine for each frame; the graph has an input
        // for its first three components only (WOR-1112).
        // A slot whose source is a virtual input (a `$` name, `textures.rs`)
        // that no rule of the table reads: the engine binds that texture at
        // run time, it is never a file (WOR-1115: GlassPBR `$OceanNormalMap`).
        if reason.starts_with("no emission with the values of the material: ")
            || reason.contains("fourth component of a view value: ")
            || reason.starts_with(RUNTIME_VALUE)
        {
            return Some(Self::RuntimeValue);
        }
        // `empty_slots` in `mod.rs`.
        if reason.contains("the public engine rule has no default for the engine slot $") {
            return Some(Self::EngineSlot);
        }
        if reason.contains(" moves by a random offset: ") {
            return Some(Self::RandomValue);
        }
        // The vertex stage derives the value from mesh and view inputs for
        // each vertex. Not wind: the table keeps its parameters at rest
        // (`still_uniforms`, WOR-4054). Not the water: its surface reads 0
        // (`still_textures`, WOR-4424). Not a function of the view angle
        // alone, as the alpha cut-off with `OpacityViewFalloff`: the graph
        // computes it (`Component::Facing`, WOR-4065).
        if reason.starts_with("the vertex stage binds the pixel input ") && reason.ends_with("which has no binding") {
            return Some(Self::PerVertexValue);
        }
        // The vertex shaders read a texture for each vertex (WOR-1112: the
        // planet's ground colour of `%TERRAIN_BLENDING`, run-time state), and
        // the table has no object value for it (Illum has, WOR-4759).
        if reason.contains(super::select::VERTEX_TEXTURE) {
            return Some(Self::PerVertexValue);
        }
        // The vertex shaders read a vertex stream that no mesh file has
        // (WOR-1123: UIPlane `%ANTI_ALIASED_BORDERS` reads `AACOORDS`, the
        // distances to the edges by which the pixel shader fades the alpha).
        if reason.contains(super::select::VERTEX_STREAM) {
            return Some(Self::PerVertexValue);
        }
        // A geometry shader feeds the pixel shader (WOR-1122: UIMesh
        // `%OPAQUE_WIREFRAME` / `%VERT_DOTS`, `UIMeshGS` writes the three
        // corners of each triangle; the wireframe is drawn in screen space
        // from them with the frame's view matrix and render size).
        if reason.starts_with(super::select::GEOMETRY_STAGE) {
            return Some(Self::PerVertexValue);
        }
        // A vertex or domain shader whose loop runs a trip count that depends
        // on its stage inputs: a different count for each vertex (WOR-1133:
        // Shield `ShieldDS`, the impact wave while its radius from the time
        // passes the vertex's UV distance). The leaves follow the words.
        if reason.starts_with(super::select::VERTEX_STAGE) {
            let loop_inputs = starbreaker_shadergraph::translate::loop_trip_leaves(reason);
            if loop_inputs.is_some_and(|leaves| leaves.iter().any(|leaf| leaf.starts_with(STAGE_INPUT))) {
                return Some(Self::PerVertexValue);
            }
        }
        // `select::no_entry_reason`: no compiled pixel shader of the pass
        // has the flags (WOR-1199). "The shader cache has no X" alone (the
        // family has no such entry) stays a refusal.
        if reason.starts_with(super::select::NO_ENTRY) && reason.contains(super::select::FOR_THE_FLAGS) {
            return Some(Self::ShaderVariant);
        }
        // `with_undefined_math` (WOR-1199).
        if reason.starts_with(UNDEFINED_VALUE) {
            return Some(Self::UndefinedValue);
        }
        None
    }

    /// The sidecar record of a material with this cause.
    pub fn record(self, reason: &str) -> serde_json::Value {
        serde_json::json!({ "cause": self.id(), "reason": reason })
    }
}
