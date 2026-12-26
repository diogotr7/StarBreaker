//! The shared missing-data graph: which refusal reasons are missing data
//! (`MissingCause::of`), and that such a material gets the sidecar field and
//! is counted apart in the report. Reasons are in the form the export writes;
//! paths and names are synthetic.

use super::missing_data::{MissingCause, SIDECAR_FIELD};
use super::record::{IndexEntry, request_hash};
use super::tests::{HULL, game_and_root, hull, mtl};

#[test]
fn refusals_for_data_that_the_game_does_not_have_name_their_cause() {
    let vertex_texture = format!(
        "{}: {}PlanetGlobalSampler, PlanetNearColorGlossLUT)",
        starbreaker_shadergraph::vertex::NO_VERTEX_SHADER,
        super::select::VERTEX_TEXTURE
    );
    let cases = [
        ("texture without a file: diffuseMap (textures/x_diff.tif is not in the game data)", MissingCause::TextureFile),
        (
            "not supported: input without a value: size(heightMapTexture).x (textures/x_displ.tif is not in the game data)",
            MissingCause::TextureFile,
        ),
        ("engine texture that is not in the game data: Engine/x.dds", MissingCause::TextureFile),
        (
            "not supported: input without a value: PER_MATERIAL.Primary.Padding_TintIdx (the layer file layers/x.mtl is not in the game data)",
            MissingCause::LayerFile,
        ),
        (
            "not supported: input without a value: PER_MATERIAL.Wear.Padding_TintIdx (the material has no layer Wear)",
            MissingCause::Layer,
        ),
        (
            "not supported: input without a value: CustomMaterialData.g_layerBlendData[*].layerDefinition[2].Padding_TintIdx (the material has no layer BaseLayer3)",
            MissingCause::Layer,
        ),
        ("not supported: input without a value: PER_MATERIAL.Primary.X (the layer Primary has no file)", MissingCause::Layer),
        // WOR-2703: a layer word reads the average of a texture that the game data does not have.
        (
            "not supported: input without a value: PER_MATERIAL.Secondary.SpecRGB_DetailBump (the layer texture textures/x_spec.tif of the layer material layers/x.mtl is not in the game data)",
            MissingCause::TextureFile,
        ),
        // WOR-1114: the layer file has another shader, which has no layer parameters.
        (
            "not supported: input without a value: PER_MATERIAL.Primary.Padding_TintIdx (the shader Illum of the layer material layers/x.mtl has no parameter TintMode)",
            MissingCause::Layer,
        ),
        (
            "the vertex stage binds the pixel input in.var.TEXCOORD1 for PER_MATERIAL.A = 0; the material has 0.3, and with the material's values it is Derived([\"in.var.POSITION\"]), which has no binding",
            MissingCause::PerVertexValue,
        ),
        // Wind: the vertex stage bends each vertex with the time and the
        // runtime wind of the world; still a value for each vertex.
        (
            "the vertex stage binds the pixel input in.var.TEXCOORD1 for PER_MATERIAL.W = 0; the material has 1, and with the material's values it is Derived([\"CB_PER_VIEW_COMMON.g_Time.x\", \"CB_PER_VIEW_COMMON.g_WindParams[0].x\", \"in.var.POSITION\"]), which has no binding",
            MissingCause::PerVertexValue,
        ),
        (
            "the vertex stage binds the pixel input in.var.TEXCOORD0.x for PER_MATERIAL.MatDiffuseTCMatrix[3].w: the texture matrix of TexSlot1 moves by a random offset: TexMod_UOscillatorType 3 (jitter), which the engine picks with cry_random each period (SEfResTexture::UpdateWithModifier)",
            MissingCause::RandomValue,
        ),
        // WOR-1115: the pixel stage reads the matrix itself (GlassPBR
        // `MatDecalOverlayTCMatrix`).
        (
            "not supported: input without a value: PER_MATERIAL.MatDecalOverlayTCMatrix[0].x: the texture matrix of TexSlot9 moves by a random offset: TexMod_UOscillatorType 3 (jitter), which the engine picks with cry_random each period (SEfResTexture::UpdateWithModifier)",
            MissingCause::RandomValue,
        ),
        (
            "texture without a file: normalTexture (the slot has the virtual input $OceanNormalMap)",
            MissingCause::RuntimeValue,
        ),
        (
            "no emission with the values of the material: the surface is a screen. The game sets the glow of the instance at run time (nonMassInstData.glowRG and glowB, from the state of the entity); the game data has no value for it, so the record has 0.",
            MissingCause::RuntimeValue,
        ),
        // WOR-1112: a view value that the engine sets for each frame. Illum
        // has a rule for this one since WOR-3875; a table without one refuses.
        (
            "not supported: fourth component of a view value: CB_PER_VIEW_COMMON.g_RenderOffsetAndScale.w",
            MissingCause::RuntimeValue,
        ),
        // WOR-1114: a texture that the engine binds from the scene at run
        // time (`runtime_textures` of the table).
        (
            "texture without a file: ProbeX (the engine binds it at run time: a synthetic probe)",
            MissingCause::RuntimeValue,
        ),
        // WOR-1293: the table's reason is free text; one that ends like a
        // missing file is still a run-time texture.
        (
            "texture without a file: ProbeY (the engine binds it at run time: its file is not in the game data)",
            MissingCause::RuntimeValue,
        ),
        // WOR-1130: a value of the world that the engine sets at run time
        // (`runtime_values` of the table).
        (
            "a value that the engine sets at run time: VIEW.synthetic.y (a synthetic world state)",
            MissingCause::RuntimeValue,
        ),
        // WOR-1112: the vertex shaders read the planet's textures for each
        // vertex (`%TERRAIN_BLENDING`).
        (
            vertex_texture.as_str(),
            MissingCause::PerVertexValue,
        ),
        // WOR-1122: a geometry shader writes values for each triangle
        // (UIMesh `%OPAQUE_WIREFRAME`, `UIMeshGS`).
        (
            "the geometry shader computes pixel inputs for each triangle (UIMeshGS), which the graph has no input for",
            MissingCause::PerVertexValue,
        ),
        // WOR-1191: an empty slot of an engine slot that only Star Engine has.
        (
            "texture without a file: AnimGlowPulseTexture (the slot is empty, and the public engine rule has no default for the engine slot $Custom5)",
            MissingCause::EngineSlot,
        ),
        // WOR-1199: the cache has no compiled pixel shader of the pass for
        // the flags (`select::no_entry_reason`, both forms).
        (
            "the shader cache has no IlluminationPS with the flags of the material (with these flags the cache has only: CustomRenderPassPS, ShadowGenPS)",
            MissingCause::ShaderVariant,
        ),
        (
            "the shader cache has no IlluminationPS with the flags of the material (the nearest lacks %WIND_BENDING_MAIN; it adds nothing)",
            MissingCause::ShaderVariant,
        ),
        // WOR-1199: the shader's math has no value with the material's values.
        (
            "undefined value: with the values of the material the shader divides by 0, which the GPU does not define (the tidy graph has only 0 valid proof trials of 40 (400 set aside))",
            MissingCause::UndefinedValue,
        ),
    ];
    for (reason, cause) in cases {
        assert_eq!(MissingCause::of(reason), Some(cause), "{reason}");
    }
}

