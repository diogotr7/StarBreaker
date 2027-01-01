//! The vertex stage: what each pixel shader input is, read from vertex
//! shaders that each test builds.
//!
//! The test shader decodes the tangent frame as the mesh format packs it
//! (two 15-bit components, a sign bit for the third, a handedness bit), so
//! the probe must give it packed streams. Nothing here is from a game shader.

mod common;

use std::collections::BTreeMap;

use common::Frag;
use rspirv::dr::Operand;
use rspirv::spirv::{BuiltIn, Decoration, GlslStd450Op, StorageClass, Word};
use starbreaker_shadergraph::MeshAttribute::{self, *};
use starbreaker_shadergraph::Module;
use starbreaker_shadergraph::graph::Kind;
use starbreaker_shadergraph::vertex::{Assumption, Component, Probed, VertexLayout, assumed, bind, buffers, classify};

/// No member of the instance: no derived value is an instance value.
fn none() -> BTreeMap<String, String> {
    BTreeMap::new()
}

fn mesh(attribute: MeshAttribute, component: u8) -> Component {
    Component::Mesh { attribute, component }
}

fn all(attribute: MeshAttribute, count: u8) -> Vec<Component> {
    (0..count).map(|c| mesh(attribute, c)).collect()
}

/// The three components of a packed unit vector.
fn unpack(s: &mut Frag, bits: Word) -> [Word; 3] {
    let (mask, shift, sign_bit, zero) = (s.u(0x7FFF), s.u(15), s.u(1 << 30), s.u(0));
    let (mid, one, minus) = (s.f(16383.0), s.f(1.0), s.f(-1.0));
    let mut xy = [0; 2];
    for (i, out) in xy.iter_mut().enumerate() {
        let word = if i == 0 { bits } else { s.b.shift_right_logical(s.uint, None, bits, shift).unwrap() };
        let raw = s.b.bitwise_and(s.uint, None, word, mask).unwrap();
        let f = s.b.convert_u_to_f(s.float, None, raw).unwrap();
        let centred = s.b.f_sub(s.float, None, f, mid).unwrap();
        *out = s.b.f_div(s.float, None, centred, mid).unwrap();
    }
    let xx = s.b.f_mul(s.float, None, xy[0], xy[0]).unwrap();
    let yy = s.b.f_mul(s.float, None, xy[1], xy[1]).unwrap();
    let sum = s.b.f_add(s.float, None, xx, yy).unwrap();
    let rest = s.b.f_sub(s.float, None, one, sum).unwrap();
    let z = s.ext(s.float, GlslStd450Op::Sqrt, &[rest]);
    let bit = s.b.bitwise_and(s.uint, None, bits, sign_bit).unwrap();
    let negative = s.b.i_not_equal(s.boolean, None, bit, zero).unwrap();
    let sign = s.b.select(s.float, None, negative, minus, one).unwrap();
    [xy[0], xy[1], s.b.f_mul(s.float, None, z, sign).unwrap()]
}

fn cross(s: &mut Frag, a: [Word; 3], b: [Word; 3]) -> [Word; 3] {
    [(1, 2), (2, 0), (0, 1)].map(|(i, j)| {
        let p = s.b.f_mul(s.float, None, a[i], b[j]).unwrap();
        let q = s.b.f_mul(s.float, None, a[j], b[i]).unwrap();
        s.b.f_sub(s.float, None, p, q).unwrap()
    })
}

/// A vertex shader of a static mesh. Outputs by location:
/// 0 `(uv, 0, 1)`, 1 `(tangent, handedness)`, 2 `(bitangent, 0)`, 3 normal,
/// 4 position times a scale uniform, 5 the colour with red and blue
/// exchanged, 6 a value made from the tangent frame and a uniform.
/// `second_uv`: location 0 is the second UV set. `extra_stream`: one more
/// vertex stream, as a skinned mesh has.
fn vertex_shader(second_uv: bool, extra_stream: bool) -> Module {
    vertex_shader_with(second_uv, extra_stream, |_| {})
}

/// The same, with more declarations.
fn vertex_shader_with(second_uv: bool, extra_stream: bool, declare: impl FnOnce(&mut Frag)) -> Module {
    let mut s = Frag::new();
    declare(&mut s);
    let input = StorageClass::Input;
    let position = s.located("in.var.POSITION", s.vec3, input, 0);
    let tangent = s.located("in.var.TANGENT", s.uint, input, 1);
    let binormal = s.located("in.var.BINORMAL", s.uint, input, 2);
    let uv = s.located(if second_uv { "in.var.SECOND_UV" } else { "in.var.TEXCOORD0" }, s.vec2, input, 3);
    let color = s.located("in.var.COLOR", s.vec4, input, 4);
    let weights = extra_stream.then(|| s.located("in.var.BLENDWEIGHT", s.float, input, 5));
    let scale = s.variable("Mesh.PosScale", s.vec3, StorageClass::Uniform);
    let dirt = s.variable("Instance.dirt", s.float, StorageClass::Uniform);
    let output = StorageClass::Output;
    let outs = [s.vec4, s.vec4, s.vec4, s.vec3, s.vec3, s.vec4, s.float];
    let outs: Vec<Word> =
        outs.iter().enumerate().map(|(i, &ty)| s.located(&format!("out.var.OUT{i}"), ty, output, i as u32)).collect();
    let (zero, one, minus, top, uzero) = (s.f(0.0), s.f(1.0), s.f(-1.0), s.u(1 << 31), s.u(0));
    s.begin();
    let t_bits = s.load(s.uint, tangent);
    let b_bits = s.load(s.uint, binormal);
    let (t, b) = (unpack(&mut s, t_bits), unpack(&mut s, b_bits));
    let bit = s.b.bitwise_and(s.uint, None, t_bits, top).unwrap();
    let flipped = s.b.i_not_equal(s.boolean, None, bit, uzero).unwrap();
    let hand = s.b.select(s.float, None, flipped, minus, one).unwrap();
    let n = cross(&mut s, t, b).map(|c| s.b.f_mul(s.float, None, c, hand).unwrap());
    let uv = s.load(s.vec2, uv);
    let [u, v] = [0, 1].map(|i| s.b.composite_extract(s.float, None, uv, [i]).unwrap());
    let p = s.load(s.vec3, position);
    let k = s.load(s.vec3, scale);
    let p = s.b.f_mul(s.vec3, None, p, k).unwrap();
    let c = s.load(s.vec4, color);
    let c = s.b.vector_shuffle(s.vec4, None, c, c, [2, 1, 0, 3]).unwrap();
    let d = s.load(s.float, dirt);
    let mut mixed = s.b.f_mul(s.float, None, t[0], b[1]).unwrap();
    mixed = s.b.f_add(s.float, None, mixed, d).unwrap();
    if let Some(w) = weights {
        let w = s.load(s.float, w);
        mixed = s.b.f_add(s.float, None, mixed, w).unwrap();
    }
    let values = [
        s.b.composite_construct(s.vec4, None, [u, v, zero, one]).unwrap(),
        s.b.composite_construct(s.vec4, None, [t[0], t[1], t[2], hand]).unwrap(),
        s.b.composite_construct(s.vec4, None, [b[0], b[1], b[2], zero]).unwrap(),
        s.b.composite_construct(s.vec3, None, n).unwrap(),
        p,
        c,
        mixed,
    ];
    for (&out, value) in outs.iter().zip(values) {
        s.store(out, value);
    }
    s.b.ret().unwrap();
    s.vertex_module()
}

