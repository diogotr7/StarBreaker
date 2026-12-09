//! Synthetic regressions for slot-specific texture matrices in material values.

use super::values::{ParamDefaults, material_values};
use std::collections::{BTreeMap, BTreeSet};

struct NoDefaults;
impl ParamDefaults for NoDefaults {
    fn defaults(&self, _: &str, _: &BTreeSet<String>) -> BTreeMap<String, Vec<f32>> {
        BTreeMap::new()
    }
}

#[test]
fn texmod_static_scale_and_offset_are_material_values() {
    // All values and names here are synthetic.
    let xml = r#"<Material Name="synthetic" Shader="Illum"><Textures>
      <Texture Map="TexSlot1" File="synthetic.dds">
        <TexMod TileU="3" TileV="5" OffsetU="0.125" OffsetV="-0.25"/>
      </Texture>
    </Textures></Material>"#;
    let mtl = crate::mtl::parse_mtl(&crate::test_xml::encode(xml)).unwrap();
    let values = material_values(&mtl.materials[0], &NoDefaults, false);
    assert_eq!(values.attributes.get("TexSlot1.TexCoordMatrix"), Some(&vec![
        3.0, 0.0, 0.0, 0.0,
        0.0, 5.0, 0.0, 0.0,
        0.0, 0.0, 1.0, 1.0,
        0.125, -0.25, 0.0, 1.0,
    ]));
}

#[test]
fn texmod_on_another_slot_does_not_remove_the_diffuse_matrix() {
    use starbreaker_shadergraph::binding::{TableBinding, tables};
    use starbreaker_shadergraph::graph::Kind;
    use starbreaker_shadergraph::variant::Binding;
    use starbreaker_shadergraph::vertex::Assumption;

    let xml = r#"<Material Name="synthetic" Shader="Illum"><Textures>
      <Texture Map="TexSlot9" File="synthetic.dds">
        <TexMod TexMod_UOscillatorType="3" TexMod_UOscillatorRate="2" TexMod_UOscillatorAmplitude="0.5"/>
      </Texture>
    </Textures></Material>"#;
    let mtl = crate::mtl::parse_mtl(&crate::test_xml::encode(xml)).unwrap();
    let values = material_values(&mtl.materials[0], &NoDefaults, false);
    let identity: Vec<_> = (0..16).map(|i| if i % 5 == 0 {1.0} else {0.0}).collect();
    assert_eq!(values.attributes.get("TexSlot1.TexCoordMatrix"), Some(&identity));
    assert!(!values.attributes.contains_key("TexSlot9.TexCoordMatrix"));
    for table in tables().unwrap() {
        let binding = TableBinding::new(&table, &values);
        let mut assumed = BTreeMap::new();
        for (prefix, slot) in &table.texture_matrices {
            let mut leaves = Vec::new();
            for (i, value) in identity.iter().enumerate() {
                let leaf = format!("{prefix}[{}].{}", i / 4, ["x", "y", "z", "w"][i % 4]);
                let actual = binding.value(Kind::F, &leaf).map(f32::from_bits);
                if slot == "TexSlot9" {
                    assert_eq!(actual, None, "{} {leaf}", table.family);
                } else {
                    assert_eq!(actual, Some(*value), "{} {leaf}", table.family);
                }
                leaves.push(Assumption { leaf, kind: Kind::F, bits: value.to_bits() });
            }
            assumed.insert(format!("in.synthetic.{slot}"), leaves);
        }
        let failures = binding.assumption_failures(&assumed);
        // A family with no decal matrix (ScopePBR) reads no moving matrix.
        if !table.texture_matrices.values().any(|slot| slot == "TexSlot9") {
            assert!(failures.is_empty(), "{} {failures:?}", table.family);
            continue;
        }
        assert_eq!(failures.len(), 1, "{} {failures:?}", table.family);
        let decal = &failures["in.synthetic.TexSlot9"];
        assert!(decal.contains("MatDecalOverlayTCMatrix[0].x"), "{decal}");
        assert!(decal.contains("the texture matrix of TexSlot9 moves by a random offset: TexMod_UOscillatorType 3 (jitter)"), "{decal}");
        assert!(!decal.contains("MatDiffuseTCMatrix"), "{decal}");
    }
}