/// WOR-1133: a vertex or domain shader with a loop whose trip count depends on
/// its stage inputs runs a different number of iterations for each vertex
/// (Shield `ShieldDS`: the impact wave, while its radius from the time passes
/// the vertex's UV distance). A loop of a vertex stage that reads only
/// material values, or one of a pixel stage, stays a refusal.
#[test]
fn a_vertex_stage_loop_over_its_stage_inputs_is_a_per_vertex_value() {
    use starbreaker_shadergraph::translate::LOOP_TRIP_INPUTS;
    let stage = "vertex shader VS with domain shader DS: not supported: ";
    let per_vertex = format!("{stage}{LOOP_TRIP_INPUTS}PER_MATERIAL.ImpactPointU, builtin.13.x, in.var.TEXCOORD4[0].x)");
    assert_eq!(MissingCause::of(&per_vertex), Some(MissingCause::PerVertexValue), "{per_vertex}");
    let material = format!("{stage}{LOOP_TRIP_INPUTS}PER_MATERIAL.Count)");
    assert_eq!(MissingCause::of(&material), None, "{material}");
    let pixel = format!("not supported: {LOOP_TRIP_INPUTS}in.var.TEXCOORD0.x)");
    assert_eq!(MissingCause::of(&pixel), None, "{pixel}");
}

