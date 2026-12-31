//! The values of the object and the cover of a second material in a binding
//! table (`object_values`, `cover`). The table is invented (family `Demo`).

use std::collections::BTreeMap;

use starbreaker_shadergraph::binding::{MaterialValues, MeshSource, Table, TableBinding, tables};
use starbreaker_shadergraph::graph::{Graph, Inputs, Kind, NodeId, Op, ScalarOp, TexMode, TexRead};
use starbreaker_shadergraph::variant::{Variant, specialize};
use starbreaker_shadergraph::vertex::Component;

const DEMO: &str = r#"{
  "family": "Demo",
  "gbuffer_entry": "DemoPS",
  "material_block": "MAT.",
  "stage_input_prefix": "in.",
  "view_prefixes": ["VIEW."],
  "layer_words": {},
  "layer_textures": {},
  "instance_words": {
    "INST.packed": {"word": 0, "fields": [{"name": "Wear", "shift": 0, "width": 8, "fold": false}]}
  },
  "object_values": {
    "number": {"field": {"word": "INST.packed", "shift": 0, "width": 8}, "default": [0.0], "why": "a test"},
    "soil": {"leaves": ["in.SOIL.x", "in.SOIL.y", "in.SOIL.z"], "default": [0.5, 0.25, 0.125], "why": "a test"},
    "faces_up": {"leaves": ["PLACES.0[*].isUp"], "default": [1.0], "why": "a test"}
  },
  "cover": {
    "flag": "COVERED",
    "words": {"VIEW.places": 1, "INST.group": 160},
    "textures": {"GroupColour": {"slot": "TexSlot1"}},
    "why": "a test"
  }
}"#;

/// `soil.x + (places & 1 && group & 0xF0 == 0xA0 ? GroupColour[3 * (group & 15)].r * (isUp ? 1 : -1) : 0)`
fn shader() -> (Graph, NodeId) {
    let mut g = Graph::new();
    let places = g.leaf(Kind::F, "VIEW.places");
    let places = g.op(ScalarOp::F2Bits, &[places]);
    let (one, zero) = (g.int(1), g.int(0));
    let bit = g.op(ScalarOp::BAnd, &[places, one]);
    let on = g.op(ScalarOp::INe, &[bit, zero]);
    let word = g.leaf(Kind::I, "INST.group");
    let (high, low, valid) = (g.int(0xF0), g.int(15), g.int(0xA0));
    let high = g.op(ScalarOp::BAnd, &[word, high]);
    let is_valid = g.op(ScalarOp::IEq, &[high, valid]);
    let on = g.op(ScalarOp::LAnd, &[on, is_valid]);
    let group = g.op(ScalarOp::BAnd, &[word, low]);
    let three = g.int(3);
    let slice = g.op(ScalarOp::IMul, &[group, three]);
    let slice = g.op(ScalarOp::U2F, &[slice]);
    let (u, v) = (g.leaf(Kind::F, "in.UV.x"), g.leaf(Kind::F, "in.UV.y"));
    let read = TexRead { image: "GroupColour".into(), sampler: "s".into(), mode: TexMode::Auto, coords: 3 };
    let colour = g.tex(read, &[u, v, slice], None);
    let red = g.tex_channel(colour, 0);
    let up = g.leaf(Kind::I, "PLACES.0[*].isUp");
    let up = g.op(ScalarOp::INe, &[up, zero]);
    let (plus, minus, nothing) = (g.float(1.0), g.float(-1.0), g.float(0.0));
    let sign = g.select(up, plus, minus);
    let red = g.op(ScalarOp::Mul, &[red, sign]);
    let cover = g.select(on, red, nothing);
    let soil = g.leaf(Kind::F, "in.SOIL.x");
    let out = g.op(ScalarOp::Add, &[soil, cover]);
    (g, out)
}

fn variant(cover: bool) -> Variant {
    let table = Table::parse(DEMO).unwrap();
    let mut values = MaterialValues { cover, ..MaterialValues::default() };
    // The vertex shader reads the soil from a texture of the planet: the rule wins.
    let read = Component::VertexTexture(vec!["PlanetSoil".into()]);
    values.mesh = table.pixel_sources(&BTreeMap::from([("in.SOIL.x".to_owned(), read)]));
    let (g, out) = shader();
    specialize(&g, &[out], &TableBinding::new(&table, &values)).unwrap()
}