/// A pixel shader with these located inputs: (name, location, components).
fn pixel_shader(inputs: &[(&str, u32, u32)]) -> Module {
    let mut s = Frag::new();
    for &(name, location, count) in inputs {
        let ty = [s.float, s.vec2, s.vec3, s.vec4][count as usize - 1];
        s.located(name, ty, StorageClass::Input, location);
    }
    s.begin();
    s.b.ret().unwrap();
    s.module()
}

#[test]
fn each_output_of_a_static_vertex_shader_is_named_by_the_probe() {
    let layout = classify(&vertex_shader(false, false)).unwrap().expect("a static mesh");
    let o = &layout.outputs;
    assert_eq!(o[&0], [mesh(Uv, 0), mesh(Uv, 1), Component::Constant(0.0), Component::Constant(1.0)]);
    assert_eq!(o[&1], [all(Tangent, 3), vec![Component::Handedness]].concat());
    assert_eq!(o[&2], [all(Bitangent, 3), vec![Component::Constant(0.0)]].concat());
    assert_eq!(o[&3], all(Normal, 3));
    // The scale uniform is 1 in the probe, so the position passes through.
    assert_eq!(o[&4], all(Position, 3));
    // The channel order is the shader's: red and blue are exchanged here.
    assert_eq!(o[&5], [mesh(Color, 2), mesh(Color, 1), mesh(Color, 0), mesh(ColorAlpha, 0)]);
    // Not one mesh value: the component says what it is made from.
    assert_eq!(
        o[&6],
        [Component::Derived(vec!["Instance.dirt".into(), "in.var.BINORMAL".into(), "in.var.TANGENT".into()])]
    );
}

/// A vertex shader that unpacks the bits of the colour: location 0 is the
/// colour with field 2 of the alpha in its place, location 1 the four values.
/// `unpack` is a uniform: at 0 location 0 is the colour itself.
fn packed_color_shader() -> Module {
    let mut s = Frag::new();
    s.located("in.var.POSITION", s.vec3, StorageClass::Input, 0);
    let color = s.located("in.var.COLOR", s.vec4, StorageClass::Input, 1);
    let unpack = s.variable("MAT.Packed", s.float, StorageClass::Uniform);
    let plain = s.located("out.var.PLAIN", s.vec4, StorageClass::Output, 0);
    let all = s.located("out.var.ALL", s.vec4, StorageClass::Output, 1);
    let (zero, byte) = (s.f(0.0), s.f(255.0));
    let fields = [(2, 2, 15), (1, 1, 15), (3, 5, 7), (2, 1, 1)].map(|(c, shift, most)| (c, s.i(shift), s.i(most), s.f(most as f32)));
    s.begin();
    let c = s.load(s.vec4, color);
    let values = fields.map(|(channel, shift, mask, most)| {
        let v = s.b.composite_extract(s.float, None, c, [channel]).unwrap();
        let v = s.b.f_mul(s.float, None, v, byte).unwrap();
        let v = s.b.convert_f_to_s(s.sint, None, v).unwrap();
        let v = s.b.shift_right_arithmetic(s.sint, None, v, shift).unwrap();
        let v = s.b.bitwise_and(s.sint, None, v, mask).unwrap();
        let v = s.b.convert_s_to_f(s.float, None, v).unwrap();
        s.b.f_div(s.float, None, v, most).unwrap()
    });
    let on = s.load(s.float, unpack);
    let on = s.b.f_unord_not_equal(s.boolean, None, on, zero).unwrap();
    let [x, y, z, w] = [0, 1, 2, 3].map(|i| s.b.composite_extract(s.float, None, c, [i]).unwrap());
    let w = s.b.select(s.float, None, on, values[2], w).unwrap();
    let c = s.b.composite_construct(s.vec4, None, [x, y, z, w]).unwrap();
    s.store(plain, c);
    let c = s.b.composite_construct(s.vec4, None, values).unwrap();
    s.store(all, c);
    s.b.ret().unwrap();
    s.vertex_module()
}

/// The bits of a colour have no meaning between two vertices, so the unpacked
/// values are attributes of the mesh. A parameter of the material can say if
/// the vertex shader unpacks them.
#[test]
fn the_values_in_the_bits_of_the_vertex_colour_are_named_by_the_probe() {
    let probed = starbreaker_shadergraph::vertex::Probed::new(&packed_color_shader()).unwrap().expect("a static mesh");
    let colour = [mesh(Color, 0), mesh(Color, 1), mesh(Color, 2)];
    let off = probed.layout();
    assert_eq!(off.outputs[&0], [&colour[..], &[mesh(ColorAlpha, 0)]].concat());
    assert_eq!(off.outputs[&1], [all(UnpackedColor, 3), vec![mesh(UnpackedColorAlpha, 0)]].concat());
    let on = probed.layout_with(&|_, name| (name == "MAT.Packed").then_some(1.0f32.to_bits()));
    assert_eq!(on.outputs[&0], [&colour[..], &[mesh(UnpackedColor, 2)]].concat());
}

#[test]
fn a_stored_colour_gives_its_packed_values() {
    // Blue 0b11_1010_1_0, green 0b110_0110_1, alpha 0b101_10011.
    let [layer1, layer2, occlusion, mask] = starbreaker_shadergraph::unpack_color([255, 0b1100_1101, 0b1110_1010, 0b1011_0011]);
    assert_eq!([layer1, layer2, occlusion, mask], [10.0 / 15.0, 6.0 / 15.0, 5.0 / 7.0, 1.0]);
}

#[test]
fn the_second_uv_stream_is_its_own_attribute() {
    let layout = classify(&vertex_shader(true, false)).unwrap().expect("a static mesh");
    assert_eq!(layout.outputs[&0][..2], [mesh(Uv2, 0), mesh(Uv2, 1)]);
}

/// A vertex shader of a static mesh with the distance from the camera:
/// location 0 is `distance(position, camera)`, location 1 is twice that.
/// The camera position is a uniform, so it is 0 in the probe.
fn distance_shader() -> Module {
    let mut s = Frag::new();
    let position = s.located("in.var.POSITION", s.vec3, StorageClass::Input, 0);
    let camera = s.variable("View.CameraPos", s.vec3, StorageClass::Uniform);
    let near = s.located("out.var.DISTANCE", s.float, StorageClass::Output, 0);
    let twice = s.located("out.var.TWICE", s.float, StorageClass::Output, 1);
    let two = s.f(2.0);
    s.begin();
    let p = s.load(s.vec3, position);
    let c = s.load(s.vec3, camera);
    let d = s.ext(s.float, GlslStd450Op::Distance, &[p, c]);
    let d2 = s.b.f_mul(s.float, None, d, two).unwrap();
    s.store(near, d);
    s.store(twice, d2);
    s.b.ret().unwrap();
    s.vertex_module()
}

#[test]
fn the_distance_from_the_camera_is_named_by_the_probe() {
    let layout = classify(&distance_shader()).unwrap().expect("a static mesh");
    assert_eq!(layout.outputs[&0], [Component::ViewDistance]);
    // Another value made from the position is not the distance.
    assert!(matches!(layout.outputs[&1][..], [Component::Derived(_)]), "{:?}", layout.outputs[&1]);
    let pixel = pixel_shader(&[("in.var.TEXCOORD9", 0, 1)]);
    assert_eq!(bind(&pixel, &[&layout], &none()).unwrap()["in.var.TEXCOORD9"], Component::ViewDistance);
}

#[test]
fn a_shader_with_a_stream_that_a_static_mesh_does_not_have_is_not_probed() {
    assert_eq!(classify(&vertex_shader(false, true)).unwrap(), None);
}

