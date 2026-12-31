//! The inputs of a variant for the tidy pass (`bind::bindings`).
//!
//! Each test makes a small scalar graph by hand and specializes it with a
//! synthetic material. It then checks which contract input each leaf and
//! each texture is, and that the tidy graph with these inputs computes the
//! numbers of the scalar graph.

use std::collections::BTreeMap;

use starbreaker_shadergraph::bind::{Sources, bindings, mesh_leaf};
use starbreaker_shadergraph::binding::MeshSource;
use starbreaker_shadergraph::graph::{Graph, Kind, NodeId, ScalarOp, TexMode, TexRead};
use starbreaker_shadergraph::reads::{Channel, TextureInput};
use starbreaker_shadergraph::tidy::check::check;
use starbreaker_shadergraph::tidy::{Bindings, LeafBinding, Meta, Surface, TextureBinding, tidy};
use starbreaker_shadergraph::variant::{Binding, Live, LiveClass, Unpack, Variant, specialize};
use starbreaker_shadergraph::{
    Encoding, Error, GraphInput, InputClass, LightingType, MeshAttribute, PalettePart, Source, ValueType, validate,
};

/// Float leaves `p.<name>` are parameters, `p.<name>.<x|y|z>` components of a
/// vector parameter, `pal.gloss` a palette entry. No value is 0.
struct Params;

impl Binding for Params {
    fn external(&self, leaf: &str) -> bool {
        !(leaf.starts_with("p.") || leaf.starts_with("pal."))
    }

    fn value(&self, _: Kind, leaf: &str) -> Option<u32> {
        let value = 0.25 + leaf.bytes().map(|b| b as f32).sum::<f32>() % 7.0 * 0.125;
        (!leaf.starts_with("pal.")).then(|| value.to_bits())
    }

    fn live(&self, leaf: &str, _: Option<(u32, u32)>, _: Unpack) -> Result<Live, String> {
        if leaf == "pal.gloss" {
            let class = LiveClass::Palette { entry: 2, part: PalettePart::Gloss };
            return Ok(Live { name: "Palette Entry 2 Gloss".into(), component: None, class, foldable: false, sqrt: false });
        }
        let name = leaf.strip_prefix("p.").unwrap();
        let (name, component) = match name.rsplit_once('.') {
            Some((base, c)) => (base, Some("xyz".find(c).unwrap() as u8)),
            None => (name, None),
        };
        Ok(Live { name: name.to_owned(), component, class: LiveClass::Parameter, foldable: true, sqrt: false })
    }

    fn constant_texture(&self, _: &str) -> Option<[f32; 4]> {
        None
    }
}

fn mesh() -> BTreeMap<String, MeshSource> {
    let attribute = |attribute, component| MeshSource::Attribute { attribute, component };
    BTreeMap::from([
        ("in.uv.x".to_owned(), attribute(MeshAttribute::Uv, 0)),
        ("in.uv.y".to_owned(), attribute(MeshAttribute::Uv, 1)),
        ("in.col.w".to_owned(), attribute(MeshAttribute::ColorAlpha, 0)),
        ("in.dist".to_owned(), MeshSource::ViewDistance),
        ("in.view.x".to_owned(), MeshSource::ViewTangent(0)),
        ("in.view.z".to_owned(), MeshSource::ViewTangent(2)),
        ("in.view.w".to_owned(), MeshSource::ViewDepth),
        ("V.right.x".to_owned(), MeshSource::CameraRight(0)),
        ("V.right.y".to_owned(), MeshSource::CameraRight(1)),
    ])
}

struct Case {
    variant: Variant,
    surface: Surface,
    textures: BTreeMap<String, TextureInput>,
}