/// WOR-1135: a loop of the pixel stage whose trip count reads a value that the
/// engine sets at run time (`runtime_values` of the table; SDFImpactGlow
/// `PerEmitterConstBuffer.g_sdfNodeCount`, the particle emitter's SDF fields)
/// needs that value: `runtime_value`. A loop over other inputs stays a refusal.
#[test]
fn a_loop_over_a_runtime_value_is_a_runtime_value() {
    use starbreaker_shadergraph::translate::LOOP_TRIP_INPUTS;
    let runtime = std::collections::BTreeMap::from([("CB.count".to_owned(), "a synthetic run-time count".to_owned())]);
    let over = format!("not supported: {LOOP_TRIP_INPUTS}CB.count, in.var.TEXCOORD0.x)");
    let reason = super::missing_data::runtime_loop(&over, &runtime).expect("a run-time value");
    assert_eq!(MissingCause::of(&reason), Some(MissingCause::RuntimeValue), "{reason}");
    assert!(reason.contains("CB.count (a synthetic run-time count)"), "{reason}");
    let other = format!("not supported: {LOOP_TRIP_INPUTS}PER_MATERIAL.Count)");
    assert_eq!(super::missing_data::runtime_loop(&other, &runtime), None);
}

/// WOR-1123: each vertex shader that links reads a vertex stream that no mesh
/// file has (UIPlane `%ANTI_ALIASED_BORDERS`: `AACOORDS`), so the game data has
/// no value for it. A vertex shader that is not that of a static mesh for
/// another reason (skinned) stays a refusal.
#[test]
fn a_vertex_stream_that_no_mesh_file_has_is_a_per_vertex_value() {
    use std::collections::BTreeSet;
    let none = BTreeSet::new();
    let absent = BTreeSet::from(["AACOORDS".to_owned()]);
    let stream = super::select::no_static_reason(&none, &none, Some(&absent));
    assert!(stream.contains("(AACOORDS)"), "{stream}");
    assert_eq!(MissingCause::of(&stream), Some(MissingCause::PerVertexValue), "{stream}");
    // A shader of the pairs reads only mesh streams: no cause.
    let plain = super::select::no_static_reason(&none, &none, None);
    assert_eq!(plain, starbreaker_shadergraph::vertex::NO_VERTEX_SHADER);
    assert_eq!(MissingCause::of(&plain), None);
    // WOR-1135, WOR-1293: a storage buffer that the vertex shaders read is a
    // refusal, unless the table lists it as filled by the engine at run time
    // (Lightning's out-scattering, `ScatteringQueryResults`): then it is a
    // per-vertex value, with the table's reason.
    let buffers = BTreeSet::from(["ScatteringQueryResults".to_owned()]);
    let buffer = super::select::no_static_reason(&none, &buffers, None);
    assert!(buffer.contains("(ScatteringQueryResults)"), "{buffer}");
    assert_eq!(MissingCause::of(&buffer), None, "{buffer}");
    let listed = std::collections::BTreeMap::from([("ScatteringQueryResults".to_owned(), "a synthetic run-time buffer".to_owned())]);
    let runtime = super::missing_data::runtime_buffer(&buffer, &listed).expect("a listed buffer");
    assert!(runtime.contains("(ScatteringQueryResults: a synthetic run-time buffer)"), "{runtime}");
    assert_eq!(MissingCause::of(&runtime), Some(MissingCause::PerVertexValue), "{runtime}");
    // A buffer that the table does not list stays a refusal.
    let other = std::collections::BTreeMap::from([("OtherBuffer".to_owned(), "a synthetic run-time buffer".to_owned())]);
    assert_eq!(super::missing_data::runtime_buffer(&buffer, &other), None);
    // A vertex texture is named first.
    let read = BTreeSet::from(["PlanetGlobalSampler".to_owned()]);
    let both = super::select::no_static_reason(&read, &none, Some(&absent));
    assert!(both.contains(super::select::VERTEX_TEXTURE), "{both}");
}

