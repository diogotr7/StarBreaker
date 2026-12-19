//! Synthetic authored-attribute regressions through material parsing and binding.
//! Invalid values must remain present and cannot select absent-input defaults.

use std::collections::{BTreeMap, BTreeSet};

use starbreaker_shadergraph::binding::{MaterialValues, TableBinding, tables};
use starbreaker_shadergraph::graph::{Graph, Kind};
use starbreaker_shadergraph::variant::{Binding, specialize};

use super::values::{ParamDefaults, material_values};

struct NoDefaults;
impl ParamDefaults for NoDefaults {
    fn defaults(&self, _: &str, _: &BTreeSet<String>) -> BTreeMap<String, Vec<f32>> {
        BTreeMap::new()
    }
}

fn values(attributes: &str, children: &str) -> MaterialValues {
    let xml = format!(r#"<Material Name="synthetic" Shader="LayerBlend_V2" {attributes}>{children}</Material>"#);
    let mtl = crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).unwrap();
    material_values(&mtl.materials[0], &NoDefaults, false)
}

#[test]
fn malformed_authored_numeric_attributes_cannot_use_absent_defaults() {
    let mut consumers = 0;
    for table in tables().unwrap() {
        for (leaf, rule) in &table.material_attributes {
            // `<name>` or `<name>.<index>`; a key `<slot>.<field>` is filled
            // from a texture slot, not from an attribute of the Material element.
            let key = rule.attribute.rsplit_once('.').filter(|(_, i)| i.parse::<usize>().is_ok()).map_or(rule.attribute.as_str(), |(k, _)| k);
            if rule.absent.is_none() || key.contains('.') { continue }
            let attribute = key;
            consumers += 1;
            for bad in ["broken", "", " ", "NaN", "inf", "1e999", "1,,2", "1,NaN,3"] {
                let values = values(&format!(r#"{attribute}="{bad}""#), "");
                let binding = TableBinding::new(&table, &values);
                assert_eq!(binding.value(Kind::F, leaf), None, "{} {leaf} {bad:?}", table.family);
                assert!(values.attributes[attribute].is_empty());
                let mut graph = Graph::new();
                let root = graph.leaf(Kind::F, leaf);
                let error = specialize(&graph, &[root], &binding).unwrap_err();
                assert!(error.to_string().contains(&format!("input without a value: {leaf}")), "{error}");
            }
        }
    }
    assert!(consumers > 0);
}

#[test]
fn malformed_authored_parameter_cannot_use_packed_if_missing_default() {
    let all = tables().unwrap();
    let table = all.iter().find(|t| t.family == "LayerBlend_V2").unwrap();
    let leaf = format!("{}iridStrength_miscFlags", table.material_block);
    let children = r#"<PublicParams RotateLayerUVs="0" EmissiveMode="0"/>"#;
    let absent = values("", children);
    assert_eq!(TableBinding::new(table, &absent).value(Kind::I, &leaf), Some(0));
    for bad in ["broken", "", "NaN", "inf", "1e999"] {
        let children = format!(r#"<PublicParams IridescenceStrength="{bad}" RotateLayerUVs="0" EmissiveMode="0"/>"#);
        let values = values("", &children);
        assert_eq!(TableBinding::new(table, &values).value(Kind::I, &leaf), None, "{bad:?}");
    }
}

#[test]
fn invalid_layer_and_resolved_material_attributes_keep_presence() {
    let mut sub = crate::mtl::parse_mtl(&crate::test_xml::encode(r#"<Material Shader="HardSurface">
      <MatLayers><Layer Name="Primary" Path="synthetic.mtl" GlossMult="broken"/></MatLayers>
    </Material>"#)).unwrap().materials.remove(0);
    let layer = crate::mtl::parse_mtl(&crate::test_xml::encode(r#"<Material Shader="Layer" Shininess="NaN"/>"#)).unwrap();
    sub.layers[0].resolved_material = Some(layer.materials[0].resolved_layer_material());
    let values = material_values(&sub, &NoDefaults, false);
    let sources = &values.layers["Primary"].sources;
    assert_eq!(sources.get("layer.GlossMult"), Some(&Vec::new()));
    assert_eq!(sources.get("material.Shininess"), Some(&Vec::new()));
}

/// `%RTT_STAINING`: the shader reads `stainParams` with `UnpackUnorm4` (x in
/// bits 24..32, as `Gloss_SSS_Falloff_ShadingModel`), StainColor in rgb and
/// StainGloss in a, with no square (unlike `UnpackRGB8_U8`). Synthetic values.
#[test]
fn layer_blend_stain_word_packs_stain_color_and_gloss() {
    let all = tables().unwrap();
    let table = all.iter().find(|t| t.family == "LayerBlend_V2").unwrap();
    let leaf = format!("{}stainParams", table.material_block);
    let values = values("", r#"<PublicParams StainColor="0.2,0.4,0.6" StainGloss="0.8"/>"#);
    let word = (51 << 24) | (102 << 16) | (153 << 8) | 204;
    assert_eq!(TableBinding::new(table, &values).value(Kind::I, &leaf), Some(word));
}
