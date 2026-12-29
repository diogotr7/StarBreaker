//! A pixel input that the vertex stage makes only from the view angle and the
//! material (WOR-4065): the alpha cut-off that `OpacityViewFalloff` raises on
//! a surface seen from the side. The graph computes it from the `view` inputs.
//!
//! The test shaders have the form of the shader source (`ShadeLib`,
//! `ComputeParallelAlphaClipValue`): `ref + a * step(max_angle, a) * falloff`
//! with `a = 1 - abs(dot(normalize(view), normal))`. Nothing here is from a
//! game shader.

mod common;

use std::collections::BTreeMap;

use common::Frag;
use rspirv::spirv::{GlslStd450Op as Gl, StorageClass};
use starbreaker_shadergraph::Module;
use starbreaker_shadergraph::bind::{Sources, bindings};
use starbreaker_shadergraph::binding::{MaterialValues, Table, TableBinding};
use starbreaker_shadergraph::graph::{Graph, Inputs, Kind, TexRead};
use starbreaker_shadergraph::variant::{Variant, specialize};
use starbreaker_shadergraph::vertex::{Probed, bind};

/// How a test vertex shader makes the cut-off.
#[derive(Clone, Copy, PartialEq)]
enum Form {
    /// As the shader source.
    Source,
    /// The same value from other instructions.
    Fused,
    /// The normal is a constant, not that of the mesh.
    FixedNormal,
    /// The position is added: not a function of the view angle.
    AndPosition,
}

fn vertex(form: Form) -> Module {
    let mut s = Frag::new();
    let position = s.located("in.var.POSITION", s.vec3, StorageClass::Input, 0);
    let normal = s.located("in.var.NORMAL", s.vec3, StorageClass::Input, 1);
    let [reference, falloff, max_angle] =
        ["MAT.Ref", "MAT.Falloff", "MAT.MaxAngle"].map(|name| s.variable(name, s.float, StorageClass::Uniform));
    let out = s.located("out.var.CUT", s.float, StorageClass::Output, 0);
    let (zero, one) = (s.f(0.0), s.f(1.0));
    s.begin();
    let p = s.load(s.vec3, position);
    let n = match form {
        Form::FixedNormal => s.b.composite_construct(s.vec3, None, [zero, zero, one]).unwrap(),
        _ => s.load(s.vec3, normal),
    };
    let [reference, falloff, max_angle] = [reference, falloff, max_angle].map(|v| s.load(s.float, v));
    let view = s.ext(s.vec3, Gl::Normalize, &[p]);
    let cosine = s.b.dot(s.float, None, view, n).unwrap();
    let cosine = s.ext(s.float, Gl::FAbs, &[cosine]);
    let angle = s.b.f_sub(s.float, None, one, cosine).unwrap();
    let step = s.ext(s.float, Gl::Step, &[max_angle, angle]);
    let cut = if form == Form::Fused {
        let scale = s.b.f_mul(s.float, None, falloff, step).unwrap();
        s.ext(s.float, Gl::Fma, &[scale, angle, reference])
    } else {
        let stepped = s.b.f_mul(s.float, None, angle, step).unwrap();
        let fade = s.b.f_mul(s.float, None, stepped, falloff).unwrap();
        s.b.f_add(s.float, None, reference, fade).unwrap()
    };
    let cut = if form == Form::AndPosition {
        let x = s.b.composite_extract(s.float, None, p, [0]).unwrap();
        s.b.f_add(s.float, None, cut, x).unwrap()
    } else {
        cut
    };
    s.store(out, cut);
    s.b.ret().unwrap();
    s.vertex_module()
}

fn pixel() -> Module {
    let mut s = Frag::new();
    s.located("in.var.CUT", s.float, StorageClass::Input, 0);
    s.begin();
    s.b.ret().unwrap();
    s.module()
}

fn table() -> Table {
    let json = r#"{"family": "Demo", "gbuffer_entry": "DemoPS", "material_block": "MAT.", "stage_input_prefix": "in.var.",
        "view_prefixes": [], "layer_words": {}, "palette": {"entries_prefix": "PAL[*].Entries[", "words": {}},
        "instance_words": {}, "instance_floats": {}, "instance_textures": {}, "layer_textures": {},
        "material_textures": {}, "engine_textures": {}, "clamp_samplers": [], "lighting_models": {}}"#;
    Table::parse(json).expect("the table parses")
}

const REF: f32 = 0.35;
const FALLOFF: f32 = 0.5;