fn matrix(modifier: &str) -> Option<Vec<f32>> {
    cause(modifier).ok()
}

fn cause(modifier: &str) -> Result<Vec<f32>, String> {
    let xml = format!(r#"<Material Name="synthetic" Shader="Illum"><Textures><Texture Map="TexSlot1" File="synthetic.dds">{modifier}</Texture></Textures></Material>"#);
    let mtl = crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).unwrap();
    super::texmod::texture_matrix(mtl.materials[0].authored_textures.first())
}

#[test]
fn texmod_bad_or_animated_data_has_no_static_matrix() {
    for (modifier, why) in [
        (r#"<TexMod TileU="NaN"/>"#, "malformed (TileU is not a number"),
        (r#"<TexMod OffsetV="broken"/>"#, "malformed (OffsetV is not a number"),
        (r#"<TexMod TexMod_UOscillatorType="2.5"/>"#, "malformed (TexMod_UOscillatorType is not a mode number"),
        (r#"<TexMod TexMod_RotateType="2" TexMod_WRotateAmplitude="10"/>"#, "animates with time: TexMod_RotateType 2 (constant)"),
        (r#"<TexMod TexMod_RotateType="3" TexMod_WRotateAmplitude="10" TexMod_WRotateRate="1"/>"#, "animates with time: TexMod_RotateType 3 (oscillated)"),
        (r#"<TexMod TexMod_UOscillatorType="3" TexMod_UOscillatorAmplitude="1"/>"#, "moves by a random offset: TexMod_UOscillatorType 3 (jitter)"),
        (r#"<TexMod TexMod_VOscillatorType="2" TexMod_VOscillatorRate="1" TexMod_VOscillatorAmplitude="1"/>"#, "animates with time: TexMod_VOscillatorType 2 (constant)"),
        (r#"<TexMod TexMod_UOscillatorType="4" TexMod_UOscillatorRate="1" TexMod_UOscillatorAmplitude="1"/>"#, "animates with time: TexMod_UOscillatorType 4 (pan)"),
        (r#"<TexMod TexMod_VOscillatorType="6" TexMod_VOscillatorRate="1" TexMod_VOscillatorAmplitude="1"/>"#, "animates with time: TexMod_VOscillatorType 6 (stretch repeat)"),
        (r#"<TexMod TexMod_TexGenType="1"/>"#, "generates the coordinates (TexMod_TexGenType 1)"),
        (r#"<TexMod FutureTransform="0"/>"#, "malformed (unknown attribute FutureTransform)"),
        (r#"<TexMod><Unknown/></TexMod>"#, "malformed (child elements)"),
        (r#"<TexMod/><TexMod/>"#, "malformed (2 TexMod blocks)"),
    ] {
        let error = cause(modifier).expect_err(modifier);
        assert!(error.starts_with("the texture matrix of TexSlot1 "), "{modifier}: {error}");
        assert!(error.contains(why), "{modifier}: {error}");
    }
}

/// `CShaderResources::CreateModifiers` makes a mode past its `Max` "no
/// change", and also a move whose time term is 0 (no rate, or no
/// amplitude for constant, pan, stretch and stretch repeat).
#[test]
fn texmod_modes_that_the_engine_normalizes_are_static() {
    let identity = matrix("");
    for modifier in [
        r#"<TexMod TexMod_UOscillatorType="7" TexMod_UOscillatorRate="1" TexMod_UOscillatorAmplitude="1"/>"#,
        r#"<TexMod TexMod_RotateType="4" TexMod_WRotateAmplitude="10" TexMod_WRotateRate="1"/>"#,
        r#"<TexMod TexMod_TexGenType="3"/>"#,
        r#"<TexMod TexMod_UOscillatorType="1"/>"#,
        r#"<TexMod TexMod_VOscillatorType="2" TexMod_VOscillatorRate="1"/>"#,
        r#"<TexMod TexMod_VOscillatorType="2" TexMod_VOscillatorAmplitude="1"/>"#,
        r#"<TexMod TexMod_UOscillatorType="4" TexMod_UOscillatorAmplitude="1"/>"#,
        r#"<TexMod TexMod_UOscillatorType="5" TexMod_UOscillatorRate="1"/>"#,
        r#"<TexMod TexMod_VOscillatorType="6" TexMod_VOscillatorAmplitude="1"/>"#,
    ] { assert_eq!(matrix(modifier), identity, "{modifier}"); }
}

/// Modes that the engine keeps but whose value does not change with time:
/// the matrix is modified (its third column is copied), not moved.
#[test]
fn texmod_animated_modes_with_no_time_term_are_static() {
    let mut modified = matrix("").unwrap();
    for row in 0..3 { modified[row * 4 + 3] = modified[row * 4 + 2]; }
    for modifier in [
        // Jitter with no amplitude is cry_random(0, 0).
        r#"<TexMod TexMod_UOscillatorType="3" TexMod_UOscillatorRate="2"/>"#,
        // Constant rotation with no amplitude and no phase.
        r#"<TexMod TexMod_RotateType="2" TexMod_WRotateRate="5"/>"#,
        // Oscillated rotation with no amplitude.
        r#"<TexMod TexMod_RotateType="3" TexMod_WRotateRate="5" TexMod_WRotatePhase="0.25"/>"#,
    ] { assert_eq!(matrix(modifier), Some(modified.clone()), "{modifier}"); }
    // Oscillated rotation with no rate: Word2Degr(amplitude) * sin(2 PI
    // Word2Degr(phase)) radians; synthetic angles that the 16-bit turn
    // holds exactly (90 degrees, 64 / 65536 of a turn).
    let m = matrix(r#"<TexMod TexMod_RotateType="3" TexMod_WRotateAmplitude="90" TexMod_WRotatePhase="0.3515625"/>"#).unwrap();
    let d = 90.0f32 * (2.0 * std::f32::consts::PI * 0.3515625f32).sin();
    assert!((m[0] - d.cos()).abs() < 1e-5 && (m[1] + d.sin()).abs() < 1e-5, "{m:?}");
    // Constant rotation with no amplitude turns by Word2Degr(phase), taken
    // as radians, with the transposed rotation.
    let m = matrix(r#"<TexMod TexMod_RotateType="2" TexMod_WRotatePhase="1"/>"#).unwrap();
    let phase = 65536.0f32.recip() * 360.0 * (1.0f32 / 360.0 * 65536.0).trunc();
    assert!((m[0] - phase.cos()).abs() < 1e-5 && (m[1] - phase.sin()).abs() < 1e-5, "{m:?}");
}

#[test]
fn texmod_zero_tiling_uses_the_engine_zero_rule() {
    assert_eq!(matrix(r#"<TexMod TileU="0" TileV="0"/>"#), matrix(""));
    // Rates and amplitudes do nothing while their mode is disabled.
    assert_eq!(matrix(r#"<TexMod TexMod_UOscillatorRate="9" TexMod_WRotateAmplitude="45"/>"#), matrix(""));
}

#[test]
fn texmod_rotation_then_tiling_then_offset_matches_engine_order() {
    let m = matrix(r#"<TexMod RotateW="90" TileU="3" TileV="5" OffsetU="0.125" OffsetV="-0.25"/>"#).unwrap();
    // Synthetic UV (1, 0) rotates clockwise in the engine's row-vector
    // convention, then scales, then translates.
    assert!((m[0] + m[12] - 0.125).abs() < 1e-6);
    assert!((m[1] + m[13] + 5.25).abs() < 1e-6);
}

#[test]
fn texmod_fixed_rotation_center_and_fixed_move_are_static() {
    let m = matrix(r#"<TexMod TexMod_RotateType="1" TexMod_WRotateAmplitude="90" TexMod_URotateCenter="0.5" TexMod_VRotateCenter="0.5"/>"#).unwrap();
    assert!((m[0] + m[12]).abs() < 1e-6);
    assert!((m[1] + m[13]).abs() < 1e-6);
    let moved = matrix(r#"<TexMod TexMod_UOscillatorType="1" TexMod_UOscillatorRate="0.125" OffsetU="0.25"/>"#).unwrap();
    assert_eq!(moved[12], 0.375);
}

#[test]
fn texmod_rotations_that_quantize_to_zero_keep_identity() {
    assert_eq!(matrix(r#"<TexMod RotateW="360"/>"#), matrix(""));
    assert_eq!(matrix(r#"<TexMod RotateW="0.001"/>"#), matrix(""));
}

fn in_time(modifier: &str) -> (Vec<starbreaker_shadergraph::time::TimeExpr>, Option<String>) {
    let xml = format!(r#"<Material Name="synthetic" Shader="Illum"><Textures><Texture Map="TexSlot1" File="synthetic.dds">{modifier}</Texture></Textures></Material>"#);
    let mtl = crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).unwrap();
    super::texmod::texture_matrix_in_time(mtl.materials[0].authored_textures.first()).expect(modifier)
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() <= 1e-5 * (1.0 + b.abs())
}

/// WOR-1111: a mode that moves with time gives its cells as expressions of
/// the time, as `SEfResTexture::UpdateWithModifier` computes them each
/// frame. All values are synthetic.
#[test]
fn texmod_animated_modes_are_expressions_of_the_time() {
    use std::f32::consts::PI;
    let t = 1.3f32;
    // Pan U: du = amp * sin(2 PI frac(t * rate) + 2 PI phase) in the offset row.
    let (m, why) = in_time(r#"<TexMod TexMod_UOscillatorType="4" TexMod_UOscillatorRate="0.5" TexMod_UOscillatorAmplitude="0.25" TexMod_UOscillatorPhase="0.1"/>"#);
    assert!(why.unwrap().contains("animates with time: TexMod_UOscillatorType 4 (pan)"));
    let pan = 0.25 * (2.0 * PI * (t * 0.5f32).fract() + 2.0 * PI * 0.1).sin();
    assert!(close(m[12].eval(t), pan), "{} {pan}", m[12].eval(t));
    assert_eq!(m[0].constant(), Some(1.0));
    assert_eq!(m[13].constant(), Some(0.0));
    // Constant V: dv = amp * t * rate.
    let (m, _) = in_time(r#"<TexMod TexMod_VOscillatorType="2" TexMod_VOscillatorRate="0.5" TexMod_VOscillatorAmplitude="2"/>"#);
    assert!(close(m[13].eval(t), 2.0 * t * 0.5));
    assert_eq!(m[13].eval(0.0), 0.0);
    // Stretch U: the scale of U is 1 + amp * sin(2 PI frac(t * rate) + 2 PI phase).
    let (m, _) = in_time(r#"<TexMod TexMod_UOscillatorType="5" TexMod_UOscillatorRate="2" TexMod_UOscillatorAmplitude="0.5"/>"#);
    assert!(close(m[0].eval(t), 1.0 + 0.5 * (2.0 * PI * (t * 2.0f32).fract()).sin()));
    // Stretch repeat V: the wave has 0.5 PI in place of 2 PI.
    let (m, _) = in_time(r#"<TexMod TexMod_VOscillatorType="6" TexMod_VOscillatorRate="2" TexMod_VOscillatorAmplitude="0.5"/>"#);
    assert!(close(m[5].eval(t), 1.0 + 0.5 * (0.5 * PI * (t * 2.0f32).fract()).sin()));
    // Constant rotation about W: the engine's time is in milliseconds
    // (fTime *= 1000), the angle in degrees per millisecond, and the
    // rotation transposed. 45 degrees is exact in the engine's 16-bit turn.
    let (m, why) = in_time(r#"<TexMod TexMod_RotateType="2" TexMod_WRotateAmplitude="45"/>"#);
    assert!(why.unwrap().contains("animates with time: TexMod_RotateType 2 (constant)"));
    let ms = 0.001f32;
    let angle = 45.0 * ms * 1000.0 * PI / 180.0;
    assert!(close(m[0].eval(ms), angle.cos()) && close(m[1].eval(ms), angle.sin()) && close(m[4].eval(ms), -angle.sin()));
    // Oscillated rotation about W: d = amp * sin(2 PI (frac(t * rate) + phase)),
    // used as radians.
    let (m, _) = in_time(r#"<TexMod TexMod_RotateType="3" TexMod_WRotateAmplitude="45" TexMod_WRotateRate="90"/>"#);
    let d = 45.0 * (2.0 * PI * (t * 90.0f32).fract()).sin();
    assert!(close(m[0].eval(t), d.cos()) && close(m[1].eval(t), -d.sin()));
    // The authored tiling still multiplies the moving matrix.
    let (m, _) = in_time(r#"<TexMod TileU="2" TexMod_UOscillatorType="2" TexMod_UOscillatorRate="1" TexMod_UOscillatorAmplitude="1"/>"#);
    assert!(close(m[12].eval(t), 2.0 * t) && m[0].constant() == Some(2.0));
}

/// The cells of a moving matrix that do not move are values of the
/// material; the others are its `moving` expressions.
#[test]
fn a_moving_matrix_keeps_its_still_cells_as_values() {
    let xml = r#"<Material Name="synthetic" Shader="Illum"><Textures>
      <Texture Map="TexSlot1" File="synthetic.dds">
        <TexMod TileU="3" TexMod_UOscillatorType="2" TexMod_UOscillatorRate="1" TexMod_UOscillatorAmplitude="0.5"/>
      </Texture>
    </Textures></Material>"#;
    let mtl = crate::mtl::parse_mtl(&crate::test_xml::encode(xml)).unwrap();
    let values = material_values(&mtl.materials[0], &NoDefaults, false);
    assert!(!values.attributes.contains_key("TexSlot1.TexCoordMatrix"));
    assert_eq!(values.attributes.get("TexSlot1.TexCoordMatrix.0"), Some(&vec![3.0]));
    assert_eq!(values.moving.keys().collect::<Vec<_>>(), ["TexSlot1.TexCoordMatrix.12"]);
    assert!(close(values.moving["TexSlot1.TexCoordMatrix.12"].eval(2.0), 3.0));
    assert!(values.unavailable["TexSlot1.TexCoordMatrix"].contains("animates with time"));
}

/// WOR-1111 review: a finite authored phase can still overflow inside a cell
/// that moves with the time (pan: `2 PI phase` folds to infinity, and the sine
/// of it is NaN at every time). The cell is not a constant, so the finite
/// check looks into it. Synthetic values.
#[test]
fn a_moving_cell_with_a_constant_that_is_not_finite_is_malformed() {
    let xml = r#"<Material Name="synthetic" Shader="Illum"><Textures><Texture Map="TexSlot1" File="synthetic.dds"><TexMod TexMod_UOscillatorType="4" TexMod_UOscillatorRate="0.5" TexMod_UOscillatorAmplitude="0.25" TexMod_UOscillatorPhase="3e38"/></Texture></Textures></Material>"#;
    let mtl = crate::mtl::parse_mtl(&crate::test_xml::encode(xml)).unwrap();
    let why = super::texmod::texture_matrix_in_time(mtl.materials[0].authored_textures.first()).unwrap_err();
    assert!(why.contains("not finite"), "{why}");
}