#[test]
fn a_shader_with_a_texture_or_a_storage_buffer_is_not_probed() {
    let textured = vertex_shader_with(false, false, |s| {
        s.texture("Deform");
    });
    assert_eq!(classify(&textured).unwrap(), None);
    let buffered = vertex_shader_with(false, false, |s| {
        s.variable("Bones", s.vec4, StorageClass::StorageBuffer);
    });
    assert_eq!(classify(&buffered).unwrap(), None);
    // WOR-1135: the buffer is named, so the refusal says what the engine
    // fills at run time (Lightning `ScatteringQueryResults`).
    assert_eq!(buffers(&buffered).unwrap(), ["Bones"]);
    assert!(buffers(&vertex_shader(false, false)).unwrap().is_empty());
}

/// WOR-1135: a vertex shader that reads the normal stream of the mesh file
/// (AuxMesh `AuxMeshVS`, `NORMAL`) passes the mesh normal through.
#[test]
fn the_normal_stream_is_the_mesh_normal() {
    let mut s = Frag::new();
    let position = s.located("in.var.POSITION", s.vec3, StorageClass::Input, 0);
    let normal = s.located("in.var.NORMAL", s.vec3, StorageClass::Input, 1);
    let out_p = s.located("out.var.P", s.vec3, StorageClass::Output, 0);
    let out_n = s.located("out.var.N", s.vec3, StorageClass::Output, 1);
    s.begin();
    let p = s.load(s.vec3, position);
    let n = s.load(s.vec3, normal);
    s.store(out_p, p);
    s.store(out_n, n);
    s.b.ret().unwrap();
    let layout = classify(&s.vertex_module()).unwrap().expect("a static mesh");
    assert_eq!(layout.outputs[&1], all(Normal, 3));
}

/// WOR-1135: the bone of a rigid-skinned vertex shader (`%_RT_SKINNING_RIGID`,
/// `g_RigidSkinQuat_Cur` of `FXConstantDefs`, a dual quaternion: row 0 the
/// rotation, row 1 the translation) is in its bind pose: the identity, so the
/// position passes through. Here `p * rotation.w + translation.y`; the
/// diagonal rule of a matrix would give the translation `[0][1].y` 1.
#[test]
fn a_rigid_skin_bone_is_the_identity_in_the_probe() {
    let mut s = Frag::new();
    let position = s.located("in.var.POSITION", s.vec3, StorageClass::Input, 0);
    let bone = "CB_RigidSkinQuat_Cur.g_RigidSkinQuat_Cur[0]";
    let w = s.variable(&format!("{bone}[0].w"), s.float, StorageClass::Uniform);
    let ty = s.variable(&format!("{bone}[1].y"), s.float, StorageClass::Uniform);
    let out = s.located("out.var.P", s.vec3, StorageClass::Output, 0);
    s.begin();
    let p = s.load(s.vec3, position);
    let w = s.load(s.float, w);
    let ty = s.load(s.float, ty);
    let scaled = s.b.vector_times_scalar(s.vec3, None, p, w).unwrap();
    let moved = s.b.composite_construct(s.vec3, None, [ty, ty, ty]).unwrap();
    let p = s.b.f_add(s.vec3, None, scaled, moved).unwrap();
    s.store(out, p);
    s.b.ret().unwrap();
    let layout = classify(&s.vertex_module()).unwrap().expect("a static mesh");
    assert_eq!(layout.outputs[&0], all(Position, 3));
}

#[test]
fn the_binding_names_each_scalar_of_the_pixel_inputs() {
    let layout = classify(&vertex_shader(false, false)).unwrap().unwrap();
    // The pixel shader reads three of the four components at location 2.
    let pixel = pixel_shader(&[("in.var.TEXCOORD0", 0, 4), ("in.var.TEXCOORD3", 2, 3), ("in.var.DIRT", 6, 1)]);
    let binding = bind(&pixel, &[&layout], &none()).unwrap();
    let want: BTreeMap<String, Component> = [
        ("in.var.TEXCOORD0.x", mesh(Uv, 0)),
        ("in.var.TEXCOORD0.y", mesh(Uv, 1)),
        ("in.var.TEXCOORD0.z", Component::Constant(0.0)),
        ("in.var.TEXCOORD0.w", Component::Constant(1.0)),
        ("in.var.TEXCOORD3.x", mesh(Bitangent, 0)),
        ("in.var.TEXCOORD3.y", mesh(Bitangent, 1)),
        ("in.var.TEXCOORD3.z", mesh(Bitangent, 2)),
        // A scalar input has no component suffix.
        ("in.var.DIRT", layout.outputs[&6][0].clone()),
    ]
    .into_iter()
    .map(|(leaf, c)| (leaf.to_owned(), c))
    .collect();
    assert_eq!(binding, want);
}

fn layout(location: u32, components: Vec<Component>) -> VertexLayout {
    VertexLayout { outputs: [(location, components)].into(), ..Default::default() }
}

#[test]
fn vertex_shaders_that_name_an_input_differently_give_no_binding() {
    let pixel = pixel_shader(&[("in.var.TEXCOORD0", 0, 2)]);
    let (a, b) = (layout(0, all(Uv, 2)), layout(0, all(Uv2, 2)));
    let why = bind(&pixel, &[&a, &a, &b], &none()).unwrap_err();
    assert!(why.contains("do not agree"), "{why}");
}

#[test]
fn vertex_shaders_that_differ_only_in_how_a_derived_value_is_made_agree() {
    let pixel = pixel_shader(&[("in.var.TEXCOORD0", 0, 2)]);
    let derived = |from: &[&str]| Component::Derived(from.iter().map(|s| (*s).to_owned()).collect());
    let a = layout(0, vec![mesh(Uv, 0), derived(&["in.var.TANGENT"])]);
    let b = layout(0, vec![mesh(Uv, 0), derived(&["Wave.level", "in.var.TANGENT"])]);
    // The result is that of the larger group.
    let binding = bind(&pixel, &[&b, &a, &a], &none()).unwrap();
    assert_eq!(binding["in.var.TEXCOORD0.y"], derived(&["in.var.TANGENT"]));
}

#[test]
fn no_vertex_shader_or_a_missing_output_gives_no_binding() {
    let pixel = pixel_shader(&[("in.var.TEXCOORD0", 3, 2)]);
    assert!(bind(&pixel, &[], &none()).unwrap_err().contains("no vertex shader"));
    let other = layout(0, all(Uv, 2));
    assert!(bind(&pixel, &[&other], &none()).unwrap_err().contains("location 3"));
}

/// A vertex shader that writes a clip-space position `(x, y, z, 1)` from the
/// position stream, and at location 0 the screen position before the divide
/// by `w`: `(0.5 x + 0.5 w, -0.5 y + 0.5 w, w)`. At location 1: `0.5 x`, a
/// value made from the clip position that is not a screen axis.
fn screen_shader() -> Module {
    let mut s = Frag::new();
    let position = s.located("in.var.POSITION", s.vec3, StorageClass::Input, 0);
    let clip = s.variable("gl_Position", s.vec4, StorageClass::Output);
    s.b.decorate(clip, Decoration::BuiltIn, [Operand::BuiltIn(BuiltIn::Position)]);
    let screen = s.located("out.var.SCREEN", s.vec3, StorageClass::Output, 0);
    let half_x = s.located("out.var.HALF", s.float, StorageClass::Output, 1);
    let (half, minus_half, one) = (s.f(0.5), s.f(-0.5), s.f(1.0));
    s.begin();
    let p = s.load(s.vec3, position);
    let [x, y, z] = [0, 1, 2].map(|i| s.b.composite_extract(s.float, None, p, [i]).unwrap());
    let c = s.b.composite_construct(s.vec4, None, [x, y, z, one]).unwrap();
    s.store(clip, c);
    let hx = s.b.f_mul(s.float, None, x, half).unwrap();
    let hw = s.b.f_mul(s.float, None, one, half).unwrap();
    let u = s.b.f_add(s.float, None, hx, hw).unwrap();
    let my = s.b.f_mul(s.float, None, y, minus_half).unwrap();
    let v = s.b.f_add(s.float, None, my, hw).unwrap();
    let out = s.b.composite_construct(s.vec3, None, [u, v, one]).unwrap();
    s.store(screen, out);
    s.store(half_x, hx);
    s.b.ret().unwrap();
    s.vertex_module()
}