impl Case {
    /// `roots` become the albedo of the surface (the last one repeats).
    fn new(g: &Graph, roots: &[NodeId]) -> Self {
        let variant = specialize(g, roots, &Params).unwrap();
        let pick = |i: usize| variant.roots[i.min(variant.roots.len() - 1)];
        let surface = Surface { albedo: Some([pick(0), pick(1), pick(2)]), ..Surface::default() };
        Case { variant, surface, textures: BTreeMap::new() }
    }

    fn bindings(&self) -> Result<Bindings, Error> {
        let sources = Sources {
            live: &self.variant.live,
            mesh: &mesh(),
            view_prefixes: &["VIEW.".to_owned()],
            textures: &self.textures,
        };
        bindings(&self.variant.graph, &self.surface.roots(), &sources)
    }

    /// The tidy graph with the bindings is valid and computes the numbers of the scalar graph.
    fn assert_tidy(&self, b: &Bindings) {
        let meta = Meta {
            source: Source { spirv_hash: "feed".into(), translator_version: "synthetic".into() },
            family: "Demo".into(),
            variant_key: "0123456789abcdef".into(),
            lighting_type: LightingType::Standard,
        };
        let graph = tidy(&self.variant.graph, &self.surface, b, &meta).unwrap();
        validate(&graph).unwrap();
        let report = check(&self.variant.graph, &self.surface, b, &graph, 16, 1e-5).unwrap();
        assert!(report.equal(), "{report:?}");
    }
}

fn input<'a>(b: &'a Bindings, name: &str) -> &'a GraphInput {
    b.inputs.iter().find(|i| i.name == name).unwrap_or_else(|| panic!("no input {name}"))
}

fn leaf(input: &str, component: Option<u8>) -> LeafBinding {
    LeafBinding { input: input.into(), component }
}

#[test]
fn inputs_have_the_class_and_the_type_of_their_source() {
    let mut g = Graph::new();
    let (x, z) = (g.leaf(Kind::F, "p.tint.x"), g.leaf(Kind::F, "p.tint.z"));
    let gloss = g.leaf(Kind::F, "pal.gloss");
    let (u, v) = (g.leaf(Kind::F, "in.uv.x"), g.leaf(Kind::F, "in.uv.y"));
    let alpha = g.leaf(Kind::F, "in.col.w");
    let sun = g.leaf(Kind::F, "VIEW.sun.y");
    let time = g.leaf(Kind::F, "VIEW.time");
    let a = g.op(ScalarOp::Mul, &[x, u]);
    let b = g.op(ScalarOp::Mul, &[z, v]);
    let c = g.op(ScalarOp::Mul, &[gloss, alpha]);
    let c = g.op(ScalarOp::Add, &[c, sun]);
    let c = g.op(ScalarOp::Add, &[c, time]);
    let case = Case::new(&g, &[a, b, c]);
    let b = case.bindings().unwrap();

    let tint = input(&b, "tint");
    assert_eq!((tint.class, tint.value_type), (InputClass::Parameter, Some(ValueType::Vector)));
    let gloss = input(&b, "Palette Entry 2 Gloss");
    assert_eq!((gloss.class, gloss.entry, gloss.part), (InputClass::PaletteEntry, Some(2), Some(PalettePart::Gloss)));
    assert_eq!(gloss.value_type, Some(ValueType::Float));
    let uv = input(&b, "uv");
    assert_eq!((uv.class, uv.attribute, uv.value_type), (InputClass::MeshAttribute, Some(MeshAttribute::Uv), Some(ValueType::Vector)));
    assert_eq!(input(&b, "color_alpha").value_type, Some(ValueType::Float));
    let sun = input(&b, "VIEW.sun");
    assert_eq!((sun.class, sun.value_type), (InputClass::View, Some(ValueType::Vector)));
    assert_eq!(input(&b, "VIEW.time").value_type, Some(ValueType::Float));
    assert_eq!(b.inputs.len(), 6);

    assert_eq!(b.leaves["live:tint.z"], leaf("tint", Some(2)));
    assert_eq!(b.leaves["live:Palette Entry 2 Gloss"], leaf("Palette Entry 2 Gloss", None));
    assert_eq!(b.leaves["in.uv.y"], leaf("uv", Some(1)));
    assert_eq!(b.leaves["in.col.w"], leaf("color_alpha", None));
    assert_eq!(b.leaves["VIEW.sun.y"], leaf("VIEW.sun", Some(1)));
    assert_eq!(b.leaves["VIEW.time"], leaf("VIEW.time", None));
    case.assert_tidy(&b);
}

