//! Target channels that no surface value reads must not refuse a material
//! (WOR-4304), and those that one reads must. Synthetic SPIR-V goes through the
//! real path: the cache reader, the translation, the checks and `specialized`.
//! All shader values are arbitrary test data.

use rspirv::binary::Assemble;
use rspirv::dr::{Builder, Operand};
use rspirv::spirv::{
    AddressingModel, Capability, Decoration, ExecutionModel, FunctionControl, GlslStd450Op, MemoryModel, SelectionControl, StorageClass, Word,
};
use starbreaker_shadergraph::difftest::RandomInputs;
use starbreaker_shadergraph::tidy::Surface;
use starbreaker_shadergraph::tidy::surface::CHROMA_ZERO;

use super::passes_fixture::{Fixture, PREFERRED, sub, table};
use super::*;

/// The refusal of the input that has no rule, as before WOR-4304.
const REFUSED: &str = "not supported: input without a rule: Missing.x";

/// A pixel shader under construction: float constants, uniforms by name.
struct Shader {
    b: Builder,
    float: Word,
    vec4: Word,
    glsl: Word,
    uniforms: BTreeMap<&'static str, Word>,
    outputs: Vec<Word>,
    main: Word,
}

impl Shader {
    /// `names`: the uniform vectors that the shader can read.
    fn new(names: &[&'static str], targets: usize) -> Self {
        let mut b = Builder::new();
        b.set_version(1, 0);
        b.capability(Capability::Shader);
        let glsl = b.ext_inst_import("GLSL.std.450");
        b.memory_model(AddressingModel::Logical, MemoryModel::GLSL450);
        let void = b.type_void();
        let float = b.type_float(32, None);
        let vec4 = b.type_vector(float, 4);
        let uniform = b.type_pointer(None, StorageClass::Uniform, vec4);
        let uniforms = names
            .iter()
            .map(|&name| {
                let v = b.variable(uniform, None, StorageClass::Uniform, None);
                b.name(v, name);
                (name, v)
            })
            .collect();
        let output = b.type_pointer(None, StorageClass::Output, vec4);
        let outputs = (0..targets)
            .map(|n| {
                let out = b.variable(output, None, StorageClass::Output, None);
                b.name(out, format!("SV_TARGET{n}"));
                b.decorate(out, Decoration::Location, [Operand::LiteralBit32(n as u32)]);
                out
            })
            .collect();
        let fn_ty = b.type_function(void, []);
        let main = b.begin_function(void, None, FunctionControl::NONE, fn_ty).unwrap();
        b.begin_block(None).unwrap();
        Self { b, float, vec4, glsl, uniforms, outputs, main }
    }

    fn constant(&mut self, v: f32) -> Word {
        self.b.constant_bit32(self.float, v.to_bits())
    }

    fn uniform(&mut self, name: &str, channel: u32) -> Word {
        let v = self.b.load(self.vec4, None, self.uniforms[name], None, []).unwrap();
        self.b.composite_extract(self.float, None, v, [channel]).unwrap()
    }

    fn mul(&mut self, x: Word, y: Word) -> Word {
        self.b.f_mul(self.float, None, x, y).unwrap()
    }

    fn add(&mut self, x: Word, y: Word) -> Word {
        self.b.f_add(self.float, None, x, y).unwrap()
    }

    fn write(&mut self, target: usize, channels: [Word; 4]) {
        let v = self.b.composite_construct(self.vec4, None, channels).unwrap();
        self.b.store(self.outputs[target], v, None, []).unwrap();
    }

    /// Discard the pixel where `x` is below a half.
    fn discard_below_half(&mut self, x: Word) {
        let (boolean, half) = (self.b.type_bool(), self.constant(0.5));
        let below = self.b.f_ord_less_than(boolean, None, x, half).unwrap();
        let (kill, rest) = (self.b.id(), self.b.id());
        self.b.selection_merge(rest, SelectionControl::NONE).unwrap();
        self.b.branch_conditional(below, kill, rest, []).unwrap();
        self.b.begin_block(Some(kill)).unwrap();
        self.b.kill().unwrap();
        self.b.begin_block(Some(rest)).unwrap();
    }

    /// The shader as a block of the cache.
    fn block(mut self) -> Vec<u8> {
        self.b.ret().unwrap();
        self.b.end_function().unwrap();
        self.b.entry_point(ExecutionModel::Fragment, self.main, "main", self.outputs);
        let mut block = b"SHCB".to_vec();
        block.extend([0; 24]);
        block.extend(self.b.module().assemble().iter().flat_map(|w| w.to_le_bytes()));
        let size = block.len() as u32;
        block[16..20].copy_from_slice(&size.to_le_bytes());
        block
    }
}

/// A shader that writes the constants `channels`, four for each target, but
/// the uniform with no value to the channel `missing`.
fn constants(channels: &[f32], missing: Option<usize>) -> Vec<u8> {
    let mut s = Shader::new(&["Missing"], channels.len() / 4);
    for (target, four) in channels.chunks(4).enumerate() {
        let ids = std::array::from_fn(|c| match missing == Some(4 * target + c) {
            true => s.uniform("Missing", 0),
            false => s.constant(four[c]),
        });
        s.write(target, ids);
    }
    s.block()
}

fn forward(blend: &str) -> Table {
    let mut t = table();
    t.forward[0].blend = serde_json::from_value(serde_json::json!(blend)).unwrap();
    t
}

fn gbuffer() -> Table {
    Table::parse(
        r#"{
        "family":"Demo", "gbuffer_entry":"PreferredPS", "decal_flag":"DECAL",
        "lighting_models":{"0":"standard"},
        "material_block":"MAT.", "stage_input_prefix":"in.", "view_prefixes":[],
        "palette":{"entries_prefix":"PAL[","words":{}}
    }"#,
    )
    .unwrap()
}