fn leaves(variant: &Variant) -> Vec<String> {
    let live = variant.graph.live(&variant.roots);
    let mut names: Vec<_> = live.into_iter().filter_map(|n| match &variant.graph.node(n).op {
        Op::Leaf(name) => Some(name.clone()),
        Op::Tex(read) => Some(format!("{} with {} coordinates", read.image, read.coords)),
        _ => None,
    }).collect();
    names.sort();
    names
}

/// The soil is 0.25, the texture 0.5 and the flag `up`.
struct Place(f32);

impl Inputs for Place {
    fn leaf(&mut self, _: Kind, name: &str) -> u32 {
        if name.contains("isUp") { self.0 } else { 0.25 }.to_bits()
    }

    fn texture(&mut self, _: &TexRead, _: &[f32], _: Option<f32>) -> [f32; 4] {
        [0.5; 4]
    }
}

#[test]
fn a_material_without_a_cover_reads_only_the_values_of_its_own_code() {
    let variant = variant(false);
    assert_eq!(leaves(&variant), ["in.SOIL.x"]);
}

#[test]
fn the_cover_is_element_zero_of_the_array_and_a_flag_of_the_object_stays_an_input() {
    let variant = variant(true);
    assert_eq!(leaves(&variant), ["GroupColour with 2 coordinates", "PLACES.0[*].isUp", "in.SOIL.x", "in.UV.x", "in.UV.y"]);
    let value = |up| f32::from_bits(variant.graph.evaluate(&variant.roots, &mut Place(up))[0]);
    assert_eq!([value(1.0), value(0.0)], [0.75, -0.25]);
}