#[test]
fn a_mesh_leaf_is_the_mesh_attribute_that_no_pixel_input_carries() {
    // The screen derivative of the position in a pixel shader that reads no
    // tangent (WOR-893).
    let (tx, by) = (mesh_leaf(MeshAttribute::Tangent, 0), mesh_leaf(MeshAttribute::Bitangent, 2));
    assert_eq!((tx.as_str(), by.as_str()), ("mesh.tangent.x", "mesh.bitangent.z"));
    let mut g = Graph::new();
    let (t, b) = (g.leaf(Kind::F, &tx), g.leaf(Kind::F, &by));
    let a = g.leaf(Kind::F, "p.a");
    let c = g.op(ScalarOp::Mul, &[t, a]);
    let case = Case::new(&g, &[c, b]);
    let bindings = case.bindings().unwrap();
    let tangent = input(&bindings, "tangent");
    assert_eq!((tangent.class, tangent.attribute), (InputClass::MeshAttribute, Some(MeshAttribute::Tangent)));
    assert_eq!(input(&bindings, "bitangent").attribute, Some(MeshAttribute::Bitangent));
    assert_eq!(bindings.leaves[&tx], leaf("tangent", Some(0)));
    assert_eq!(bindings.leaves[&by], leaf("bitangent", Some(2)));
    case.assert_tidy(&bindings);
}

#[test]
fn the_side_of_the_face_is_a_mesh_attribute_with_no_table_entry() {
    let mut g = Graph::new();
    let front = g.leaf(Kind::B, "builtin.17");
    let (a, b) = (g.leaf(Kind::F, "p.a"), g.leaf(Kind::F, "p.b"));
    let picked = g.select(front, a, b);
    let case = Case::new(&g, &[picked]);
    let b = case.bindings().unwrap();
    let facing = input(&b, "front_facing");
    assert_eq!((facing.class, facing.attribute), (InputClass::MeshAttribute, Some(MeshAttribute::FrontFacing)));
    assert_eq!(b.leaves["builtin.17"], leaf("front_facing", None));
    case.assert_tidy(&b);
}

#[test]
fn the_distance_from_the_camera_is_the_view_input_view_distance() {
    let mut g = Graph::new();
    let distance = g.leaf(Kind::F, "in.dist");
    let a = g.leaf(Kind::F, "p.a");
    let root = g.op(ScalarOp::Mul, &[a, distance]);
    let case = Case::new(&g, &[root]);
    let b = case.bindings().unwrap();
    let input = input(&b, "view_distance");
    assert_eq!((input.class, input.value_type, input.attribute), (InputClass::View, Some(ValueType::Float), None));
    assert_eq!(b.leaves["in.dist"], leaf("view_distance", None));
    case.assert_tidy(&b);
}

#[test]
fn the_depth_and_the_vector_to_the_camera_are_view_inputs() {
    let mut g = Graph::new();
    let (x, z, w) = (g.leaf(Kind::F, "in.view.x"), g.leaf(Kind::F, "in.view.z"), g.leaf(Kind::F, "in.view.w"));
    let a = g.leaf(Kind::F, "p.a");
    let sum = g.op(ScalarOp::Add, &[x, z]);
    let root = g.op(ScalarOp::Mul, &[sum, w]);
    let root = g.op(ScalarOp::Mul, &[root, a]);
    let case = Case::new(&g, &[root]);
    let b = case.bindings().unwrap();
    let depth = input(&b, "view_depth");
    assert_eq!((depth.class, depth.value_type), (InputClass::View, Some(ValueType::Float)));
    let tangent = input(&b, "view_tangent");
    assert_eq!((tangent.class, tangent.value_type), (InputClass::View, Some(ValueType::Vector)));
    assert_eq!(b.leaves["in.view.w"], leaf("view_depth", None));
    assert_eq!(b.leaves["in.view.z"], leaf("view_tangent", Some(2)));
    case.assert_tidy(&b);
}