/// WOR-1119 (Option B): the game draws the family `Decal` only as a
/// projector, so a Decal material on a mesh is a pass that the shader cache
/// does not have (`shader_variant`), not a missing binding table. WOR-1133:
/// a family of which the cache has no shader at all is not in the game data
/// either (`shader_variant`). Any other family with no table stays a refusal.
#[test]
fn a_projector_family_on_a_mesh_is_a_shader_variant_cause() {
    let decal = super::no_table_reason(super::PROJECTOR_FAMILY, true);
    assert_eq!(MissingCause::of(&decal), Some(MissingCause::ShaderVariant), "{decal}");
    assert!(decal.contains("ProjectedDecalPS"), "{decal}");
    let absent = super::no_table_reason("Shield_UVWVolume", false);
    assert_eq!(MissingCause::of(&absent), Some(MissingCause::ShaderVariant), "{absent}");
    assert_eq!(MissingCause::of(&super::no_table_reason("Hair", true)), None);
}

#[test]
fn other_refusals_stay_refusals() {
    for reason in [
        "texture without a file: X (the binding table has no slot for it)",
        // A layer file that is there but does not read is a bug, not absent data.
        "not supported: input without a value: PER_MATERIAL.Primary.X (the layer file layers/x.mtl is not read)",
        "not supported: input without a value: PER_MATERIAL.Primary.X (the layer material layers/x.mtl has no value for it)",
        "no binding table for the family Hair",
        // No vertex shader of the flags links: a gap in the cache, not data.
        starbreaker_shadergraph::vertex::NO_VERTEX_SHADER,
        // The family has no such pixel entry at all: a binding table bug.
        "the shader cache has no IlluminationPS",
        // A proof that fails with no undefined math stays a refusal.
        "the tidy graph has only 0 valid proof trials of 40 (400 set aside)",
    ] {
        assert_eq!(MissingCause::of(reason), None, "{reason}");
    }
}

/// The engine's flipbook (`GetAnimGlowColour`) with `AnimGlowNumFrames = 0`:
/// `1 / sqrt(frames)` folds to a constant that is not finite, and
/// `frame % frames` divides by a constant 0. Synthetic leaf names.
#[test]
fn math_that_divides_by_a_material_zero_is_undefined() {
    use starbreaker_shadergraph::graph::{Graph, Kind, ScalarOp};
    let undefined = super::missing_data::undefined_math;

    let mut g = Graph::new();
    let frames = g.float(0.0);
    let root = g.op(ScalarOp::Sqrt, &[frames]);
    let one = g.float(1.0);
    let scale = g.op(ScalarOp::Div, &[one, root]);
    assert!(undefined(&g, &[scale]).is_some(), "1 / sqrt(0)");

    let mut g = Graph::new();
    let time = g.leaf(Kind::F, "time");
    let zero = g.float(0.0);
    let frame = g.op(ScalarOp::FRem, &[time, zero]);
    assert!(undefined(&g, &[frame]).is_some(), "time % 0");
    let divided = g.op(ScalarOp::Div, &[time, zero]);
    assert!(undefined(&g, &[divided]).is_some(), "time / 0");
    let negative_zero = g.float(-0.0);
    let by_negative_zero = g.op(ScalarOp::Div, &[time, negative_zero]);
    assert!(undefined(&g, &[by_negative_zero]).is_some(), "time / -0");

    // Defined math, and undefined math that no root reads.
    let two = g.float(2.0);
    let half = g.op(ScalarOp::Div, &[time, two]);
    assert_eq!(undefined(&g, &[half]), None);
    let flags = g.leaf(Kind::I, "flags");
    let int_zero = g.int(0);
    let int_div = g.op(ScalarOp::SDiv, &[flags, int_zero]);
    assert_eq!(undefined(&g, &[half, int_div]), None, "an integer division by 0 is defined as 0 here");
}