#[test]
fn the_screen_position_is_named_from_the_clip_position_of_the_shader() {
    let layout = classify(&screen_shader()).unwrap().expect("a static mesh");
    assert_eq!(layout.outputs[&0], [Component::Screen(0), Component::Screen(1), Component::Constant(1.0)]);
    assert!(matches!(layout.outputs[&1][..], [Component::Derived(_)]), "{:?}", layout.outputs[&1]);
}

/// A vertex shader with no position stream: the triangle of a full-screen
/// pass, made from the vertex number.
fn full_screen_shader() -> Module {
    let mut s = Frag::new();
    let vertex = s.variable("gl_VertexIndex", s.uint, StorageClass::Input);
    s.b.decorate(vertex, Decoration::BuiltIn, [Operand::BuiltIn(BuiltIn::VertexIndex)]);
    let uv = s.located("out.var.UV", s.float, StorageClass::Output, 0);
    s.begin();
    let n = s.load(s.uint, vertex);
    let f = s.b.convert_u_to_f(s.float, None, n).unwrap();
    s.store(uv, f);
    s.b.ret().unwrap();
    s.vertex_module()
}

#[test]
fn a_shader_with_no_position_stream_draws_no_mesh_and_is_not_probed() {
    assert_eq!(classify(&full_screen_shader()).unwrap(), None);
}

/// `corner = {1, 2, 3}; uv = corner[vertex]; one = Material.Opacity;`: a face
/// whose corners are in a local array.
fn face_shader() -> Module {
    let mut s = Frag::new();
    let vertex = s.variable("gl_VertexIndex", s.uint, StorageClass::Input);
    s.b.decorate(vertex, Decoration::BuiltIn, [Operand::BuiltIn(BuiltIn::VertexIndex)]);
    let opacity = s.variable("Material.Opacity", s.float, StorageClass::Uniform);
    let uv = s.located("out.var.UV", s.float, StorageClass::Output, 0);
    let same = s.located("out.var.SAME", s.float, StorageClass::Output, 1);
    let (three, corners) = (s.u(3), [s.f(1.0), s.f(2.0), s.f(3.0)]);
    let array_ty = s.b.type_array(s.float, three);
    let element = s.pointer(s.float, StorageClass::Function);
    s.begin();
    let a = s.local(array_ty);
    let whole = s.b.composite_construct(array_ty, None, corners).unwrap();
    s.store(a, whole);
    let n = s.load(s.uint, vertex);
    let at = s.b.access_chain(element, None, a, [n]).unwrap();
    let corner = s.load(s.float, at);
    s.store(uv, corner);
    let value = s.load(s.float, opacity);
    s.store(same, value);
    s.b.ret().unwrap();
    s.vertex_module()
}

#[test]
fn the_corner_that_the_vertex_number_picks_from_a_local_array_has_no_name() {
    let layout = Probed::of_pictures(&face_shader()).unwrap().expect("a face").layout();
    assert_eq!(layout.outputs[&0], [Component::Derived(vec!["builtin.42".into()])]);
    assert_eq!(layout.outputs[&1], [Component::Uniforms { factor: 1.0, leaves: vec!["Material.Opacity".into()] }]);
}

/// The vertex shader of a grid of pictures (WOR-4939) has no stream either,
/// and is probed when the table asks for it. A value made from the vertex
/// number has no name; the others are read as for a mesh.
#[test]
fn the_face_of_a_grid_of_pictures_is_probed_with_no_position_stream() {
    let layout = Probed::of_pictures(&full_screen_shader()).unwrap().expect("a face").layout();
    assert_eq!(layout.outputs[&0], [Component::Derived(vec!["builtin.42".into()])]);
    assert!(Probed::of_pictures(&uniform_shader()).unwrap().is_none(), "a shader that reads a stream draws a mesh");
}

/// A vertex shader that writes a uniform of the material at location 0 and
/// a literal number at location 1.
fn uniform_shader() -> Module {
    let mut s = Frag::new();
    let position = s.located("in.var.POSITION", s.vec3, StorageClass::Input, 0);
    let opacity = s.variable("Material.Opacity", s.float, StorageClass::Uniform);
    let from_uniform = s.located("out.var.OPACITY", s.float, StorageClass::Output, 0);
    let literal = s.located("out.var.ONE", s.float, StorageClass::Output, 1);
    let one = s.f(1.0);
    s.begin();
    let _ = s.load(s.vec3, position);
    let o = s.load(s.float, opacity);
    s.store(from_uniform, o);
    s.store(literal, one);
    s.b.ret().unwrap();
    s.vertex_module()
}

#[test]
fn a_value_that_reads_a_uniform_is_not_a_constant_also_when_the_probe_gives_one_value() {
    let layout = classify(&uniform_shader()).unwrap().expect("a static mesh");
    // The probe gives the uniform 0 on all probes; the material has its own value.
    assert_eq!(layout.outputs[&0], [Component::Uniforms { factor: 1.0, leaves: vec!["Material.Opacity".into()] }]);
    assert_eq!(layout.outputs[&1], [Component::Constant(1.0)]);
}

/// A massive instance: `posWorld.w * POSITION + posWorld.xyz`, with the
/// instance in a uniform member named as the game names it. (A plain float4
/// uniform named `...[0].posWorld`, not a struct array.) Output 0 is the
/// position placed by the instance, output 1 its `w`-scaled position alone.
fn massive_instance_shader() -> Module {
    let mut s = Frag::new();
    let position = s.located("in.var.POSITION", s.vec3, StorageClass::Input, 0);
    let pos_world = s.variable("cbMassiveInstancing.MassiveInstancing[0].posWorld", s.vec4, StorageClass::Uniform);
    let placed = s.located("out.var.OUT0", s.vec3, StorageClass::Output, 0);
    s.begin();
    let p = s.load(s.vec3, position);
    let w = s.load(s.vec4, pos_world);
    let scale = s.b.composite_extract(s.float, None, w, [3]).unwrap();
    let xyz = s.b.vector_shuffle(s.vec3, None, w, w, [0, 1, 2]).unwrap();
    let scaled = s.b.vector_times_scalar(s.vec3, None, p, scale).unwrap();
    let moved = s.b.f_add(s.vec3, None, scaled, xyz).unwrap();
    s.store(placed, moved);
    s.b.ret().unwrap();
    s.vertex_module()
}

#[test]
fn a_massive_instance_that_is_not_moved_passes_the_position_through() {
    let layout = classify(&massive_instance_shader()).unwrap().expect("a static mesh");
    // The scale `posWorld.w` is 1 and `posWorld.xyz` is 0 in the probe.
    assert_eq!(layout.outputs[&0], all(Position, 3));
}