/// A uniform with the table rule `{"camera_right": axis}` (the camera's
/// right direction of `GlassPBR`) is the vector view input `camera_right`.
#[test]
fn the_right_direction_of_the_camera_is_the_view_input_camera_right() {
    let mut g = Graph::new();
    let (x, y) = (g.leaf(Kind::F, "V.right.x"), g.leaf(Kind::F, "V.right.y"));
    let a = g.leaf(Kind::F, "p.a");
    let sum = g.op(ScalarOp::Add, &[x, y]);
    let root = g.op(ScalarOp::Mul, &[sum, a]);
    let case = Case::new(&g, &[root]);
    let b = case.bindings().unwrap();
    let right = input(&b, "camera_right");
    assert_eq!((right.class, right.value_type, right.attribute), (InputClass::View, Some(ValueType::Vector), None));
    assert_eq!(b.leaves["V.right.x"], leaf("camera_right", Some(0)));
    assert_eq!(b.leaves["V.right.y"], leaf("camera_right", Some(1)));
    case.assert_tidy(&b);
}

#[test]
fn the_dither_value_is_the_view_input_view_dither() {
    let mut g = Graph::new();
    let dither = g.leaf(Kind::F, "view_dither");
    let a = g.leaf(Kind::F, "p.a");
    let root = g.op(ScalarOp::FLe, &[a, dither]);
    let case = Case::new(&g, &[root]);
    let b = case.bindings().unwrap();
    let input = input(&b, "view_dither");
    assert_eq!((input.class, input.value_type, input.attribute), (InputClass::View, Some(ValueType::Float), None));
    assert_eq!(b.leaves["view_dither"], leaf("view_dither", None));
    case.assert_tidy(&b);
}

/// The variant reads the season at the camera as the leaf `season`
/// (`Table::view_fields`, WOR-1269): a float `view` input.
#[test]
fn the_season_at_the_camera_is_the_view_input_season() {
    let mut g = Graph::new();
    let season = g.leaf(Kind::F, "season");
    let a = g.leaf(Kind::F, "p.a");
    let shifted = g.op(ScalarOp::Add, &[season, a]);
    let root = g.op(ScalarOp::Fract, &[shifted]);
    let case = Case::new(&g, &[root]);
    let b = case.bindings().unwrap();
    let input = input(&b, "season");
    assert_eq!((input.class, input.value_type, input.attribute), (InputClass::View, Some(ValueType::Float), None));
    assert_eq!(b.leaves["season"], leaf("season", None));
    case.assert_tidy(&b);
}

/// The variant reads the frame's exposure state as the leaves
/// `adapted_luminance` and `mean_log_luminance` (`Table::view_inputs`,
/// WOR-1547): float `view` inputs.
#[test]
fn the_exposure_state_is_the_view_inputs_adapted_and_mean_log_luminance() {
    for name in ["adapted_luminance", "mean_log_luminance"] {
        let mut g = Graph::new();
        let lum = g.leaf(Kind::F, name);
        let a = g.leaf(Kind::F, "p.a");
        let root = g.op(ScalarOp::Mul, &[lum, a]);
        let case = Case::new(&g, &[root]);
        let b = case.bindings().unwrap();
        let input = input(&b, name);
        assert_eq!((input.class, input.value_type, input.attribute), (InputClass::View, Some(ValueType::Float), None));
        assert_eq!(b.leaves[name], leaf(name, None));
        case.assert_tidy(&b);
    }
}