#[test]
fn a_failed_proof_with_undefined_math_is_undefined_value() {
    use starbreaker_shadergraph::graph::{Graph, Kind, ScalarOp};
    let mut g = Graph::new();
    let time = g.leaf(Kind::F, "time");
    let zero = g.float(0.0);
    let frame = g.op(ScalarOp::FRem, &[time, zero]);
    let why = "the tidy graph has only 0 valid proof trials of 40 (400 set aside)".to_owned();
    let reason = super::missing_data::with_undefined_math(&g, &[frame], why.clone());
    assert_eq!(MissingCause::of(&reason), Some(MissingCause::UndefinedValue), "{reason}");
    assert!(reason.ends_with(&format!("({why})")), "{reason}");
    // Defined math keeps the refusal as it is.
    assert_eq!(super::missing_data::with_undefined_math(&g, &[time], why.clone()), why);
}

#[test]
fn a_material_with_missing_data_gets_the_sidecar_field_and_is_counted_apart() {
    let (p4k, dir) = game_and_root("missing-data", b"not a shader cache");
    let root = dir.join("root");
    let mut graphs = super::ShaderGraphs::for_export(&p4k, Some(&root), 0).unwrap();
    let sub = hull();
    let record = serde_json::json!({"submaterial_name": "hull"});
    let table = graphs.shared.table(&sub.shader).unwrap();
    let request = request_hash(&record, &format!("{sub:?}"), &graphs.contexts[table]);
    let reason = "texture without a file: diffuseMap (textures/x_diff.tif is not in the game data)";
    graphs.index.entries.insert(request, IndexEntry::Refused { reason: reason.to_owned() });
    let mut materials = mtl(HULL);
    materials.materials = vec![sub];
    let mut value = serde_json::json!({"submaterials": [record]});
    let mut files = crate::decomposed::OutputFiles::new();
    graphs.annotate_sidecar(&mut files, &p4k, "hull.json", &mut value, &materials);

    let sub = &value["submaterials"][0];
    assert!(sub.get(super::SIDECAR_FIELD).is_none());
    assert_eq!(sub[SIDECAR_FIELD], serde_json::json!({"cause": "texture_file", "reason": reason}));
    let report = graphs.report.to_json();
    let family = &report["families"]["HardSurface"];
    assert_eq!(family["materials"], 1);
    assert_eq!(family["missing_data"]["texture_file"], serde_json::json!(["hull.json: hull"]));
    assert_eq!(family["not_translated"], serde_json::json!({}));
    std::fs::remove_dir_all(dir).ok();
}

/// WOR-1335: a graph that, with the material's values, still reads a value
/// that a vertex shader reads from a texture (HardSurface `%TERRAIN_BLENDING`
/// with `BlendEcoSystemColor` above 0: the planet's ground colour) gets the
/// same words and cause as a pixel shader with no vertex shader that links.
#[test]
fn a_graph_that_reads_a_value_of_a_vertex_texture_is_a_per_vertex_value() {
    let reason = super::select::vertex_texture_reason(&["PlanetNearColorGlossLUT".to_owned(), "PlanetRandomOffset".to_owned()]);
    assert!(reason.contains(super::select::VERTEX_TEXTURE), "{reason}");
    assert!(reason.contains("(PlanetNearColorGlossLUT, PlanetRandomOffset)"), "{reason}");
    assert_eq!(MissingCause::of(&reason), Some(MissingCause::PerVertexValue), "{reason}");
}