#[test]
fn a_table_refuses_a_value_of_the_object_that_is_not_complete() {
    let refused = |from: &str, to: &str| Table::parse(&DEMO.replace(from, to)).unwrap_err();
    assert!(refused("[0.5, 0.25, 0.125]", "[0.5]").contains("soil"));
    assert!(refused(r#""PLACES.0[*].isUp""#, r#""in.SOIL.x""#).contains("no other rule"));
    assert!(refused(r#""word": "INST.packed", "shift": 0"#, r#""word": "INST.other", "shift": 0"#).contains("not in instance_words"));
    assert!(refused(r#""shift": 0, "width": 8}, "default""#, r#""shift": 28, "width": 8}, "default""#).contains("number"));
    assert!(refused(r#""INST.group": 160"#, r#""PLACES.0[*].isUp": 160"#).contains("no other rule"));
}

/// The input of the ground colour is `TEXCOORD5` or `TEXCOORD7`, as the flags
/// of the material say, so the rule names the texture and not the leaf.
#[test]
fn a_value_that_the_vertex_shader_reads_from_a_texture_is_found_by_the_texture() {
    let rule = r#""soil": {"leaves": ["in.SOIL.x", "in.SOIL.y", "in.SOIL.z"], "default": [0.5, 0.25, 0.125], "why": "a test"}"#;
    let by_texture = r#""soil": {"vertex_texture": "Ground", "default": [0.5, 0.25, 0.125], "why": "a test"},
        "soil_gloss": {"vertex_texture": "Ground", "default": [0.75], "why": "a test"}"#;
    let table = Table::parse(&DEMO.replace(rule, by_texture)).unwrap();
    let read = |images: &[&str]| Component::VertexTexture(images.iter().map(|i| (*i).to_owned()).collect());
    let mut inputs = BTreeMap::from([("in.T1.x".to_owned(), read(&["Water"])), ("in.T8".to_owned(), read(&["Noise", "Ground"]))]);
    inputs.extend(["x", "y", "z"].map(|c| (format!("in.T7.{c}"), read(&["Ground", "Noise"]))));
    let found = |inputs: &BTreeMap<String, Component>| -> Vec<(String, String, Option<u8>)> {
        let sources = table.pixel_sources(inputs).into_iter();
        sources.filter_map(|(leaf, source)| match source {
            MeshSource::Object(v) if v.name.starts_with("soil") => Some((leaf, v.name, v.component)),
            _ => None,
        }).collect()
    };
    let colour = |leaf: &str, c| (leaf.to_owned(), "soil".to_owned(), Some(c));
    let gloss = ("in.T8".to_owned(), "soil_gloss".to_owned(), None);
    assert_eq!(found(&inputs), [colour("in.T7.x", 0), colour("in.T7.y", 1), colour("in.T7.z", 2), gloss.clone()]);
    // Two inputs of the same size: the rule cannot say which one it is.
    inputs.extend(["x", "y", "z"].map(|c| (format!("in.T9.{c}"), read(&["Ground"]))));
    assert_eq!(found(&inputs), [gloss]);
    // Leaves and a texture together are refused.
    let both = rule.replace(r#""default""#, r#""vertex_texture": "Ground", "default""#);
    assert!(Table::parse(&DEMO.replace(rule, &both)).unwrap_err().contains("soil"));
}

/// `wear(packed) + Tints[max(packed & 255, 1), 2]`: the engine keeps the wear
/// and the number of the object in one byte.
fn tint_shader() -> (Graph, NodeId) {
    let mut g = Graph::new();
    let word = g.leaf(Kind::I, "INST.packed");
    let (mask, one, row, level) = (g.int(0xFF), g.int(1), g.int(2), g.int(0));
    let byte = g.op(ScalarOp::BAnd, &[word, mask]);
    // `UMax`, as the translator makes it.
    let below = g.op(ScalarOp::ULt, &[byte, one]);
    let column = g.select(below, one, byte);
    let read = TexRead { image: "Tints".into(), sampler: String::new(), mode: TexMode::Fetch, coords: 2 };
    let tint = g.tex(read, &[column, row], Some(level));
    let tint = g.tex_channel(tint, 0);
    let (wear, scale) = (g.op(ScalarOp::U2F, &[byte]), g.float(1.0 / 255.0));
    let wear = g.op(ScalarOp::Mul, &[wear, scale]);
    let out = g.op(ScalarOp::Add, &[wear, tint]);
    (g, out)
}

/// The number and the wear are 0 to 255 and 0 to 1. The texture gives its column.
struct Plant {
    number: f32,
    wear: f32,
}

impl Inputs for Plant {
    fn leaf(&mut self, _: Kind, name: &str) -> u32 {
        match name {
            "INST.packed[0:8]" => self.number,
            "live:Wear" => self.wear,
            _ => panic!("no value for {name}"),
        }
        .to_bits()
    }

    fn texture(&mut self, _: &TexRead, coords: &[f32], _: Option<f32>) -> [f32; 4] {
        assert_eq!(coords[1], 2.0);
        [coords[0]; 4]
    }
}

#[test]
fn a_number_in_integer_logic_is_an_input_and_the_wear_in_the_same_byte_stays_its_own() {
    let table = Table::parse(DEMO).unwrap();
    let values = MaterialValues { mesh: table.pixel_sources(&BTreeMap::new()), ..MaterialValues::default() };
    let (g, out) = tint_shader();
    let variant = specialize(&g, &[out], &TableBinding::new(&table, &values)).unwrap();
    assert_eq!(leaves(&variant), ["INST.packed[0:8]", "Tints with 2 coordinates", "live:Wear"]);
    assert!(variant.structural.is_empty(), "{:?}", variant.structural);
    let value = |number, wear| f32::from_bits(variant.graph.evaluate(&variant.roots, &mut Plant { number, wear })[0]);
    // The shader reads column 1 for the number 0. The byte holds no more than 255.
    assert_eq!([0.0, 1.0, 37.0, 255.0, 300.0].map(|number| value(number, 0.0)), [1.0, 1.0, 37.0, 255.0, 255.0]);
    assert_eq!(value(37.0, 0.5), 37.5);
    // Blender has no unsigned comparison.
    let unsigned = |n: &NodeId| matches!(variant.graph.node(*n).op, Op::Scalar(ScalarOp::ULt | ScalarOp::UGt));
    assert!(!variant.graph.live(&variant.roots).iter().any(unsigned));
}

/// A shader that reads the byte only as the wear has no number.
#[test]
fn a_number_that_no_integer_logic_reads_is_no_input() {
    let table = Table::parse(DEMO).unwrap();
    let values = MaterialValues { mesh: table.pixel_sources(&BTreeMap::new()), ..MaterialValues::default() };
    let mut g = Graph::new();
    let (word, mask, scale) = (g.leaf(Kind::I, "INST.packed"), g.int(0xFF), g.float(1.0 / 255.0));
    let byte = g.op(ScalarOp::BAnd, &[word, mask]);
    let wear = g.op(ScalarOp::U2F, &[byte]);
    let wear = g.op(ScalarOp::Mul, &[wear, scale]);
    let variant = specialize(&g, &[wear], &TableBinding::new(&table, &values)).unwrap();
    assert_eq!(leaves(&variant), ["live:Wear"]);
}

/// The bits of a word as the float that the shader makes of them, also in a
/// calculation of the vertex shader: `health * number`, with the health in the
/// second byte and the number a half float.
#[test]
fn a_float_in_the_bits_of_a_word_is_an_input() {
    let rules = r#""object_values": {
    "health": {"field": {"word": "INST.packed", "shift": 8, "width": 8, "read": "unorm"}, "default": [1.0], "why": "a test"},
    "number": {"field": {"word": "INST.packed", "shift": 0, "width": 16, "read": "half"}, "default": [127.5], "why": "a test"},"#;
    let demo = DEMO.replace(r#""object_values": {
    "number": {"field": {"word": "INST.packed", "shift": 0, "width": 8}, "default": [0.0], "why": "a test"},"#, rules);
    let table = Table::parse(&demo).unwrap();
    assert_eq!(["INST.packed", "INST.group"].map(|leaf| table.object_word_bits(leaf)), [0xffff, 0]);
    // Integer logic keeps the word of the binding.
    assert_eq!(Table::parse(DEMO).unwrap().object_word_bits("INST.packed"), 0);
    assert!(Table::parse(&demo.replace(r#""width": 16"#, r#""width": 8"#)).is_err());

    let values = MaterialValues { mesh: table.pixel_sources(&BTreeMap::new()), ..MaterialValues::default() };
    let mut g = Graph::new();
    let word = g.leaf(Kind::F, "INST.packed");
    let word = g.op(ScalarOp::F2Bits, &[word]);
    let (eight, mask, scale) = (g.int(8), g.int(0xFF), g.float(1.0 / 255.0));
    let byte = g.op(ScalarOp::Shr, &[word, eight]);
    let byte = g.op(ScalarOp::BAnd, &[byte, mask]);
    let byte = g.op(ScalarOp::U2F, &[byte]);
    let health = g.op(ScalarOp::Mul, &[byte, scale]);
    let number = g.op(ScalarOp::Half, &[word]);
    let out = g.op(ScalarOp::Mul, &[health, number]);
    let variant = specialize(&g, &[out], &TableBinding::new(&table, &values)).unwrap();
    assert_eq!(leaves(&variant), ["INST.packed[0:16]", "INST.packed[8:8]"]);
    assert_eq!(variant.graph.live(&variant.roots).len(), 3, "the two inputs and their product");
}

/// The names that the caller writes on the points (`docs/shader-graph-contract.md`).
#[test]
fn the_organic_table_has_the_documented_values_of_the_object() {
    let tables = tables().unwrap();
    let organic = tables.iter().find(|t| t.family == "Organic").unwrap();
    let names: Vec<&str> = organic.object_values.keys().map(String::as_str).collect();
    assert_eq!(names, [
        "bedrock_color", "bedrock_gloss", "cover_color", "cover_faces_up", "cover_falloff", "cover_slope_limit",
        "cover_smoothness", "ground_color", "ground_gloss", "size", "up_direction",
    ]);
    assert_eq!(organic.cover.as_ref().unwrap().textures.len(), 4);
    let illum = tables.iter().find(|t| t.family == "Illum").unwrap();
    assert_eq!(illum.object_values.keys().collect::<Vec<_>>(), ["ground_color_srgb", "ground_gloss", "object_number"]);
    let vegetation = tables.iter().find(|t| t.family == "Vegetation").unwrap();
    assert_eq!(vegetation.object_values.keys().collect::<Vec<_>>(), ["health", "object_number", "season_offset"]);
}

/// A plant of a planet has the shader for many instances, if its colour
/// changes with the season.
#[test]
fn only_a_plant_with_a_season_has_the_shader_of_a_placed_object() {
    let tables = tables().unwrap();
    let vegetation = tables.iter().find(|t| t.family == "Vegetation").unwrap();
    let placed = |flags: &[&str]| {
        let flags: Vec<String> = flags.iter().map(|&flag| flag.to_owned()).collect();
        vegetation.pass(&flags, false, 1.0).unwrap().runtime_flags.contains(&"%_RT_MASSIVE_INSTANCING_ATTR".to_owned())
    };
    assert!(placed(&["%WIND_BENDING_VEGETATION"]));
    assert!(!placed(&["%WIND_BENDING_VEGETATION", "%DISABLE_SEASON"]));
}