/// A decal material: a relief decal has the relief bit 0x20000000.
fn decal(relief: bool) -> SubMaterial {
    let bit = if relief { r#"MtlFlags="536870912""# } else { "" };
    let xml = format!(r#"<Material Name="synthetic" Shader="Illum" {bit} StringGenMask="%DECAL"/>"#);
    let sub = crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).unwrap().materials.remove(0);
    assert_eq!(relief_decal::is_relief_multiply(&sub), relief);
    sub
}

/// The numbers of the surface that `block` gives the material `sub`.
fn surface(table: &Table, sub: &SubMaterial, block: &[u8]) -> Result<Vec<u32>, String> {
    static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let tag = format!("drawn-{}", COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let ext: [(&str, &[u8]); 2] = [("RunTime.ext", b""), ("Demo.ext", b"Property\n{\nName = %DECAL\nMask = 0x1\n}\n")];
    let mut f = Fixture::new(&tag, &[(PREFERRED, block)], &ext, vec![table.clone()]);
    let prepared = f.graphs.prepare(0, sub)?;
    let shared = &f.graphs.shared;
    let maps = (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
    let (mut variant, _) = shared.specialized(shared.opened()?, 0, sub, &prepared, true, maps.0, maps.1, maps.2)?;
    let cut = prepared.translated.as_ref().as_ref().unwrap().lit.clone();
    let g = &mut variant.graph;
    let surface: Surface = match (prepared.selected.blend, cut) {
        (Some(blend), Some(cut)) => lit::glass(g, &cut, blend, &variant.roots, &[])?,
        (Some(blend), None) => unlit(g, blend, &variant.roots).map_err(|e| e.to_string())?,
        (None, _) => {
            let targets = Targets::from_roots(&variant.roots).map_err(|e| e.to_string())?;
            if sub.decoded_string_gen_mask().tokens.iter().any(|t| t == "DECAL") {
                let (mut surface, _) = blended(g, &targets)?;
                surface.alpha = relief_decal::own_opacity(sub, &targets).or(surface.alpha);
                surface
            } else {
                standard(g, &targets).map_err(|e| e.to_string())?.0
            }
        }
    };
    Ok(g.evaluate(&surface.roots(), &mut RandomInputs { seed: 0 }))
}

/// The channel is not drawn: with no value for it the material has the
/// surface that it has with a constant there.
fn not_drawn(what: &str, table: &Table, sub: &SubMaterial, channels: &[f32], channel: usize) {
    let without = surface(table, sub, &constants(channels, None)).unwrap();
    assert_eq!(surface(table, sub, &constants(channels, Some(channel))), Ok(without), "{what}");
}

/// The channel is drawn: with no value for it the material is refused.
fn drawn(what: &str, table: &Table, sub: &SubMaterial, channels: &[f32], channel: usize) {
    assert!(surface(table, sub, &constants(channels, None)).is_ok(), "{what}");
    assert_eq!(surface(table, sub, &constants(channels, Some(channel))), Err(REFUSED.to_owned()), "{what}");
}

/// The channels of the G-buffer: target 0 alpha is the lighting model.
fn model(number: u32) -> [f32; 12] {
    let zero = CHROMA_ZERO;
    [0.5, 0.5, 1.0, number as f32 / 255.0, 0.25, 0.375, 0.5, 0.625, 0.75, 0.25, zero, zero]
}
const MODEL: usize = 3;
const ALBEDO_W: usize = 7;
const SPECULAR_Z: usize = 10;
const SPECULAR_W: usize = 11;

#[test]
fn a_gbuffer_channel_that_the_lighting_model_does_not_read_does_not_refuse() {
    let (t, sub) = (gbuffer(), sub());
    for number in [0, 7, 9] {
        not_drawn("no cloth and no coat amount", &t, &sub, &model(number), ALBEDO_W);
    }
    for number in [6, 7, 9, 10] {
        not_drawn("no red chroma of a grey reflectance", &t, &sub, &model(number), SPECULAR_W);
    }
    for number in [6, 7] {
        not_drawn("no blue chroma and no transmittance", &t, &sub, &model(number), SPECULAR_Z);
    }
}

#[test]
fn a_gbuffer_channel_that_the_lighting_model_reads_refuses() {
    let (t, sub) = (gbuffer(), sub());
    for number in [4, 5, 6] {
        drawn("cloth or coat amount, or the share of grass", &t, &sub, &model(number), ALBEDO_W);
    }
    for number in [0, 4, 5] {
        drawn("blue chroma", &t, &sub, &model(number), SPECULAR_Z);
        drawn("red chroma", &t, &sub, &model(number), SPECULAR_W);
    }
    for number in [9, 10] {
        drawn("transmittance", &t, &sub, &model(number), SPECULAR_Z);
    }
    for channel in [ALBEDO_W, SPECULAR_Z, SPECULAR_W] {
        drawn("transmittance colour", &t, &sub, &model(11), channel);
    }
    drawn("the lighting model", &t, &sub, &model(0), MODEL);
}

/// A shader can select the model for each pixel: a channel is drawn if one of
/// the models reads it.
#[test]
fn a_gbuffer_channel_that_one_of_the_selected_models_reads_refuses() {
    let block = |models: [u32; 2], missing: Option<usize>| {
        let mut s = Shader::new(&["Missing", "Pixel"], 3);
        let ids: Vec<Word> = (0..12)
            .map(|c| match c {
                MODEL => {
                    let (x, half, boolean) = (s.uniform("Pixel", 0), s.constant(0.5), s.b.type_bool());
                    let [a, b] = models.map(|m| s.constant(m as f32 / 255.0));
                    let below = s.b.f_ord_less_than(boolean, None, x, half).unwrap();
                    s.b.select(s.float, None, below, a, b).unwrap()
                }
                c if missing == Some(c) => s.uniform("Missing", 0),
                c => s.constant(model(0)[c]),
            })
            .collect();
        for target in 0..3 {
            s.write(target, ids[4 * target..4 * target + 4].try_into().unwrap());
        }
        s.block()
    };
    // The uniform that selects the model is a value of each pixel.
    let mut t = gbuffer();
    t.uniform_sources = serde_json::from_value(serde_json::json!({
        "Pixel.x": {"source": {"camera_right": 0}, "assumed":"assumed: synthetic test"}
    }))
    .unwrap();
    let sub = sub();
    for (models, channel, read) in [
        ([0, 7], ALBEDO_W, false),
        ([0, 4], ALBEDO_W, true),
        ([7, 5], ALBEDO_W, true),
        ([7, 9], SPECULAR_W, false),
        ([0, 9], SPECULAR_W, true),
        ([6, 7], SPECULAR_Z, false),
        ([7, 11], SPECULAR_Z, true),
        ([7, 11], SPECULAR_W, true),
        ([7, 11], ALBEDO_W, true),
        ([7, 9], SPECULAR_Z, true),
        ([7, 0], SPECULAR_Z, true),
    ] {
        let without = surface(&t, &sub, &block(models, None));
        assert!(without.is_ok(), "{models:?}: {without:?}");
        let want = if read { Err(REFUSED.to_owned()) } else { without };
        assert_eq!(surface(&t, &sub, &block(models, Some(channel))), want, "models {models:?}, channel {channel}");
    }
}

#[test]
fn a_blended_decal_needs_only_the_opacity_that_it_draws() {
    let t = gbuffer();
    // The fourth channels are opacities: no lighting model.
    let mut channels = model(0);
    channels[MODEL] = 0.875;
    for relief in [false, true] {
        not_drawn("the opacity of the reflectance", &t, &decal(relief), &channels, SPECULAR_W);
        drawn("the blue chroma proves the reflectance", &t, &decal(relief), &channels, SPECULAR_Z);
    }
    not_drawn("the opacity of the normal", &t, &decal(false), &channels, MODEL);
    drawn("a relief decal has the opacity of its normal", &t, &decal(true), &channels, MODEL);
    drawn("the opacity of the colour", &t, &decal(false), &channels, ALBEDO_W);
}

#[test]
fn an_unlit_pass_needs_only_the_alpha_that_its_blend_uses() {
    let sub = sub();
    let one = [0.25, 0.375, 0.5, 0.625];
    let two = [0.25, 0.375, 0.5, 0.625, 0.75, 0.75, 0.75, 0.875];
    for blend in ["opaque", "additive"] {
        not_drawn(blend, &forward(blend), &sub, &one, 3);
        drawn(blend, &forward(blend), &sub, &one, 0);
    }
    for blend in ["alpha", "premultiplied", "one_src_alpha"] {
        drawn(blend, &forward(blend), &sub, &one, 3);
    }
    for channel in [3, 7] {
        not_drawn("dual source", &forward("dual_source"), &sub, &two, channel);
    }
    for channel in [0, 4] {
        drawn("dual source", &forward("dual_source"), &sub, &two, channel);
    }
    drawn("source 1 alpha", &forward("source1_alpha"), &sub, &two, 7);
}

/// What the alpha or the discard of the lit test shader reads.
#[derive(Clone, Copy, PartialEq)]
enum Reads {
    Constant,
    Light,
    Missing,
}

/// A lit forward pass: one light with a diffuse and a specular term.
fn lit_block(alpha: Reads, discard: Reads) -> Vec<u8> {
    let mut s = Shader::new(&["SyntheticLight", "SynNormal", "SynSpecular", "SynAlbedo", "Missing"], 1);
    let light = s.uniform("SyntheticLight", 0);
    let zero = s.constant(0.0);
    let mut ndl = zero;
    for c in 0..3 {
        let n = s.uniform("SynNormal", c);
        let term = s.mul(light, n);
        ndl = s.add(ndl, term);
    }
    let (glsl, float) = (s.glsl, s.float);
    let call = |s: &mut Shader, op: GlslStd450Op, args: &[Word]| {
        s.b.ext_inst(float, None, glsl, op as u32, args.iter().map(|&a| Operand::IdRef(a))).unwrap()
    };
    let (smoothness, reflectance) = (s.uniform("SynSpecular", 3), s.uniform("SynSpecular", 0));
    let one = s.constant(1.0);
    let rough = s.b.f_sub(float, None, one, smoothness).unwrap();
    let rough = s.mul(rough, rough);
    let specular = s.mul(ndl, rough);
    let specular = s.mul(specular, reflectance);
    let specular = call(&mut s, GlslStd450Op::Exp, &[specular]);
    let diffuse = call(&mut s, GlslStd450Op::FMax, &[ndl, zero]);
    let albedo = s.uniform("SynAlbedo", 0);
    let diffuse = s.mul(diffuse, albedo);
    let colour = s.add(diffuse, specular);
    let value = |s: &mut Shader, reads: Reads| match reads {
        Reads::Constant => s.constant(0.625),
        Reads::Light => light,
        Reads::Missing => s.uniform("Missing", 0),
    };
    let (alpha, cut) = (value(&mut s, alpha), value(&mut s, discard));
    if discard != Reads::Constant {
        s.discard_below_half(cut);
    }
    s.write(0, [colour, colour, colour, alpha]);
    s.block()
}

/// The table of [`lit_block`]: each uniform but the light and `Missing` has a value.
fn lit_table(blend: &str) -> Table {
    let mut t = forward(blend);
    t.lit = Some(
        serde_json::from_value(serde_json::json!({
            "light": ["SyntheticLight"],
            "roles": {
                "normal": [{"with": ["SynNormal"]}],
                "smoothness": [{"with": ["SynSpecular.w"], "without": ["SynSpecular.x"]}],
                "reflectance": [{"with": ["SynSpecular.x"]}]
            }
        }))
        .unwrap(),
    );
    let values = [
        ("SynNormal.x", 0.0),
        ("SynNormal.y", 0.0),
        ("SynNormal.z", 1.0),
        ("SynSpecular.x", 0.25),
        ("SynSpecular.w", 0.75),
        ("SynAlbedo.x", 0.375),
    ];
    t.uniform_sources = values
        .iter()
        .map(|(leaf, v)| {
            let rule = serde_json::json!({"source": {"constant": v}, "assumed": "assumed: synthetic test"});
            ((*leaf).to_owned(), serde_json::from_value(rule).unwrap())
        })
        .collect();
    t
}

#[test]
fn a_lit_pass_needs_the_opacity_only_if_its_blend_uses_it() {
    use Reads::{Constant, Light, Missing};
    const READS_LIGHT: &str = "the opacity or the discard of a lit forward pass reads light";
    let sub = sub();
    for blend in ["opaque", "additive"] {
        let t = lit_table(blend);
        let without = surface(&t, &sub, &lit_block(Constant, Constant));
        assert!(without.is_ok(), "{without:?}");
        assert_eq!(surface(&t, &sub, &lit_block(Missing, Constant)), without, "{blend}");
        assert_eq!(surface(&t, &sub, &lit_block(Light, Constant)), without, "{blend}");
        assert_eq!(surface(&t, &sub, &lit_block(Constant, Light)), Err(READS_LIGHT.to_owned()), "{blend}");
        assert_eq!(surface(&t, &sub, &lit_block(Light, Light)), Err(READS_LIGHT.to_owned()), "{blend}");
        assert_eq!(surface(&t, &sub, &lit_block(Constant, Missing)), Err(REFUSED.to_owned()), "{blend}");
    }
    for blend in ["alpha", "premultiplied", "one_src_alpha"] {
        let t = lit_table(blend);
        assert!(surface(&t, &sub, &lit_block(Constant, Constant)).is_ok(), "{blend}");
        assert_eq!(surface(&t, &sub, &lit_block(Missing, Constant)), Err(REFUSED.to_owned()), "{blend}");
        assert_eq!(surface(&t, &sub, &lit_block(Light, Constant)), Err(READS_LIGHT.to_owned()), "{blend}");
    }
}

/// The three checks before `specialize` (here a value that the engine sets at
/// run time) ask only the drawn channels, with the same text.
#[test]
fn a_run_time_value_in_a_channel_that_is_not_drawn_does_not_refuse() {
    let sub = sub();
    let channels = [0.25, 0.375, 0.5, 0.625];
    let with_rule = |blend: &str| {
        let mut t = forward(blend);
        t.runtime_values.insert("Missing.x".into(), "synthetic test".into());
        t
    };
    not_drawn("additive", &with_rule("additive"), &sub, &channels, 3);
    let refused = surface(&with_rule("alpha"), &sub, &constants(&channels, Some(3)));
    assert_eq!(refused, Err(format!("{}Missing.x (synthetic test)", missing_data::RUNTIME_VALUE)));
}
