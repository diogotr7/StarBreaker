//! Synthetic regressions for authored detail tiling and its binding refusals.
//! DetailTiling has the engine semantic PM_DetailTiling; test its real table consumers.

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

fn values(modifier: &str) -> MaterialValues {
    let xml = format!(r#"<Material Name="synthetic" Shader="Illum"><Textures>
      <Texture Map="TexSlot6" File="synthetic.dds">{modifier}</Texture>
    </Textures></Material>"#);
    let mtl = crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).unwrap();
    material_values(&mtl.materials[0], &NoDefaults, false)
}

fn assert_unavailable(values: &MaterialValues) {
    // FXConstantDefs declares DetailTiling with semantic PM_DetailTiling.
    // The compiled member name is DetailTiling, not a second PM_ member.
    for table in tables().unwrap() {
        for (leaf, rule) in &table.material_attributes {
            if !rule.attribute.starts_with("TexSlot6.Tiling.") { continue }
            let binding = TableBinding::new(&table, values);
            assert_eq!(binding.value(Kind::F, leaf), None, "{} {leaf}", table.family);
            let mut graph = Graph::new();
            let root = graph.leaf(Kind::F, leaf);
            let error = specialize(&graph, &[root], &binding).unwrap_err();
            assert!(error.to_string().contains(&format!("input without a value: {leaf}")), "{error}");
        }
    }
}

#[test]
fn malformed_detail_tiling_is_unavailable() {
    for axis in ["TileU", "TileV"] {
        for bad in ["broken", "", " ", "NaN", "inf", "1e999", "1,,2", "3,5"] {
            let modifier = format!(r#"<TexMod {axis}="{bad}"/>"#);
            let values = values(&modifier);
            assert!(values.attributes["TexSlot6.Tiling"].is_empty(), "{modifier}");
            assert_unavailable(&values);
        }
    }
}

#[test]
fn an_empty_parsed_tiling_vector_cannot_use_the_absent_slot_default() {
    let mut values = values("");
    values.attributes.insert("TexSlot6.Tiling".into(), Vec::new());
    assert_unavailable(&values);
}

#[test]
fn valid_detail_tiling_and_missing_modifiers_keep_their_values() {
    for (modifier, expected) in [
        ("", [1.0, 1.0]),
        ("<TexMod/>", [1.0, 1.0]),
        (r#"<TexMod TileU="3"/>"#, [3.0, 1.0]),
        (r#"<TexMod TileV="5"/>"#, [1.0, 5.0]),
        (r#"<TexMod TileU="-3" TileV="0"/>"#, [-3.0, 0.0]),
    ] {
        // These authored numbers are synthetic, including zero and negative tiling.
        let values = values(modifier);
        assert_eq!(values.attributes["TexSlot6.Tiling"], expected, "{modifier}");
        let all = tables().unwrap();
        let table = all.iter().find(|t| t.family == "Illum").unwrap();
        let binding = TableBinding::new(table, &values);
        for (i, component) in ["x", "y"].into_iter().enumerate() {
            let got = binding.value(Kind::F, &format!("PER_MATERIAL.DetailTiling.{component}"));
            assert_eq!(got.map(f32::from_bits), Some(expected[i]));
        }
    }
}
