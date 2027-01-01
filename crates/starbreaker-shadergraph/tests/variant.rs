//! The variant of one material: which values of the scalar graph become
//! constants, which stay inputs, and the key that materials share.
//!
//! Each test makes a small scalar graph by hand and a [`Binding`] with
//! invented names and values. Nothing here comes from a game shader.

use std::collections::BTreeMap;

use starbreaker_shadergraph::graph::{Graph, Inputs, Kind, NodeId, Op, ScalarOp, TexMode, TexRead};
use starbreaker_shadergraph::variant::{Binding, Live, LiveClass, Unpack, Variant, specialize};
use starbreaker_shadergraph::{Error, PalettePart};

/// Words and floats by leaf name. A leaf that starts with `mesh.` is not
/// material data, one that starts with `palette.` is a palette word, and
/// `instance.wear` is never folded.
#[derive(Default)]
struct Table {
    words: BTreeMap<&'static str, u32>,
    floats: BTreeMap<&'static str, f32>,
    textures: BTreeMap<&'static str, [f32; 4]>,
    derivative: Option<f32>,
    /// (leaf, x axis) to the input that is its screen derivative.
    derivative_inputs: BTreeMap<(&'static str, bool), &'static str>,
    /// (leaf, x axis) to the input that is its exact pixel derivative.
    pixel_inputs: BTreeMap<(&'static str, bool), &'static str>,
    /// Leaves whose fields are an index into an image array.
    indices: Vec<&'static str>,
    /// Image array and index to the image of that element.
    arrays: BTreeMap<(&'static str, u32), &'static str>,
    /// Float members that hold a packed word.
    packed: Vec<&'static str>,
    /// Float leaves that are a packed word the shader reads by its bits.
    packed_words: Vec<&'static str>,
    /// Mesh or view leaves with a constant of the table (`view_constants`).
    view: BTreeMap<&'static str, f32>,
    /// Leaves with no value, to why the material has none.
    no_value: BTreeMap<&'static str, &'static str>,
}

impl Binding for Table {
    fn external(&self, leaf: &str) -> bool {
        leaf.starts_with("mesh.")
    }

    fn no_value_reason(&self, leaf: &str) -> Option<String> {
        self.no_value.get(leaf).map(|why| why.to_string())
    }

    fn value(&self, kind: Kind, leaf: &str) -> Option<u32> {
        if let Some(&v) = self.view.get(leaf) {
            return Some(if kind == Kind::F { v.to_bits() } else { v as i32 as u32 });
        }
        match kind {
            Kind::F => self.floats.get(leaf).map(|v| v.to_bits()),
            _ => self.words.get(leaf).copied(),
        }
    }

    fn constant(&self, leaf: &str) -> Option<f32> {
        self.view.get(leaf).copied()
    }

    fn live(&self, leaf: &str, field: Option<(u32, u32)>, unpack: Unpack) -> Result<Live, String> {
        let (base, component) = match leaf.rsplit_once('.') {
            Some((base, "x")) if base.contains('.') => (base, Some(0)),
            Some((base, "y")) if base.contains('.') => (base, Some(1)),
            _ => (leaf, None),
        };
        let mut name = match field {
            Some((shift, width)) => format!("{base}[{shift}:{width}]"),
            None => base.to_owned(),
        };
        if unpack == Unpack::Integer {
            name += " (integer)";
        }
        let class = if leaf.starts_with("palette.") {
            LiveClass::Palette { entry: 1, part: PalettePart::Gloss }
        } else if field.is_some() {
            LiveClass::PackedField
        } else {
            LiveClass::Parameter
        };
        let foldable = !leaf.starts_with("palette.") && leaf != "instance.wear";
        Ok(Live { name, component, class, foldable, sqrt: false })
    }

    fn constant_texture(&self, image: &str) -> Option<[f32; 4]> {
        self.textures.get(image).copied()
    }

    fn derivative(&self) -> Option<f32> {
        self.derivative
    }

    fn derivative_input(&self, which: starbreaker_shadergraph::graph::Deriv, leaf: &str) -> Option<String> {
        use starbreaker_shadergraph::graph::Deriv;
        let x = match which {
            Deriv::Dx => true,
            Deriv::Dy => false,
            Deriv::Width => return None,
        };
        self.derivative_inputs.get(&(leaf, x)).map(|s| (*s).to_owned())
    }

    fn pixel_derivative(&self, which: starbreaker_shadergraph::graph::Deriv, leaf: &str) -> Option<String> {
        use starbreaker_shadergraph::graph::Deriv;
        let x = match which {
            Deriv::Dx => true,
            Deriv::Dy => false,
            Deriv::Width => return None,
        };
        self.pixel_inputs.get(&(leaf, x)).map(|s| (*s).to_owned())
    }

    fn structural(&self, leaf: &str) -> bool {
        self.indices.contains(&leaf)
    }

    fn packed_float(&self, leaf: &str) -> bool {
        self.packed.contains(&leaf)
    }

    fn packed_word(&self, leaf: &str) -> bool {
        self.packed_words.contains(&leaf)
    }

    fn array_image(&self, image: &str, index: u32) -> Option<String> {
        self.arrays.iter().find(|((a, i), _)| *a == image && *i == index).map(|(_, name)| (*name).to_owned())
    }
}

/// Values for [`Graph::evaluate`]: live inputs by their new leaf name.
struct Values<'a>(&'a BTreeMap<String, f32>);

impl Inputs for Values<'_> {
    fn leaf(&mut self, _: Kind, name: &str) -> u32 {
        if name.starts_with("mesh.") {
            return 0.5f32.to_bits();
        }
        self.0.get(name).unwrap_or_else(|| panic!("no value for {name}")).to_bits()
    }

    fn texture(&mut self, _: &TexRead, _: &[f32], _: Option<f32>) -> [f32; 4] {
        [0.25, 0.5, 0.75, 1.0]
    }
}

fn leaves(v: &Variant) -> Vec<String> {
    v.graph
        .live(&v.roots)
        .iter()
        .filter_map(|&n| match &v.graph.node(n).op {
            Op::Leaf(name) => Some(name.clone()),
            Op::Field { leaf, .. } => Some(format!("field of {leaf}")),
            _ => None,
        })
        .collect()
}

fn run(v: &Variant) -> Vec<f32> {
    let values: BTreeMap<String, f32> =
        v.live.iter().filter_map(|(leaf, l)| Some((leaf.clone(), l.value?))).collect();
    v.graph.evaluate(&v.roots, &mut Values(&values)).into_iter().map(f32::from_bits).collect()
}

/// `(word & 0xFF) == 2 ? a : b`
fn switch_graph() -> (Graph, Vec<NodeId>) {
    let mut g = Graph::new();
    let word = g.leaf(Kind::I, "mat.word");
    let (mask, two) = (g.int(0xFF), g.int(2));
    let model = g.op(ScalarOp::BAnd, &[word, mask]);
    let is_two = g.op(ScalarOp::IEq, &[model, two]);
    let (a, b) = (g.leaf(Kind::F, "mat.a"), g.leaf(Kind::F, "mat.b"));
    let out = g.select(is_two, a, b);
    (g, vec![out])
}

#[test]
fn an_integer_in_integer_logic_is_a_constant_and_part_of_the_key() {
    let (g, roots) = switch_graph();
    let mut t = Table::default();
    t.floats.extend([("mat.a", 0.25), ("mat.b", 0.5)]);
    t.words.insert("mat.word", 0x0000_0102);
    let two = specialize(&g, &roots, &t).unwrap();
    assert_eq!(two.structural, BTreeMap::from([("mat.word[0:8]".to_owned(), 2)]));
    assert_eq!(leaves(&two), ["live:mat.a"]);
    assert_eq!(run(&two), [0.25]);

    t.words.insert("mat.word", 0x0000_0103);
    let three = specialize(&g, &roots, &t).unwrap();
    assert_eq!(leaves(&three), ["live:mat.b"]);
    assert_ne!(two.key("spirv"), three.key("spirv"));
}

#[test]
fn materials_with_other_live_values_share_the_key() {
    let (g, roots) = switch_graph();
    let mut t = Table::default();
    t.words.insert("mat.word", 2);
    t.floats.extend([("mat.a", 0.25), ("mat.b", 0.5)]);
    let first = specialize(&g, &roots, &t).unwrap();
    t.floats.insert("mat.a", 0.75);
    // `mat.b` is not read in this variant: its value does not matter.
    t.floats.insert("mat.b", 0.0);
    let second = specialize(&g, &roots, &t).unwrap();
    assert_eq!(first.key("spirv"), second.key("spirv"));
    assert_eq!(run(&second), [0.75]);
    assert_ne!(first.key("spirv"), first.key("other spirv"));
}

#[test]
fn a_field_that_is_only_unpacked_is_a_live_float() {
    let mut g = Graph::new();
    let word = g.leaf(Kind::I, "mat.word");
    // Top byte as a fraction of 255.
    let (shift, mask) = (g.int(24), g.int(0xFF));
    let hi = g.op(ScalarOp::Shr, &[word, shift]);
    let byte = g.op(ScalarOp::BAnd, &[hi, mask]);
    let as_float = g.op(ScalarOp::U2F, &[byte]);
    let scale = g.float(1.0 / 255.0);
    let unorm = g.op(ScalarOp::Mul, &[as_float, scale]);
    // Low half as a half float.
    let half = g.op(ScalarOp::Half, &[word]);
    // Second byte as a count, not scaled.
    let (shift, mask) = (g.int(8), g.int(0xFF));
    let mid = g.op(ScalarOp::Shr, &[word, shift]);
    let mid = g.op(ScalarOp::BAnd, &[mid, mask]);
    let count = g.op(ScalarOp::U2F, &[mid]);
    let mut t = Table::default();
    // Top byte 0x80, second byte 0x3E, and the low half 0x3E00 is the half float 1.5.
    t.words.insert("mat.word", 0x8000_3E00);
    let v = specialize(&g, &[unorm, half, count], &t).unwrap();
    assert!(v.structural.is_empty());
    assert_eq!(leaves(&v), ["live:mat.word[24:8]", "live:mat.word[0:16]", "live:mat.word[8:8] (integer)"]);
    assert_eq!(run(&v), [128.0 / 255.0, 1.5, 62.0]);
    let unorm = &v.live["live:mat.word[24:8]"];
    assert_eq!((unorm.live.class, unorm.value), (LiveClass::PackedField, Some(128.0 / 255.0)));
}

#[test]
fn a_live_value_of_zero_is_a_constant_and_part_of_the_key() {
    let mut g = Graph::new();
    let (a, b) = (g.leaf(Kind::F, "mat.a"), g.leaf(Kind::F, "mat.b"));
    let out = g.op(ScalarOp::Add, &[a, b]);
    let mut t = Table::default();
    t.floats.extend([("mat.a", 0.0), ("mat.b", 0.5)]);
    let v = specialize(&g, &[out], &t).unwrap();
    assert_eq!(leaves(&v), ["live:mat.b"]);
    assert_eq!(v.folded.keys().collect::<Vec<_>>(), ["live:mat.a"]);
    t.floats.insert("mat.a", 0.125);
    let other = specialize(&g, &[out], &t).unwrap();
    assert_eq!(leaves(&other), ["live:mat.a", "live:mat.b"]);
    assert_ne!(v.key("spirv"), other.key("spirv"));
    // One is not folded: the rule is zero only.
    t.floats.insert("mat.a", 1.0);
    assert_eq!(leaves(&specialize(&g, &[out], &t).unwrap()), ["live:mat.a", "live:mat.b"]);
}

#[test]
fn a_value_that_the_add_on_controls_stays_an_input_at_zero() {
    let mut g = Graph::new();
    let wear = g.leaf(Kind::F, "instance.wear");
    let a = g.leaf(Kind::F, "mat.a");
    let out = g.op(ScalarOp::Max, &[wear, a]);
    let mut t = Table::default();
    t.floats.extend([("instance.wear", 0.0), ("mat.a", 0.5)]);
    let v = specialize(&g, &[out], &t).unwrap();
    assert_eq!(leaves(&v), ["live:instance.wear", "live:mat.a"]);
    assert_eq!(v.live["live:instance.wear"].value, Some(0.0));
    assert!(v.folded.is_empty());
}

/// `half(select(index == 1, entry1, entry0) >> 16)`: the index is structural,
/// and then the entry is a plain packed field.
#[test]
fn a_word_that_a_structural_index_selects_is_live_after_the_selection() {
    let mut g = Graph::new();
    let index = g.leaf(Kind::I, "mat.index");
    let one = g.int(1);
    let first = g.op(ScalarOp::IEq, &[index, one]);
    let (e0, e1) = (g.leaf(Kind::I, "palette.entry0"), g.leaf(Kind::I, "palette.entry1"));
    let entry = g.select(first, e1, e0);
    let sixteen = g.int(16);
    let top = g.op(ScalarOp::Shr, &[entry, sixteen]);
    let gloss = g.op(ScalarOp::Half, &[top]);
    let mut t = Table::default();
    t.words.insert("mat.index", 1);
    let v = specialize(&g, &[gloss], &t).unwrap();
    assert_eq!(v.structural, BTreeMap::from([("mat.index".to_owned(), 1)]));
    assert_eq!(leaves(&v), ["live:palette.entry1[16:16]"]);
    // The palette has no value here: the material connects it.
    let live = &v.live["live:palette.entry1[16:16]"];
    assert_eq!(live.value, None);
    assert_eq!(live.live.class, LiveClass::Palette { entry: 1, part: PalettePart::Gloss });
}

#[test]
fn a_material_value_that_is_missing_is_refused_by_name() {
    let (g, roots) = switch_graph();
    let mut t = Table::default();
    t.floats.extend([("mat.a", 0.25), ("mat.b", 0.5)]);
    let no_word = specialize(&g, &roots, &t).unwrap_err();
    assert_eq!(no_word, Error::Unsupported("input without a value: mat.word".into()));
    t.words.insert("mat.word", 2);
    t.floats.remove("mat.a");
    let no_float = specialize(&g, &roots, &t).unwrap_err();
    assert_eq!(no_float, Error::Unsupported("input without a value: mat.a".into()));
}

/// A material that knows why it has no value for a leaf (a texture matrix
/// that moves by a random offset) gives that reason in the refusal, for a
/// float and for an integer word, so the export can name its cause.
#[test]
fn a_missing_value_with_a_known_reason_is_refused_with_the_reason() {
    let (g, roots) = switch_graph();
    let mut t = Table::default();
    t.floats.extend([("mat.a", 0.25), ("mat.b", 0.5)]);
    t.no_value.extend([("mat.word", "invented reason w"), ("mat.a", "invented reason a")]);
    let no_word = specialize(&g, &roots, &t).unwrap_err();
    assert_eq!(no_word, Error::Unsupported("input without a value: mat.word: invented reason w".into()));
    t.words.insert("mat.word", 2);
    t.floats.remove("mat.a");
    let no_float = specialize(&g, &roots, &t).unwrap_err();
    assert_eq!(no_float, Error::Unsupported("input without a value: mat.a: invented reason a".into()));
}

#[test]
fn a_mesh_value_stays_an_input_and_cannot_go_into_integer_logic() {
    let mut g = Graph::new();
    let u = g.leaf(Kind::F, "mesh.uv.x");
    let a = g.leaf(Kind::F, "mat.a");
    let out = g.op(ScalarOp::Mul, &[u, a]);
    let mut t = Table::default();
    t.floats.insert("mat.a", 2.0);
    let v = specialize(&g, &[out], &t).unwrap();
    assert_eq!(leaves(&v), ["mesh.uv.x", "live:mat.a"]);
    assert!(!v.live.contains_key("mesh.uv.x"));

    let id = g.leaf(Kind::I, "mesh.id");
    let one = g.int(1);
    let is_one = g.op(ScalarOp::IEq, &[id, one]);
    let out = g.select(is_one, u, a);
    let err = specialize(&g, &[out], &t).unwrap_err();
    assert_eq!(err, Error::Unsupported("mesh or view input in integer logic: mesh.id".into()));
    // A view value with a constant of the table (`Eye`: `g_RenderFeatureFlags`)
    // folds as a material word does.
    t.view.insert("mesh.id", 1.0);
    let v = specialize(&g, &[out], &t).unwrap();
    assert_eq!(leaves(&v), ["mesh.uv.x"]);
}

/// `flag == 1 ? float(missing * 3) : a`
fn switched_integer_graph(missing: &str) -> (Graph, Vec<NodeId>) {
    let mut g = Graph::new();
    let flag = g.leaf(Kind::I, "mat.flag");
    let one = g.int(1);
    let on = g.op(ScalarOp::IEq, &[flag, one]);
    let word = g.leaf(Kind::I, missing);
    let three = g.int(3);
    let tripled = g.op(ScalarOp::IMul, &[word, three]);
    let tripled = g.op(ScalarOp::U2F, &[tripled]);
    let a = g.leaf(Kind::F, "mat.a");
    let out = g.select(on, tripled, a);
    (g, vec![out])
}

/// `flag` and the integer with no value are found in the same round. The
/// value of `flag` decides if the other one is read at all.
#[test]
fn an_integer_without_a_value_is_refused_only_if_it_is_still_read() {
    for (missing, reason) in [
        ("mat.missing", "input without a value: mat.missing"),
        ("mesh.missing", "mesh or view input in integer logic: mesh.missing"),
    ] {
        let (g, roots) = switched_integer_graph(missing);
        let mut t = Table::default();
        t.floats.insert("mat.a", 0.5);
        t.words.insert("mat.flag", 0);
        let v = specialize(&g, &roots, &t).unwrap();
        assert_eq!(leaves(&v), ["live:mat.a"]);
        assert_eq!(v.structural, BTreeMap::from([("mat.flag".to_owned(), 0)]));
        assert_eq!(run(&v), [0.5]);

        t.words.insert("mat.flag", 1);
        let err = specialize(&g, &roots, &t).unwrap_err();
        assert_eq!(err, Error::Unsupported(reason.into()));
    }
}

/// The word that switches the read off is itself only chosen by a `select`,
/// so only the strict search finds it: `(k ? p : q) == 1` where `k` is a
/// mesh float.
#[test]
fn a_value_of_the_strict_search_can_switch_off_an_integer_without_a_value() {
    let mut g = Graph::new();
    let (u, half) = (g.leaf(Kind::F, "mesh.uv.x"), g.float(0.5));
    let k = g.op(ScalarOp::FLt, &[u, half]);
    let (p, q) = (g.leaf(Kind::I, "mat.p"), g.leaf(Kind::I, "mat.q"));
    let flag = g.select(k, p, q);
    let one = g.int(1);
    let on = g.op(ScalarOp::IEq, &[flag, one]);
    let missing = g.leaf(Kind::I, "mat.missing");
    let three = g.int(3);
    let tripled = g.op(ScalarOp::IMul, &[missing, three]);
    let tripled = g.op(ScalarOp::U2F, &[tripled]);
    let a = g.leaf(Kind::F, "mat.a");
    let out = g.select(on, tripled, a);
    let mut t = Table::default();
    t.floats.insert("mat.a", 0.5);
    t.words.extend([("mat.p", 0), ("mat.q", 0)]);
    let v = specialize(&g, &[out], &t).unwrap();
    assert_eq!(leaves(&v), ["live:mat.a"]);

    t.words.insert("mat.q", 1);
    let err = specialize(&g, &[out], &t).unwrap_err();
    assert_eq!(err, Error::Unsupported("input without a value: mat.missing".into()));
}

#[test]
fn a_palette_word_in_integer_logic_is_refused() {
    let mut g = Graph::new();
    let entry = g.leaf(Kind::I, "palette.entry0");
    let one = g.int(1);
    let flag = g.op(ScalarOp::IEq, &[entry, one]);
    let (a, b) = (g.leaf(Kind::F, "mat.a"), g.leaf(Kind::F, "mat.b"));
    let out = g.select(flag, a, b);
    let mut t = Table::default();
    t.floats.extend([("mat.a", 0.25), ("mat.b", 0.5)]);
    let err = specialize(&g, &[out], &t).unwrap_err();
    assert_eq!(err, Error::Unsupported("input without a value: palette.entry0".into()));
}

#[test]
fn a_texture_that_is_a_constant_for_the_material_folds_and_is_part_of_the_key() {
    let mut g = Graph::new();
    let (u, v) = (g.leaf(Kind::F, "mesh.uv.x"), g.leaf(Kind::F, "mesh.uv.y"));
    let read = TexRead { image: "mask".into(), sampler: "wrap".into(), mode: TexMode::Auto, coords: 2 };
    let tex = g.tex(read, &[u, v], None);
    let red = g.tex_channel(tex, 0);
    let a = g.leaf(Kind::F, "mat.a");
    let out = g.op(ScalarOp::Mul, &[red, a]);
    let mut t = Table::default();
    t.floats.insert("mat.a", 0.5);
    let sampled = specialize(&g, &[out], &t).unwrap();
    // The stand-in texture gives 0.25 in the first channel.
    assert_eq!(run(&sampled), [0.125]);
    assert!(sampled.constant_textures.is_empty());

    t.textures.insert("mask", [1.0, 1.0, 1.0, 1.0]);
    let constant = specialize(&g, &[out], &t).unwrap();
    assert_eq!(leaves(&constant), ["live:mat.a"]);
    assert_eq!(constant.constant_textures.keys().collect::<Vec<_>>(), ["mask"]);
    assert_ne!(sampled.key("spirv"), constant.key("spirv"));
}

#[test]
fn an_input_whose_last_use_folds_away_is_not_an_input() {
    let mut g = Graph::new();
    let (a, b) = (g.leaf(Kind::F, "mat.a"), g.leaf(Kind::F, "mat.b"));
    let out = g.op(ScalarOp::Mul, &[a, b]);
    let mut t = Table::default();
    t.floats.extend([("mat.a", 0.5), ("mat.b", 0.0)]);
    let v = specialize(&g, &[out], &t).unwrap();
    assert!(v.live.is_empty(), "{:?}", v.live.keys());
    assert_eq!(run(&v), [0.0]);
}

/// `scale * (word & 0xFF) / 255 * amount`, where `amount` is 0: the other two
/// factors have no value, and no use after the fold.
#[test]
fn an_input_without_a_value_is_refused_only_if_it_is_still_read() {
    let mut g = Graph::new();
    let scale = g.leaf(Kind::F, "mat.scale");
    let word = g.leaf(Kind::I, "mat.word");
    let mask = g.int(0xFF);
    let byte = g.op(ScalarOp::BAnd, &[word, mask]);
    let byte = g.op(ScalarOp::U2F, &[byte]);
    let unit = g.float(1.0 / 255.0);
    let fraction = g.op(ScalarOp::Mul, &[byte, unit]);
    let amount = g.leaf(Kind::F, "mat.amount");
    let scaled = g.op(ScalarOp::Mul, &[scale, fraction]);
    let out = g.op(ScalarOp::Mul, &[scaled, amount]);
    let mut t = Table::default();
    t.floats.insert("mat.amount", 0.0);
    let v = specialize(&g, &[out], &t).unwrap();
    assert!(v.live.is_empty());
    assert_eq!(run(&v), [0.0]);

    t.floats.insert("mat.amount", 0.5);
    let err = specialize(&g, &[out], &t).unwrap_err();
    assert_eq!(err, Error::Unsupported("input without a value: mat.scale".into()));
    t.floats.insert("mat.scale", 2.0);
    let err = specialize(&g, &[out], &t).unwrap_err();
    assert_eq!(err, Error::Unsupported("input without a value: mat.word".into()));
}

/// Blender has no screen derivative. A family whose table assumes a value
/// for each one gets a constant in its place; with no such value the
/// derivative stays (and the tidy pass refuses it).
#[test]
fn a_screen_derivative_is_the_assumed_value_of_the_table() {
    use starbreaker_shadergraph::graph::Deriv;
    let mut g = Graph::new();
    let u = g.leaf(Kind::F, "mesh.u");
    let (dx, dy) = (g.deriv(Deriv::Dx, u), g.deriv(Deriv::Dy, u));
    let ratio = g.op(ScalarOp::Div, &[dx, dy]);
    let a = g.leaf(Kind::F, "mat.a");
    let out = g.op(ScalarOp::Mul, &[ratio, a]);
    let mut t = Table::default();
    t.floats.insert("mat.a", 0.25);
    let kept = specialize(&g, &[out], &t).unwrap();
    assert!(kept.graph.live(&kept.roots).iter().any(|&n| matches!(kept.graph.node(n).op, Op::Deriv(_))));
    t.derivative = Some(1.0);
    let assumed = specialize(&g, &[out], &t).unwrap();
    assert!(!assumed.graph.live(&assumed.roots).iter().any(|&n| matches!(assumed.graph.node(n).op, Op::Deriv(_))));
    assert_eq!(run(&assumed), [0.25]);
}

/// The screen derivatives of a position input are the tangent frame of the
/// surface when the binding names an input for them, so that
/// `cross(ddy(p), ddx(p))` is not a zero vector. Each is that input times the
/// assumed value; a derivative with no input keeps the assumed value.
#[test]
fn a_screen_derivative_of_an_input_with_a_frame_is_that_input_times_the_assumed_value() {
    use starbreaker_shadergraph::graph::Deriv;
    let mut g = Graph::new();
    let p = g.leaf(Kind::F, "mesh.p");
    let (dx, dy) = (g.deriv(Deriv::Dx, p), g.deriv(Deriv::Dy, p));
    let width = g.deriv(Deriv::Width, p);
    let sum = g.op(ScalarOp::Add, &[dx, dy]);
    let out = g.op(ScalarOp::Add, &[sum, width]);
    let mut t = Table { derivative: Some(2.0), ..Table::default() };
    t.derivative_inputs.insert(("mesh.p", true), "mesh.t");
    t.derivative_inputs.insert(("mesh.p", false), "mesh.b");
    let v = specialize(&g, &[out], &t).unwrap();
    let found = leaves(&v);
    assert!(found.contains(&"mesh.t".to_owned()) && found.contains(&"mesh.b".to_owned()), "{found:?}");
    assert!(!v.graph.live(&v.roots).iter().any(|&n| matches!(v.graph.node(n).op, Op::Deriv(_))));
    // Each mesh leaf is 0.5: 0.5 * 2 + 0.5 * 2 + 2.
    assert_eq!(run(&v), [4.0]);
}

/// With no assumed value, a screen derivative that has an input (a mesh
/// step, WOR-1219) is that input itself, and one with no input stays in the
/// graph: it is never a constant.
#[test]
fn a_screen_derivative_with_an_input_and_no_assumed_value_is_the_input() {
    use starbreaker_shadergraph::graph::Deriv;
    let mut g = Graph::new();
    let (p, q) = (g.leaf(Kind::F, "mesh.p"), g.leaf(Kind::F, "mesh.q"));
    let (dx, dy) = (g.deriv(Deriv::Dx, p), g.deriv(Deriv::Dy, p));
    let mapped = g.op(ScalarOp::Add, &[dx, dy]);
    let mut t = Table::default();
    t.derivative_inputs.insert(("mesh.p", true), "mesh.step_x");
    t.derivative_inputs.insert(("mesh.p", false), "mesh.step_y");
    let v = specialize(&g, &[mapped], &t).unwrap();
    assert_eq!(leaves(&v), ["mesh.step_x", "mesh.step_y"]);
    // Each mesh leaf is 0.5, with no factor.
    assert_eq!(run(&v), [1.0]);
    let unmapped = g.deriv(Deriv::Dx, q);
    let kept = specialize(&g, &[unmapped], &t).unwrap();
    assert!(kept.graph.live(&kept.roots).iter().any(|&n| matches!(kept.graph.node(n).op, Op::Deriv(_))));
}

/// HairPBR's mip level reads `ddx(uv * size)` (WOR-2102). With a pixel
/// derivative of the UV input, the derivative follows the chain rule through
/// the linear operations: `size * uv_pixel_x`, with no assumed value. A
/// derivative of an expression with any other input keeps the old rule.
#[test]
fn a_pixel_derivative_follows_the_chain_rule_through_linear_operations() {
    use starbreaker_shadergraph::graph::Deriv;
    let mut g = Graph::new();
    let (u, p) = (g.leaf(Kind::F, "mesh.u"), g.leaf(Kind::F, "mesh.p"));
    let size = g.leaf(Kind::F, "mat.size");
    let offset = g.float(0.25);
    let height = g.leaf(Kind::F, "mat.height");
    let size = g.op(ScalarOp::Max, &[size, height]);
    let scaled = g.op(ScalarOp::Mul, &[u, size]);
    let shifted = g.op(ScalarOp::Add, &[scaled, offset]);
    let (dx, dy) = (g.deriv(Deriv::Dx, shifted), g.deriv(Deriv::Dy, shifted));
    let width = g.deriv(Deriv::Width, shifted);
    let sum = g.op(ScalarOp::Add, &[dx, dy]);
    let out = g.op(ScalarOp::Add, &[sum, width]);
    let mut t = Table { derivative: Some(0.5), ..Table::default() };
    t.floats.extend([("mat.size", 4096.0), ("mat.height", 1024.0)]);
    t.pixel_inputs.insert(("mesh.u", true), "mesh.u_px");
    t.pixel_inputs.insert(("mesh.u", false), "mesh.u_py");
    let v = specialize(&g, &[out], &t).unwrap();
    // The material value stays a live input of the graph.
    assert_eq!(leaves(&v), ["live:mat.size", "live:mat.height", "mesh.u_px", "mesh.u_py"]);
    assert!(!v.graph.live(&v.roots).iter().any(|&n| matches!(v.graph.node(n).op, Op::Deriv(_))));
    // Each mesh leaf is 0.5: 4096 * (0.5 + 0.5) + 4096 * (|0.5| + |0.5|).
    assert_eq!(run(&v), [8192.0]);

    // `p` has no pixel derivative: the product with it takes the old rule.
    let mixed = g.op(ScalarOp::Mul, &[u, p]);
    let dmixed = g.deriv(Deriv::Dx, mixed);
    let v = specialize(&g, &[dmixed], &t).unwrap();
    assert!(leaves(&v).iter().all(|l| l.starts_with("live:")), "{:?}", leaves(&v));
    assert_eq!(run(&v), [0.5]);
}

/// The game samples HairPBR's card opacity at the mip level of the pixel
/// (WOR-2664). With a pixel derivative of each coordinate and a known texture
/// size, an implicit read gets that level as graph arithmetic: a footprint
/// level, relative to a texture one texel wide, with the height as a ratio.
/// The key records the ratio. With no size, or no pixel derivative, the read
/// keeps its implicit level.
#[test]
fn an_implicit_read_with_pixel_derivatives_gets_its_footprint_level() {
    let mut g = Graph::new();
    let (u, v) = (g.leaf(Kind::F, "mesh.u"), g.leaf(Kind::F, "mesh.v"));
    let read = TexRead { image: "mask".into(), sampler: "wrap".into(), mode: TexMode::Auto, coords: 2 };
    let tex = g.tex(read, &[u, v], None);
    let out = g.tex_channel(tex, 0);
    let mut t = Table::default();
    t.pixel_inputs.extend([
        (("mesh.u", true), "mesh.u_px"),
        (("mesh.u", false), "mesh.u_py"),
        (("mesh.v", true), "mesh.v_px"),
        (("mesh.v", false), "mesh.v_py"),
    ]);
    let read_of = |v: &Variant| {
        v.graph
            .live(&v.roots)
            .into_iter()
            .find_map(|n| match &v.graph.node(n).op {
                Op::Tex(read) => Some((read.mode, v.graph.node(n).args.clone())),
                _ => None,
            })
            .unwrap()
    };
    // No size: the read stays implicit.
    let implicit = specialize(&g, &[out], &t).unwrap();
    assert_eq!(read_of(&implicit), (TexMode::Auto, read_of(&implicit).1[..2].to_vec()));

    t.words.extend([("size(mask).x", 4096), ("size(mask).y", 2048)]);
    let wide = specialize(&g, &[out], &t).unwrap();
    let (mode, args) = read_of(&wide);
    assert_eq!(mode, TexMode::Footprint);
    assert_eq!(args.len(), 3);
    // Each pixel derivative is 0.5 and the ratio 0.5: 0.5 * log2(0.25 + 0.0625).
    let level = f32::from_bits(wide.graph.evaluate(&[args[2]], &mut Values(&BTreeMap::new()))[0]);
    assert!((level - 0.5 * 0.3125f32.log2()).abs() < 1e-6, "{level}");
    let found = leaves(&wide);
    assert!(["mesh.u_px", "mesh.u_py", "mesh.v_px", "mesh.v_py"].iter().all(|l| found.contains(&l.to_string())), "{found:?}");

    t.words.insert("size(mask).y", 4096);
    let square = specialize(&g, &[out], &t).unwrap();
    assert_ne!(wide.key("spirv"), square.key("spirv"));
    // The width alone does not change the graph: the reader adds its log2.
    t.words.extend([("size(mask).x", 1024), ("size(mask).y", 1024)]);
    assert_eq!(square.key("spirv"), specialize(&g, &[out], &t).unwrap().key("spirv"));

    t.pixel_inputs.remove(&("mesh.v", false));
    assert_eq!(read_of(&specialize(&g, &[out], &t).unwrap()).0, TexMode::Auto);
}

/// `mask.SampleBias(uv, bias)`: the GPU adds the bias to the implicit level,
/// so the footprint level is the implicit level plus the bias (the HairPBR
/// card opacity read with a view-angle bias, WOR-2664).
#[test]
fn a_bias_read_with_pixel_derivatives_gets_its_footprint_level_plus_the_bias() {
    let mut g = Graph::new();
    let (u, v) = (g.leaf(Kind::F, "mesh.u"), g.leaf(Kind::F, "mesh.v"));
    let bias = g.leaf(Kind::F, "mat.bias");
    let read = TexRead { image: "mask".into(), sampler: "wrap".into(), mode: TexMode::Bias, coords: 2 };
    let tex = g.tex(read, &[u, v], Some(bias));
    let out = g.tex_channel(tex, 0);
    let mut t = Table::default();
    t.pixel_inputs.extend([
        (("mesh.u", true), "mesh.u_px"),
        (("mesh.u", false), "mesh.u_py"),
        (("mesh.v", true), "mesh.v_px"),
        (("mesh.v", false), "mesh.v_py"),
    ]);
    t.words.extend([("size(mask).x", 4096), ("size(mask).y", 4096)]);
    t.floats.insert("mat.bias", -1.5);
    let variant = specialize(&g, &[out], &t).unwrap();
    let (mode, args) = variant
        .graph
        .live(&variant.roots)
        .into_iter()
        .find_map(|n| match &variant.graph.node(n).op {
            Op::Tex(read) => Some((read.mode, variant.graph.node(n).args.clone())),
            _ => None,
        })
        .unwrap();
    assert_eq!(mode, TexMode::Footprint);
    assert_eq!(args.len(), 3);
    // Pixel derivatives 0.5, ratio 1: 0.5 * log2(0.25 + 0.25) = -0.5; plus the bias.
    let inputs = BTreeMap::from([("live:mat.bias".to_owned(), -1.5f32)]);
    let level = f32::from_bits(variant.graph.evaluate(&[args[2]], &mut Values(&inputs))[0]);
    assert!((level - (-0.5 - 1.5)).abs() < 1e-6, "{level}");
}

/// `arr[u, v, (ids >> 8) & 0xFF].r * a`: the index of the image array is a
/// constant, and the read becomes a 2-D read of the image of that element.
#[test]
fn an_index_into_an_image_array_is_a_constant_and_the_read_is_of_its_image() {
    let mut g = Graph::new();
    let (u, v) = (g.leaf(Kind::F, "mesh.uv.x"), g.leaf(Kind::F, "mesh.uv.y"));
    let ids = g.leaf(Kind::I, "mat.ids");
    let (eight, mask) = (g.int(8), g.int(0xFF));
    let id = g.op(ScalarOp::Shr, &[ids, eight]);
    let id = g.op(ScalarOp::BAnd, &[id, mask]);
    let layer = g.op(ScalarOp::U2F, &[id]);
    let read = TexRead { image: "arr".into(), sampler: "wrap".into(), mode: TexMode::Auto, coords: 3 };
    let tex = g.tex(read, &[u, v, layer], None);
    let red = g.tex_channel(tex, 0);
    let a = g.leaf(Kind::F, "mat.a");
    let out = g.op(ScalarOp::Mul, &[red, a]);
    let mut t = Table::default();
    t.floats.insert("mat.a", 0.5);
    t.words.insert("mat.ids", 0x0303_0303);
    t.indices.push("mat.ids");
    t.arrays.insert(("arr", 3), "Wear_Diffuse");
    let variant = specialize(&g, &[out], &t).unwrap();
    assert_eq!(variant.structural, BTreeMap::from([("mat.ids[8:8]".to_owned(), 3)]));
    assert_eq!(leaves(&variant), ["mesh.uv.x", "mesh.uv.y", "live:mat.a"]);
    let reads: Vec<(String, u8)> = variant
        .graph
        .live(&variant.roots)
        .iter()
        .filter_map(|&n| match &variant.graph.node(n).op {
            Op::Tex(read) => Some((read.image.clone(), read.coords)),
            _ => None,
        })
        .collect();
    assert_eq!(reads, [("Wear_Diffuse".to_owned(), 2)]);
    // A texture that is a constant for the material is found by the image of the element.
    t.textures.insert("Wear_Diffuse", [1.0, 1.0, 1.0, 1.0]);
    let constant = specialize(&g, &[out], &t).unwrap();
    assert_eq!(constant.constant_textures.keys().collect::<Vec<_>>(), ["Wear_Diffuse"]);
    assert_eq!(run(&constant), [0.5]);
    // An element with no image is refused by the writer later: the read stays as it is.
    t.arrays.clear();
    let kept = specialize(&g, &[out], &t).unwrap();
    assert!(kept.graph.live(&kept.roots).iter().any(|&n| matches!(&kept.graph.node(n).op, Op::Tex(r) if r.coords == 3)));
}

/// `half(uint(pair) >> 16)`: a member that the shader declares as a float
/// and converts to an integer holds a packed word. It is that word.
#[test]
fn a_float_member_that_holds_a_packed_word_is_that_word() {
    let mut g = Graph::new();
    let pair = g.leaf(Kind::F, "mat.pair");
    let word = g.op(ScalarOp::F2U, &[pair]);
    let sixteen = g.int(16);
    let top = g.op(ScalarOp::Shr, &[word, sixteen]);
    let high = g.op(ScalarOp::Half, &[top]);
    let mut t = Table::default();
    // The half float 1.5 in the high half.
    t.words.insert("mat.pair", 0x3E00_0000);
    t.packed.push("mat.pair");
    let v = specialize(&g, &[high], &t).unwrap();
    assert_eq!(leaves(&v), ["live:mat.pair[16:16]"]);
    assert_eq!(run(&v), [1.5]);
    // Another float that the shader converts to an integer stays as it is.
    t.packed.clear();
    t.floats.insert("mat.pair", 2.0);
    let other = specialize(&g, &[high], &t).unwrap();
    assert_eq!(leaves(&other), ["live:mat.pair"]);
}

/// `U2F((asuint(info.x) >> 8) & 0xFF) * (1/255)`: a float member that the
/// shader reads by its bits is the integer word with the same name, and its
/// field takes the word rules.
#[test]
fn a_float_leaf_that_is_a_packed_word_read_by_its_bits_is_that_word() {
    let mut g = Graph::new();
    let info = g.leaf(Kind::F, "cb.Massive[*].matInfo.x");
    let word = g.op(ScalarOp::F2Bits, &[info]);
    let (shift, mask) = (g.int(8), g.int(0xFF));
    let hi = g.op(ScalarOp::Shr, &[word, shift]);
    let byte = g.op(ScalarOp::BAnd, &[hi, mask]);
    let as_float = g.op(ScalarOp::U2F, &[byte]);
    let scale = g.float(1.0 / 255.0);
    let unorm = g.op(ScalarOp::Mul, &[as_float, scale]);
    let mut t = Table::default();
    t.packed_words.push("cb.Massive[*].matInfo.x");
    // The word is zero: the field is a constant and the root folds.
    t.words.insert("cb.Massive[*].matInfo.x", 0);
    let v = specialize(&g, &[unorm], &t).unwrap();
    assert!(leaves(&v).is_empty());
    assert_eq!(v.folded.keys().collect::<Vec<_>>(), ["live:cb.Massive[*].matInfo[8:8].x"]);
    assert_eq!(run(&v), [0.0]);
    // The field of a word with a value is a live float named by the field.
    t.words.insert("cb.Massive[*].matInfo.x", 0x8000);
    let live = specialize(&g, &[unorm], &t).unwrap();
    assert_eq!(leaves(&live), ["live:cb.Massive[*].matInfo[8:8].x"]);
    assert_eq!(run(&live), [128.0 / 255.0]);
    // Not a packed word: the float leaf has no value of the table and is refused.
    t.packed_words.clear();
    let refused = specialize(&g, &[unorm], &t).unwrap_err();
    assert_eq!(refused, Error::Unsupported("input without a value: cb.Massive[*].matInfo.x".into()));
}

/// `asuint(index) != 0 ? a : b`: a packed word that the shader reads by its
/// bits in integer logic (the palette index `vtData.y` of a massive
/// instance) is a structural value, as an integer word is.
#[test]
fn a_packed_word_read_by_its_bits_in_integer_logic_is_a_constant() {
    let mut g = Graph::new();
    let index = g.leaf(Kind::F, "cb.Massive[*].vtData.y");
    let word = g.op(ScalarOp::F2Bits, &[index]);
    let zero = g.int(0);
    let set = g.op(ScalarOp::INe, &[word, zero]);
    let (a, b) = (g.leaf(Kind::F, "mat.a"), g.leaf(Kind::F, "mat.b"));
    let out = g.select(set, a, b);
    let mut t = Table::default();
    t.floats.extend([("mat.a", 0.25), ("mat.b", 0.5)]);
    t.packed_words.push("cb.Massive[*].vtData.y");
    t.words.insert("cb.Massive[*].vtData.y", 1);
    let v = specialize(&g, &[out], &t).unwrap();
    assert_eq!(v.structural, BTreeMap::from([("cb.Massive[*].vtData.y".to_owned(), 1)]));
    assert_eq!(leaves(&v), ["live:mat.a"]);
    assert_eq!(run(&v), [0.25]);
}

/// `(asuint(word) & mask) != 0 ? a : b`: a flag bit of a packed word is a
/// constant too (the planet switch `g_PlanetParams.x & 1`, WOR-4771).
#[test]
fn a_flag_bit_of_a_packed_word_is_a_constant() {
    for (mask, word) in [(1, 1), (8, 0x3C00_0008)] {
        let mut g = Graph::new();
        let float = g.leaf(Kind::F, "cb.word");
        let bits = g.op(ScalarOp::F2Bits, &[float]);
        let (mask, zero) = (g.int(mask), g.int(0));
        let flag = g.op(ScalarOp::BAnd, &[bits, mask]);
        let set = g.op(ScalarOp::INe, &[flag, zero]);
        let (a, b) = (g.leaf(Kind::F, "mat.a"), g.leaf(Kind::F, "mat.b"));
        let out = g.select(set, a, b);
        let mut t = Table::default();
        t.floats.extend([("mat.a", 0.25), ("mat.b", 0.5)]);
        t.packed_words.push("cb.word");
        t.words.insert("cb.word", word);
        assert_eq!(run(&specialize(&g, &[out], &t).unwrap()), [0.25]);
        t.words.insert("cb.word", 0);
        assert_eq!(run(&specialize(&g, &[out], &t).unwrap()), [0.5]);
    }
}

/// `(word & 8) != 0 ? a : b` with a half float in the high bits: only the
/// flag bit is a constant, so the materials share the key whatever the half.
#[test]
fn a_flag_bit_that_the_shader_masks_is_a_constant_alone() {
    let mut g = Graph::new();
    let word = g.leaf(Kind::I, "mat.word");
    let (eight, zero) = (g.int(8), g.int(0));
    let flag = g.op(ScalarOp::BAnd, &[word, eight]);
    let set = g.op(ScalarOp::INe, &[flag, zero]);
    let (a, b) = (g.leaf(Kind::F, "mat.a"), g.leaf(Kind::F, "mat.b"));
    let chosen = g.select(set, a, b);
    let sixteen = g.int(16);
    let top = g.op(ScalarOp::Shr, &[word, sixteen]);
    let half = g.op(ScalarOp::Half, &[top]);
    let out = g.op(ScalarOp::Mul, &[chosen, half]);
    let mut t = Table::default();
    t.floats.extend([("mat.a", 0.25), ("mat.b", 0.5)]);
    t.words.insert("mat.word", 0x3C00_0008);
    let one = specialize(&g, &[out], &t).unwrap();
    assert_eq!(one.structural, BTreeMap::from([("mat.word[3:1]".to_owned(), 1)]));
    assert_eq!(run(&one), [0.25]);
    t.words.insert("mat.word", 0x4000_000A);
    let two = specialize(&g, &[out], &t).unwrap();
    assert_eq!(one.key("spirv"), two.key("spirv"));
    assert_eq!(run(&two), [0.5]);
}

/// A screen: the UI image times the glow of the material plus the glow of
/// the instance, as `DisplayScreen` writes its emission.
fn screen_graph() -> (Graph, Vec<NodeId>) {
    let mut g = Graph::new();
    let (u, v) = (g.leaf(Kind::F, "mesh.u"), g.leaf(Kind::F, "mesh.v"));
    let read = TexRead { image: "ui".into(), sampler: "wrap".into(), mode: TexMode::Auto, coords: 2 };
    let tex = g.tex(read, &[u, v], None);
    let red = g.tex_channel(tex, 0);
    let (glow, instance) = (g.leaf(Kind::F, "mat.glow"), g.leaf(Kind::F, "mat.instance_glow"));
    let strength = g.op(ScalarOp::Add, &[glow, instance]);
    let out = g.op(ScalarOp::Mul, &[red, strength]);
    (g, vec![out])
}

#[test]
fn a_screen_with_no_glow_emits_nothing_with_the_values_of_its_material() {
    let (g, roots) = screen_graph();
    let mut t = Table::default();
    t.floats.extend([("mat.glow", 0.0), ("mat.instance_glow", 0.0)]);
    // Both values fold: the emission is the constant 0.
    let v = specialize(&g, &roots, &t).unwrap();
    assert!(!v.emits(&v.roots, 16));
    t.floats.insert("mat.glow", 0.5);
    let v = specialize(&g, &roots, &t).unwrap();
    assert!(v.emits(&v.roots, 16));
}

#[test]
fn an_input_that_the_add_on_controls_emits_with_its_value_in_the_material() {
    // `instance.wear` stays an input at 0 (the add-on controls it), so the
    // graph is not the constant 0. With the value of the material it is.
    let mut g = Graph::new();
    let (u, v) = (g.leaf(Kind::F, "mesh.u"), g.leaf(Kind::F, "mesh.v"));
    let read = TexRead { image: "ui".into(), sampler: "wrap".into(), mode: TexMode::Auto, coords: 2 };
    let tex = g.tex(read, &[u, v], None);
    let red = g.tex_channel(tex, 0);
    let glow = g.leaf(Kind::F, "instance.wear");
    let out = g.op(ScalarOp::Mul, &[red, glow]);
    let mut t = Table::default();
    t.floats.insert("instance.wear", 0.0);
    let v = specialize(&g, &[out], &t).unwrap();
    assert_eq!(v.live["live:instance.wear"].value, Some(0.0));
    assert!(!v.emits(&v.roots, 16));
    t.floats.insert("instance.wear", 2.0);
    let v = specialize(&g, &[out], &t).unwrap();
    assert!(v.emits(&v.roots, 16));
}