/// The first cell of the matrix of a rotation is `2 * (w * w + x * x) - 1`:
/// 1 for the identity, and -1 for a quaternion that is 0.
#[test]
fn the_zone_of_a_massive_instance_is_not_rotated() {
    for member in ["vZoneRotation", "vPrevZoneRotation"] {
        let mut s = Frag::new();
        let position = s.located("in.var.POSITION", s.vec3, StorageClass::Input, 0);
        let zone = s.variable(&format!("View.g_referencePositions[*].{member}"), s.vec4, StorageClass::Uniform);
        let turned = s.located("out.var.OUT0", s.vec3, StorageClass::Output, 0);
        s.begin();
        let (p, q, one, two) = (s.load(s.vec3, position), s.load(s.vec4, zone), s.f(1.0), s.f(2.0));
        let [x, w] = [0, 3].map(|i| s.b.composite_extract(s.float, None, q, [i]).unwrap());
        let [xx, ww] = [x, w].map(|v| s.b.f_mul(s.float, None, v, v).unwrap());
        let sum = s.b.f_add(s.float, None, xx, ww).unwrap();
        let double = s.b.f_mul(s.float, None, sum, two).unwrap();
        let cell = s.b.f_sub(s.float, None, double, one).unwrap();
        let out = s.b.vector_times_scalar(s.vec3, None, p, cell).unwrap();
        s.store(turned, out);
        s.b.ret().unwrap();
        let layout = classify(&s.vertex_module()).unwrap().expect("a static mesh");
        assert_eq!(layout.outputs[&0], all(Position, 3), "{member}");
    }
}

#[test]
fn a_material_probe_keeps_massive_instance_assumptions_and_can_override_them() {
    let probed = Probed::new(&massive_instance_shader()).unwrap().expect("a static mesh");
    let ordinary = probed.layout();
    assert_eq!(ordinary.outputs[&0], all(Position, 3));
    let scale = "cbMassiveInstancing.MassiveInstancing[0].posWorld.w";
    for component in &ordinary.assumed[&0] {
        assert!(component.contains(&Assumption { leaf: scale.into(), kind: Kind::F, bits: 1.0_f32.to_bits() }));
    }
    // Synthetic material override: zero scale collapses this test mesh.
    let collapsed =
        probed.layout_with(&|kind, leaf| (kind == Kind::F && leaf == scale).then_some(0.0_f32.to_bits()));
    assert_eq!(collapsed.outputs[&0], vec![Component::Constant(0.0); 3]);
    assert_eq!(collapsed.assumed, ordinary.assumed);
}

/// A vertex shader of an unlit forward pass. Clip-space position
/// `(x, y, z, z * View.DepthScale)`. Outputs by location:
/// 0 the vector from the point to the camera in the tangent frame (rows:
/// tangent, bitangent, normal with the handedness), and the clip `w`;
/// 1 the screen position before the divide, with `z` and the clip `w`;
/// 2 `View.Time.x * 2 * Material.SpeedScale`, then that times 2 plus
/// `Material.SpeedScale`; 3 `(1, 1, 1, 1 * Instance.opacity * Material.DifColor.w)`;
/// 4 the position `z`: on the probe the same number as the clip `w`.
fn forward_shader() -> Module {
    let mut s = Frag::new();
    let input = StorageClass::Input;
    let position = s.located("in.var.POSITION", s.vec3, input, 0);
    let tangent = s.located("in.var.TANGENT", s.uint, input, 1);
    let binormal = s.located("in.var.BINORMAL", s.uint, input, 2);
    let uniform = StorageClass::Uniform;
    let camera = s.variable("View.CameraPos", s.vec3, uniform);
    let depth_scale = s.variable("View.DepthScale", s.float, uniform);
    let time = s.variable("View.Time", s.vec4, uniform);
    let speed = s.variable("Material.SpeedScale", s.float, uniform);
    let dif = s.variable("Material.DifColor", s.vec4, uniform);
    let opacity = s.variable("Instance.opacity", s.float, uniform);
    let clip = s.variable("gl_Position", s.vec4, StorageClass::Output);
    s.b.decorate(clip, Decoration::BuiltIn, [Operand::BuiltIn(BuiltIn::Position)]);
    let output = StorageClass::Output;
    let outs: Vec<Word> = [s.vec4, s.vec4, s.vec4, s.vec4, s.float]
        .iter()
        .enumerate()
        .map(|(i, &ty)| s.located(&format!("out.var.OUT{i}"), ty, output, i as u32))
        .collect();
    let (half, minus_half, one, two, minus) = (s.f(0.5), s.f(-0.5), s.f(1.0), s.f(2.0), s.f(-1.0));
    let (top, uzero) = (s.u(1 << 31), s.u(0));
    s.begin();
    let t_bits = s.load(s.uint, tangent);
    let b_bits = s.load(s.uint, binormal);
    let (t, b) = (unpack(&mut s, t_bits), unpack(&mut s, b_bits));
    let bit = s.b.bitwise_and(s.uint, None, t_bits, top).unwrap();
    let flipped = s.b.i_not_equal(s.boolean, None, bit, uzero).unwrap();
    let hand = s.b.select(s.float, None, flipped, minus, one).unwrap();
    let n = cross(&mut s, t, b).map(|c| s.b.f_mul(s.float, None, c, hand).unwrap());
    let p = s.load(s.vec3, position);
    let [x, y, z] = [0, 1, 2].map(|i| s.b.composite_extract(s.float, None, p, [i]).unwrap());
    let k = s.load(s.float, depth_scale);
    let w = s.b.f_mul(s.float, None, z, k).unwrap();
    let c = s.b.composite_construct(s.vec4, None, [x, y, z, w]).unwrap();
    s.store(clip, c);
    // The vector from the point to the camera, in the tangent frame.
    let eye = s.load(s.vec3, camera);
    let v = s.b.f_sub(s.vec3, None, eye, p).unwrap();
    let rows = [t, b, n].map(|row| {
        let row = s.b.composite_construct(s.vec3, None, row).unwrap();
        s.b.dot(s.float, None, row, v).unwrap()
    });
    let view = s.b.composite_construct(s.vec4, None, [rows[0], rows[1], rows[2], w]).unwrap();
    // The screen position before the divide.
    let hx = s.b.f_mul(s.float, None, x, half).unwrap();
    let hw = s.b.f_mul(s.float, None, w, half).unwrap();
    let u = s.b.f_add(s.float, None, hx, hw).unwrap();
    let my = s.b.f_mul(s.float, None, y, minus_half).unwrap();
    let v_axis = s.b.f_add(s.float, None, my, hw).unwrap();
    let screen = s.b.composite_construct(s.vec4, None, [u, v_axis, z, w]).unwrap();
    // Products of uniforms and constants, and one that is not a product.
    let tv = s.load(s.vec4, time);
    let tx = s.b.composite_extract(s.float, None, tv, [0]).unwrap();
    let sp = s.load(s.float, speed);
    let doubled = s.b.f_mul(s.float, None, tx, two).unwrap();
    let product = s.b.f_mul(s.float, None, doubled, sp).unwrap();
    let product2 = s.b.f_mul(s.float, None, product, two).unwrap();
    let sum = s.b.f_add(s.float, None, product2, sp).unwrap();
    let consts = s.b.composite_construct(s.vec4, None, [product, sum, product, sum]).unwrap();
    let o = s.load(s.float, opacity);
    let dv = s.load(s.vec4, dif);
    let da = s.b.composite_extract(s.float, None, dv, [3]).unwrap();
    let alpha = s.b.f_mul(s.float, None, one, o).unwrap();
    let alpha = s.b.f_mul(s.float, None, alpha, da).unwrap();
    let color = s.b.composite_construct(s.vec4, None, [one, one, one, alpha]).unwrap();
    for (&out, value) in outs.iter().zip([view, screen, consts, color, z]) {
        s.store(out, value);
    }
    s.b.ret().unwrap();
    s.vertex_module()
}