/// The variant of a pixel shader that returns its input `CUT`, and the
/// material with the sources of its inputs, or why the input has none.
fn variant(forms: &[Form], max_angle: f32) -> Result<(Variant, MaterialValues), String> {
    let table = table();
    let mut m = MaterialValues::default();
    for (name, value) in [("Ref", REF), ("Falloff", FALLOFF), ("MaxAngle", max_angle)] {
        m.params.insert(name.to_owned(), vec![value]);
    }
    let inputs = {
        let binding = TableBinding::new(&table, &m);
        let probe = |form: &Form| Probed::new(&vertex(*form)).unwrap().expect("a static mesh").layout_with(&|kind, leaf| binding.vertex_value(kind, leaf));
        let layouts: Vec<_> = forms.iter().map(probe).collect();
        bind(&pixel(), &layouts.iter().collect::<Vec<_>>(), &BTreeMap::new())?
    };
    m.mesh = table.pixel_sources(&inputs);
    let mut graph = Graph::new();
    let root = graph.leaf(Kind::F, "in.var.CUT");
    let variant = specialize(&graph, &[root], &TableBinding::new(&table, &m)).map_err(|e| e.to_string())?;
    let sources = Sources { live: &variant.live, mesh: &m.mesh, view_prefixes: &[], textures: &BTreeMap::new() };
    let read = bindings(&variant.graph, &variant.roots, &sources).map_err(|e| e.to_string())?;
    for input in &read.inputs {
        assert!(["view_tangent", "view_distance"].contains(&input.name.as_str()), "{input:?}");
    }
    Ok((variant, m))
}

/// A point at the distance 4 whose normal has this cosine to the camera.
struct At(f32);

impl Inputs for At {
    fn leaf(&mut self, _: Kind, name: &str) -> u32 {
        match name {
            "view_distance" => 4.0f32,
            "view_tangent.z" => 4.0 * self.0,
            _ => panic!("the cut-off reads {name}"),
        }
        .to_bits()
    }

    fn texture(&mut self, _: &TexRead, _: &[f32], _: Option<f32>) -> [f32; 4] {
        panic!("the cut-off reads no texture")
    }
}

/// The cut-off of the variant is that of the shader on both sides of the face.
fn check(variant: &Variant, max_angle: f32) {
    for cosine in [-1.0f32, -0.9, -0.3, -0.02, 0.02, 0.2, 0.7, 1.0] {
        let angle = 1.0 - cosine.abs();
        let want = REF + if angle >= max_angle { angle * FALLOFF } else { 0.0 };
        let got = f32::from_bits(variant.graph.evaluate(&variant.roots, &mut At(cosine))[0]);
        assert!((got - want).abs() < 1e-5, "cosine {cosine}, max angle {max_angle}: {got}, the shader gives {want}");
    }
}

#[test]
fn the_cut_off_of_the_view_angle_is_computed_from_the_view_inputs() {
    for max_angle in [0.0, 0.6] {
        let (variant, _) = variant(&[Form::Source], max_angle).unwrap();
        check(&variant, max_angle);
    }
}

/// Each probe vertex is seen at an angle below 0.95, where the cut-off is the
/// constant `REF`. It is no constant for a surface that is seen more from the side.
#[test]
fn a_max_angle_above_that_of_each_probe_vertex_is_not_a_constant() {
    let (variant, _) = variant(&[Form::Source], 0.95).unwrap();
    check(&variant, 0.95);
}

/// A max angle of 1, the default of the shader, switches the fade off: the
/// cut-off stays a constant and the graph reads no view input.
#[test]
fn a_max_angle_of_one_stays_a_constant() {
    let (variant, _) = variant(&[Form::Source], 1.0).unwrap();
    assert_eq!(variant.graph.const_bits(variant.roots[0]), Some(REF.to_bits()));
}

#[test]
fn two_vertex_shaders_with_the_same_cut_off_agree() {
    let (variant, _) = variant(&[Form::Source, Form::Fused], 0.6).unwrap();
    check(&variant, 0.6);
}

/// The input has no source, and the other inputs of the shader keep theirs:
/// `bind` gives no error, as for two derived values before.
#[test]
fn a_cut_off_that_reads_more_than_the_view_angle_has_no_source() {
    for forms in [&[Form::AndPosition][..], &[Form::FixedNormal], &[Form::Source, Form::FixedNormal], &[Form::FixedNormal, Form::Source]] {
        let why = variant(forms, 0.0).map(|_| ()).unwrap_err();
        assert!(why.contains("pixel input without a binding: in.var.CUT"), "{why}");
    }
}

/// Two materials with another function of the view angle do not share a graph.
#[test]
fn the_function_of_the_view_angle_is_part_of_the_variant_key() {
    let (a, _) = variant(&[Form::Source], 0.0).unwrap();
    let (b, _) = variant(&[Form::Source], 0.6).unwrap();
    assert_ne!(a.key("same shader"), b.key("same shader"));
}