#[test]
fn a_texture_is_an_input_with_its_class_its_encoding_and_its_layer() {
    let mut g = Graph::new();
    let (u, v) = (g.leaf(Kind::F, "in.uv.x"), g.leaf(Kind::F, "in.uv.y"));
    let read = |image: &str| TexRead { image: image.into(), sampler: "wrap".into(), mode: TexMode::Auto, coords: 2 };
    let normal = g.tex(read("Base_Normal"), &[u, v], None);
    let table = g.tex(read("Table"), &[u, v], None);
    let roots = [g.tex_channel(normal, 0), g.tex_channel(normal, 3), g.tex_channel(table, 1)];
    let mut case = Case::new(&g, &roots);
    let texture = |name: &str, class, encoding, layer: Option<&str>| TextureInput {
        unorm: false,
        name: name.to_owned(),
        class,
        encoding,
        channels: [Channel::Color(0), Channel::Color(1), Channel::Color(2), Channel::Alpha],
        margin: [0.0, 0.0],
        volume: None,
        cube: None,
        grid: None,
        points: None,
        layer: layer.map(str::to_owned),
    };
    let normal = texture("Base_Normal", InputClass::Texture, Encoding::Signed, Some("Base"));
    case.textures.insert("Base_Normal".into(), normal);
    case.textures.insert("Table".into(), texture("Table", InputClass::EngineTexture, Encoding::Linear, None));
    // A texture that the graph does not read is not an input.
    case.textures.insert("Other".into(), texture("Other", InputClass::Texture, Encoding::Srgb, None));
    let b = case.bindings().unwrap();

    let normal = input(&b, "Base_Normal");
    assert_eq!((normal.class, normal.encoding, normal.value_type), (InputClass::Texture, Some(Encoding::Signed), None));
    assert_eq!(input(&b, "Table").class, InputClass::EngineTexture);
    assert_eq!(b.textures["Base_Normal"], TextureBinding { unorm: false, input: "Base_Normal".into(), layer: Some("Base".into()) });
    assert_eq!(b.textures["Table"], TextureBinding { unorm: false, input: "Table".into(), layer: None });
    assert!(b.inputs.iter().all(|i| i.name != "Other"));
    case.assert_tidy(&b);
}

#[test]
fn a_leaf_or_a_texture_with_no_source_is_refused_with_the_reason() {
    let refusal = |g: &Graph, root: NodeId| Case::new(g, &[root]).bindings().unwrap_err();
    let mut g = Graph::new();
    let a = g.leaf(Kind::F, "p.a");

    let stray = g.leaf(Kind::F, "in.unknown.x");
    let root = g.op(ScalarOp::Mul, &[a, stray]);
    assert_eq!(refusal(&g, root), Error::Unsupported("pixel input without a binding: in.unknown.x".into()));

    let fourth = g.leaf(Kind::F, "VIEW.sun.w");
    let root = g.op(ScalarOp::Mul, &[a, fourth]);
    assert_eq!(refusal(&g, root), Error::Unsupported("fourth component of a view value: VIEW.sun.w".into()));

    let (u, v) = (g.leaf(Kind::F, "in.uv.x"), g.leaf(Kind::F, "in.uv.y"));
    let read = TexRead { image: "Unbound".into(), sampler: "wrap".into(), mode: TexMode::Auto, coords: 2 };
    let tex = g.tex(read, &[u, v], None);
    let root = g.tex_channel(tex, 0);
    assert_eq!(refusal(&g, root), Error::Unsupported("texture without a file: Unbound".into()));

    // One input cannot be a float and a vector.
    let (whole, part) = (g.leaf(Kind::F, "VIEW.sun"), g.leaf(Kind::F, "VIEW.sun.x"));
    let root = g.op(ScalarOp::Mul, &[whole, part]);
    assert!(matches!(refusal(&g, root), Error::Malformed(_)));
}