#[test]
fn the_clip_w_that_the_shader_writes_again_is_the_view_depth() {
    let layout = classify(&forward_shader()).unwrap().expect("a static mesh");
    assert_eq!(layout.outputs[&0][3], Component::ViewDepth);
    assert_eq!(
        layout.outputs[&1],
        [Component::Screen(0), Component::Screen(1), mesh(Position, 2), Component::ViewDepth]
    );
    // The same number as the clip w on the probe, but another value.
    assert_eq!(layout.outputs[&4], [mesh(Position, 2)]);
    let pixel = pixel_shader(&[("in.var.TEXCOORD1", 1, 4)]);
    assert_eq!(bind(&pixel, &[&layout], &none()).unwrap()["in.var.TEXCOORD1.w"], Component::ViewDepth);
}

#[test]
fn a_constant_clip_w_is_not_the_view_depth() {
    // The clip w of this shader is the constant 1, and location 0 writes it again.
    let layout = classify(&screen_shader()).unwrap().expect("a static mesh");
    assert_eq!(layout.outputs[&0][2], Component::Constant(1.0));
}

#[test]
fn the_vector_to_the_camera_in_the_tangent_frame_is_named_by_the_probe() {
    let layout = classify(&forward_shader()).unwrap().expect("a static mesh");
    // The rows of the frame are the tangent, the bitangent and the normal
    // with the handedness sign: the probe's vectors.
    assert_eq!(
        layout.outputs[&0][..3],
        [Component::ViewTangent(0), Component::ViewTangent(1), Component::ViewTangent(2)]
    );
}

/// As the shader of [`forward_shader`], with the vector from the camera to
/// the point (the wrong direction) at location 0.
fn reversed_view_shader() -> Module {
    let mut s = Frag::new();
    let position = s.located("in.var.POSITION", s.vec3, StorageClass::Input, 0);
    let tangent = s.located("in.var.TANGENT", s.uint, StorageClass::Input, 1);
    let camera = s.variable("View.CameraPos", s.vec3, StorageClass::Uniform);
    let out = s.located("out.var.VIEW", s.float, StorageClass::Output, 0);
    s.begin();
    let t_bits = s.load(s.uint, tangent);
    let t = unpack(&mut s, t_bits);
    let p = s.load(s.vec3, position);
    let eye = s.load(s.vec3, camera);
    let v = s.b.f_sub(s.vec3, None, p, eye).unwrap();
    let row = s.b.composite_construct(s.vec3, None, t).unwrap();
    let d = s.b.dot(s.float, None, row, v).unwrap();
    s.store(out, d);
    s.b.ret().unwrap();
    s.vertex_module()
}

#[test]
fn the_vector_from_the_camera_is_not_the_view_tangent() {
    let layout = classify(&reversed_view_shader()).unwrap().expect("a static mesh");
    assert!(matches!(layout.outputs[&0][..], [Component::Derived(_)]), "{:?}", layout.outputs[&0]);
}

#[test]
fn a_product_of_uniforms_and_constants_is_named_with_its_factor_and_leaves() {
    let layout = classify(&forward_shader()).unwrap().expect("a static mesh");
    let uniforms = |factor: f32, leaves: &[&str]| Component::Uniforms {
        factor,
        leaves: leaves.iter().map(|s| (*s).to_owned()).collect(),
    };
    let time = uniforms(2.0, &["Material.SpeedScale", "View.Time.x"]);
    assert_eq!(layout.outputs[&2][0], time);
    // A sum is not a product. It reads only uniforms, which are 0 on the
    // probe, so the probe reads it as a constant (the rule of the G-buffer
    // families, whose vertex shaders write such values).
    assert_eq!(layout.outputs[&2][1], Component::Constant(0.0));
    assert_eq!(
        layout.outputs[&3],
        [
            Component::Constant(1.0),
            Component::Constant(1.0),
            Component::Constant(1.0),
            uniforms(1.0, &["Instance.opacity", "Material.DifColor.w"])
        ]
    );
    // Two vertex shaders agree on a product only if it is the same.
    let pixel = pixel_shader(&[("in.var.TEXCOORD2", 2, 1)]);
    let other = VertexLayout {
        outputs: [(2, vec![uniforms(4.0, &["Material.SpeedScale", "View.Time.x"])])].into(),
        ..Default::default()
    };
    assert_eq!(bind(&pixel, &[&layout, &layout], &none()).unwrap()["in.var.TEXCOORD2"], time);
    assert!(bind(&pixel, &[&layout, &other], &none()).unwrap_err().contains("do not agree"));
}

#[test]
fn a_repeated_uniform_is_a_repeated_leaf() {
    let mut s = Frag::new();
    let position = s.located("in.var.POSITION", s.vec3, StorageClass::Input, 0);
    let gain = s.variable("Material.Gain", s.float, StorageClass::Uniform);
    let out = s.located("out.var.SQUARE", s.float, StorageClass::Output, 0);
    s.begin();
    let _ = s.load(s.vec3, position);
    let g = s.load(s.float, gain);
    let square = s.b.f_mul(s.float, None, g, g).unwrap();
    s.store(out, square);
    s.b.ret().unwrap();
    let layout = classify(&s.vertex_module()).unwrap().expect("a static mesh");
    assert_eq!(
        layout.outputs[&0],
        [Component::Uniforms { factor: 1.0, leaves: vec!["Material.Gain".into(), "Material.Gain".into()] }]
    );
}

/// A vertex shader that writes the colour alpha times a uniform and 2 at
/// location 0, and the colour alpha times the first UV at location 1.
fn scaled_colour_shader() -> Module {
    let mut s = Frag::new();
    let position = s.located("in.var.POSITION", s.vec3, StorageClass::Input, 0);
    let color = s.located("in.var.COLOR", s.vec4, StorageClass::Input, 1);
    let uv = s.located("in.var.TEXCOORD0", s.vec2, StorageClass::Input, 2);
    let opacity = s.variable("Material.Opacity", s.float, StorageClass::Uniform);
    let scaled = s.located("out.var.ALPHA", s.float, StorageClass::Output, 0);
    let two_streams = s.located("out.var.MIXED", s.float, StorageClass::Output, 1);
    let through_uniform = s.located("out.var.FLAG", s.float, StorageClass::Output, 2);
    let two = s.f(2.0);
    let one = s.f(1.0);
    s.begin();
    let _ = s.load(s.vec3, position);
    let c = s.load(s.vec4, color);
    let a = s.b.composite_extract(s.float, None, c, [3]).unwrap();
    let t = s.load(s.vec2, uv);
    let u = s.b.composite_extract(s.float, None, t, [0]).unwrap();
    let o = s.load(s.float, opacity);
    let ao = s.b.f_mul(s.float, None, a, o).unwrap();
    let product = s.b.f_mul(s.float, None, ao, two).unwrap();
    s.store(scaled, product);
    let au = s.b.f_mul(s.float, None, a, u).unwrap();
    s.store(two_streams, au);
    let flag = s.b.f_add(s.float, None, o, one).unwrap();
    s.store(through_uniform, flag);
    s.b.ret().unwrap();
    s.vertex_module()
}

#[test]
fn a_mesh_value_times_uniforms_is_named_with_the_mesh_value_and_the_product() {
    let layout = classify(&scaled_colour_shader()).unwrap().expect("a static mesh");
    assert_eq!(
        layout.outputs[&0],
        [Component::ScaledMesh {
            attribute: ColorAlpha,
            component: 0,
            factor: 2.0,
            leaves: vec!["Material.Opacity".into()]
        }]
    );
    // A product of two mesh values is not one mesh value: it stays derived.
    assert!(matches!(layout.outputs[&1][..], [Component::Derived(_)]), "{:?}", layout.outputs[&1]);
    // A value that reads a uniform, is the same on all probes and is no mesh
    // value times uniforms stays a constant (Illum and LayerBlend_V2 vertex
    // shaders write such values).
    assert_eq!(layout.outputs[&2], [Component::Constant(1.0)]);
}

