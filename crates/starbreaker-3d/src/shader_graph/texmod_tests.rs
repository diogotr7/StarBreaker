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
        <TexMod TexMod_UOscillatorType="3" TexMod_UOscillatorRate="2"/>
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
        assert_eq!(failures.len(), 1, "{} {failures:?}", table.family);
        let decal = &failures["in.synthetic.TexSlot9"];
        assert!(decal.contains("MatDecalOverlayTCMatrix[0].x"), "{decal}");
        assert!(!decal.contains("MatDiffuseTCMatrix"), "{decal}");
    }
}

fn matrix(modifier: &str) -> Option<Vec<f32>> {
    let xml = format!(r#"<Material Name="synthetic" Shader="Illum"><Textures><Texture Map="TexSlot1" File="synthetic.dds">{modifier}</Texture></Textures></Material>"#);
    let mtl = crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).unwrap();
    super::texmod::texture_matrix(mtl.materials[0].authored_textures.first())
}

#[test]
fn texmod_bad_or_animated_data_has_no_static_matrix() {
    for modifier in [
        r#"<TexMod TileU="NaN"/>"#, r#"<TexMod OffsetV="broken"/>"#,
        r#"<TexMod TexMod_RotateType="2"/>"#,
        r#"<TexMod TexMod_UOscillatorType="3"/>"#,
        r#"<TexMod TexMod_VOscillatorType="2"/>"#,
        r#"<TexMod TexMod_TexGenType="1"/>"#,
        r#"<TexMod FutureTransform="0"/>"#,
        r#"<TexMod><Unknown/></TexMod>"#,
        r#"<TexMod/><TexMod/>"#,
    ] { assert_eq!(matrix(modifier), None, "{modifier}"); }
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