/// WOR-640 review: a derived value that reads one member of the instance is
/// that instance value (`Table::mesh_source`). A vertex shader that makes the
/// input from something else gives it another source, so the vertex shaders
/// do not agree, whatever the larger group is.
#[test]
fn a_derived_value_that_is_an_instance_value_agrees_only_with_the_same_instance_value() {
    let pixel = pixel_shader(&[("in.var.DIRT", 0, 1)]);
    let derived = |from: &[&str]| Component::Derived(from.iter().map(|s| (*s).to_owned()).collect());
    let dirt = layout(0, vec![derived(&["Instance.dirt", "in.var.TANGENT"])]);
    let other = layout(0, vec![derived(&["in.var.TANGENT"])]);
    let instance: BTreeMap<String, String> = [("Instance.dirt".to_owned(), "Dirt".to_owned())].into();
    let why = bind(&pixel, &[&dirt, &dirt, &other], &instance).unwrap_err();
    assert!(why.contains("do not agree"), "{why}");
    // Two ways to make the same instance value agree.
    let also = layout(0, vec![derived(&["Instance.dirt", "in.var.BINORMAL"])]);
    assert_eq!(bind(&pixel, &[&dirt, &also], &instance).unwrap()["in.var.DIRT"], derived(&["Instance.dirt", "in.var.TANGENT"]));
    // With no instance member, neither is an instance value: they agree.
    assert!(bind(&pixel, &[&dirt, &dirt, &other], &none()).is_ok());
}

/// WOR-640 review: an array of textures or samplers (bindless) is a texture
/// read too.
#[test]
fn a_shader_with_an_array_of_textures_or_samplers_is_not_probed() {
    use rspirv::spirv::{Dim, ImageFormat};
    let images = vertex_shader_with(false, false, |s| {
        let image = s.b.type_image(s.float, Dim::Dim2D, 0, 0, 0, 1, ImageFormat::Unknown, None);
        let four = s.u(4);
        let array = s.b.type_array(image, four);
        s.variable("Deform", array, StorageClass::UniformConstant);
    });
    assert_eq!(classify(&images).unwrap(), None);
    let samplers = vertex_shader_with(false, false, |s| {
        let sampler = s.b.type_sampler();
        let array = s.b.type_runtime_array(sampler);
        s.variable("DeformSamplers", array, StorageClass::UniformConstant);
    });
    assert_eq!(classify(&samplers).unwrap(), None);
}

/// WOR-640 review: an integer output is named by its signed value, as the
/// tidy pass reads an integer (`integer_op`).
#[test]
fn a_signed_integer_output_is_named_by_its_signed_value() {
    let mut s = Frag::new();
    let position = s.located("in.var.POSITION", s.vec3, StorageClass::Input, 0);
    let out = s.located("out.var.INDEX", s.sint, StorageClass::Output, 0);
    let minus = s.i(-1);
    s.begin();
    s.load(s.vec3, position);
    s.store(out, minus);
    s.b.ret().unwrap();
    let layout = classify(&s.vertex_module()).unwrap().expect("a static mesh");
    assert_eq!(layout.outputs[&0], [Component::Constant(-1.0)]);
}

/// A name from the probe values keeps the uniforms that it reads and their
/// probe values; a name from the form of the value keeps none (WOR-975).
#[test]
fn a_name_from_the_probe_values_keeps_the_probe_values_of_its_uniforms() {
    let layout = classify(&vertex_shader(false, false)).unwrap().expect("a static mesh");
    // The position times `Mesh.PosScale`, 1 on the probe.
    let one = 1.0f32.to_bits();
    for (i, c) in ["x", "y", "z"].iter().enumerate() {
        let leaf = format!("Mesh.PosScale.{c}");
        assert_eq!(layout.assumed[&4][i], [Assumption { leaf, kind: Kind::F, bits: one }]);
    }
    // A mesh value that reads no uniform, and a derived value, assume nothing.
    assert!(layout.assumed[&0].iter().all(Vec::is_empty));
    assert_eq!(layout.assumed[&6], [Vec::<Assumption>::new()]);
    // A product of uniforms is the material's value: it assumes nothing.
    let product = classify(&uniform_shader()).unwrap().expect("a static mesh");
    assert_eq!(product.assumed[&0], [Vec::<Assumption>::new()]);

    // The pixel input gets the assumptions of each vertex shader that feeds it.
    let pixel = pixel_shader(&[("in.var.P", 4, 3), ("in.var.UV", 0, 2)]);
    let other = VertexLayout {
        outputs: [(4, all(Position, 3))].into(),
        assumed: [(4, vec![vec![Assumption { leaf: "Other.Bias".into(), kind: Kind::F, bits: 0 }], vec![], vec![]])].into(),
    };
    let found = assumed(&pixel, &[&layout, &other]).unwrap();
    let leaves: Vec<&str> = found["in.var.P.x"].iter().map(|a| a.leaf.as_str()).collect();
    assert_eq!(leaves, ["Mesh.PosScale.x", "Other.Bias"]);
    assert_eq!(found["in.var.P.y"].len(), 1);
    assert!(!found.contains_key("in.var.UV.x"));
}

/// A vertex shader whose outputs read a material uniform `Material.Ref`
/// in a form that is not a product: 0 `Ref + 0.5`, 1 the first UV
/// coordinate plus `Ref` times the position `x`.
fn reference_shader() -> Module {
    let mut s = Frag::new();
    let position = s.located("in.var.POSITION", s.vec3, StorageClass::Input, 0);
    let uv = s.located("in.var.TEXCOORD0", s.vec2, StorageClass::Input, 1);
    let reference = s.variable("Material.Ref", s.float, StorageClass::Uniform);
    let shifted = s.located("out.var.SHIFTED", s.float, StorageClass::Output, 0);
    let moved = s.located("out.var.MOVED", s.float, StorageClass::Output, 1);
    let half = s.f(0.5);
    s.begin();
    let p = s.load(s.vec3, position);
    let x = s.b.composite_extract(s.float, None, p, [0]).unwrap();
    let uv = s.load(s.vec2, uv);
    let u = s.b.composite_extract(s.float, None, uv, [0]).unwrap();
    let r = s.load(s.float, reference);
    let sum = s.b.f_add(s.float, None, r, half).unwrap();
    s.store(shifted, sum);
    let rx = s.b.f_mul(s.float, None, r, x).unwrap();
    let ux = s.b.f_add(s.float, None, u, rx).unwrap();
    s.store(moved, ux);
    s.b.ret().unwrap();
    s.vertex_module()
}

/// The names that the probe values give hold for the probe's uniform
/// values. With the material's values the shader gives other names
/// (WOR-975): the probe gives the material uniform 0.
#[test]
fn the_shader_probed_with_the_material_values_gives_the_names_for_that_material() {
    let probed = Probed::new(&reference_shader()).unwrap().expect("a static mesh");
    let layout = probed.layout();
    assert_eq!(layout.outputs[&0], [Component::Constant(0.5)]);
    assert_eq!(layout.outputs[&1], [mesh(Uv, 0)]);
    let reference = Assumption { leaf: "Material.Ref".into(), kind: Kind::F, bits: 0 };
    assert_eq!(layout.assumed[&0], [vec![reference.clone()]]);
    assert_eq!(layout.assumed[&1], [vec![reference]]);
    assert_eq!(classify(&reference_shader()).unwrap(), Some(layout));

    let value = |v: f32| move |kind: Kind, leaf: &str| (kind == Kind::F && leaf == "Material.Ref").then_some(v.to_bits());
    // The material's value is the probe's: the same names.
    assert_eq!(probed.layout_with(&value(0.0)).outputs, probed.layout().outputs);
    // Another value: another constant, and the UV moves with the position.
    let other = probed.layout_with(&value(0.25));
    assert_eq!(other.outputs[&0], [Component::Constant(0.75)]);
    assert_eq!(other.outputs[&1], [Component::Derived(vec!["Material.Ref".into(), "in.var.POSITION".into(), "in.var.TEXCOORD0".into()])]);
}

/// A vertex shader of a static mesh that also samples the texture `Ground`
/// at the UV: location 0 is the UV, location 1 the texel (HardSurface
/// `%TERRAIN_BLENDING`: the planet's ground colour under the vertex). With
/// `gather`, the texel is an `OpImageGather` of channel 0, as the game's
/// HardSurface vertex shader reads its planet textures.
fn ground_shader(gather: bool) -> Module {
    let mut s = Frag::new();
    let ground = s.texture("Ground");
    let position = s.located("in.var.POSITION", s.vec3, StorageClass::Input, 0);
    let uv = s.located("in.var.TEXCOORD0", s.vec2, StorageClass::Input, 1);
    let out_uv = s.located("out.var.UV", s.vec2, StorageClass::Output, 0);
    let out_ground = s.located("out.var.GROUND", s.vec4, StorageClass::Output, 1);
    let clip = s.output("gl_Position", s.vec4);
    s.b.decorate(clip, Decoration::BuiltIn, [Operand::BuiltIn(BuiltIn::Position)]);
    let (zero, one) = (s.f(0.0), s.f(1.0));
    s.begin();
    let p = s.load(s.vec3, position);
    let [x, y, z] = [0, 1, 2].map(|i| s.b.composite_extract(s.float, None, p, [i]).unwrap());
    let c = s.b.composite_construct(s.vec4, None, [x, y, z, one]).unwrap();
    s.store(clip, c);
    let t = s.load(s.vec2, uv);
    s.store(out_uv, t);
    let si = s.sampled(&ground);
    let texel = if gather {
        let channel = s.i(0);
        s.b.image_gather(s.vec4, None, si, t, channel, None, []).unwrap()
    } else {
        s.b.image_sample_explicit_lod(s.vec4, None, si, t, rspirv::spirv::ImageOperands::LOD, [Operand::IdRef(zero)]).unwrap()
    };
    s.store(out_ground, texel);
    s.b.ret().unwrap();
    s.vertex_module()
}

/// WOR-1335: when no vertex shader of a static mesh links, the last probe
/// takes those that read a texture. An output made from the texture is
/// named as such, never as the constant that the probe's texture gives;
/// every other output keeps its name. The binding has no source for it, so
/// the material's values decide whether its graph still reads it.
#[test]
fn a_value_that_a_vertex_shader_reads_from_a_texture_is_named_in_the_last_probe() {
    let shader = ground_shader(false);
    assert_eq!(classify(&shader).unwrap(), None);
    let layout = starbreaker_shadergraph::vertex::classify_with_vertex_textures(&shader).unwrap().expect("probed");
    assert_eq!(layout.outputs[&0], all(Uv, 2));
    assert_eq!(layout.outputs[&1], vec![Component::VertexTexture(vec!["Ground".into()]); 4]);
    let pixel = pixel_shader(&[("in.var.TEXCOORD0", 0, 2), ("in.var.TEXCOORD1", 1, 4)]);
    let binding = bind(&pixel, &[&layout], &none()).unwrap();
    assert_eq!(binding["in.var.TEXCOORD1.x"], Component::VertexTexture(vec!["Ground".into()]));
}

/// WOR-1335: the game's HardSurface terrain-blend vertex shader reads its
/// planet textures with `OpImageGather`, which no graph has. In the last
/// probe a gather is a value read from that texture, as a sample is; every
/// other translation still refuses it.
#[test]
fn a_texture_gather_in_the_last_probe_is_a_value_read_from_that_texture() {
    let shader = ground_shader(true);
    assert!(starbreaker_shadergraph::translate(&shader).is_err());
    let layout = starbreaker_shadergraph::vertex::classify_with_vertex_textures(&shader).unwrap().expect("probed");
    assert_eq!(layout.outputs[&0], all(Uv, 2));
    assert_eq!(layout.outputs[&1], vec![Component::VertexTexture(vec!["Ground".into()]); 4]);
}

/// A vertex shader that moves the position by the texel of `Water` at the UV
/// (Illum `%FLOAT_OCEAN_SURFACE`): location 0 is the moved position. With
/// `ground`, location 1 is a texel of `Ground`.
fn water_shader(ground: bool) -> Module {
    let mut s = Frag::new();
    let water = s.texture("Water");
    let ground = ground.then(|| s.texture("Ground"));
    let position = s.located("in.var.POSITION", s.vec3, StorageClass::Input, 0);
    let uv = s.located("in.var.TEXCOORD0", s.vec2, StorageClass::Input, 1);
    let out = s.located("out.var.POS", s.vec3, StorageClass::Output, 0);
    let out_ground = ground.is_some().then(|| s.located("out.var.GROUND", s.vec4, StorageClass::Output, 1));
    let zero = s.f(0.0);
    s.begin();
    let p = s.load(s.vec3, position);
    let t = s.load(s.vec2, uv);
    let read = |s: &mut Frag, texture| {
        let si = s.sampled(texture);
        s.b.image_sample_explicit_lod(s.vec4, None, si, t, rspirv::spirv::ImageOperands::LOD, [Operand::IdRef(zero)]).unwrap()
    };
    let texel = read(&mut s, &water);
    let moved: Vec<u32> = (0..3)
        .map(|i| {
            let (a, b) = (
                s.b.composite_extract(s.float, None, p, [i]).unwrap(),
                s.b.composite_extract(s.float, None, texel, [i]).unwrap(),
            );
            s.b.f_add(s.float, None, a, b).unwrap()
        })
        .collect();
    let moved = s.b.composite_construct(s.vec3, None, moved).unwrap();
    s.store(out, moved);
    if let (Some(ground), Some(out_ground)) = (&ground, out_ground) {
        let texel = read(&mut s, ground);
        s.store(out_ground, texel);
    }
    s.b.ret().unwrap();
    s.vertex_module()
}

/// WOR-4424: a texture that the table names as one that only moves the mesh
/// reads 0, so the moved position is that of the exported mesh. Without the
/// name, or with a texture that is not named, the shader is not that of a
/// static mesh, as before.
#[test]
fn a_texture_that_only_moves_the_mesh_leaves_it_at_rest() {
    let still = BTreeMap::from([("Water".to_owned(), "assumed: at rest".to_owned())]);
    let shader = water_shader(false);
    assert_eq!(classify(&shader).unwrap(), None);
    for absent in [false, true] {
        let layout = Probed::at_rest(&shader, absent, &still).unwrap().expect("a static mesh").layout();
        assert_eq!(layout.outputs[&0], all(Position, 3));
    }
    assert!(Probed::at_rest(&water_shader(true), false, &still).unwrap().is_none());
    // A sampler alone still stops the probe: no named texture explains it.
    let sampler = vertex_shader_with(false, false, |s| {
        let sampler = s.b.type_sampler();
        s.variable("Any", sampler, StorageClass::UniformConstant);
    });
    assert!(Probed::at_rest(&sampler, false, &still).unwrap().is_none());
}
