//! The binding table: the values of one material by the leaf names of its
//! shader.
//!
//! The table of each test is invented (family `Demo`). The last test reads
//! the tables that the crate ships and checks their shape only.

use std::collections::BTreeMap;

use starbreaker_shadergraph::binding::{Blend, LayerValues, MaterialValues, MeshSource, Table, TableBinding, tables};
use starbreaker_shadergraph::graph::{Deriv, Graph, Kind, Op, ScalarOp};
use starbreaker_shadergraph::module::size_name;
use starbreaker_shadergraph::variant::{Binding, LiveClass, Unpack, specialize};
use starbreaker_shadergraph::{LightingType, MeshAttribute, PalettePart};

#[test]
fn the_cloth_table_binds_all_three_texture_parameters() {
    let table = Table::parse(include_str!("../data/Cloth.json")).unwrap();
    for name in ["diffuseMap", "normalMap", "detailMap"] {
        assert!(table.material_textures.contains_key(name), "Cloth lost {name}");
    }
}

const DEMO: &str = r#"{
  "family": "Demo",
  "gbuffer_entry": "DemoPS",
  "material_block": "MAT.",
  "stage_input_prefix": "in.",
  "view_prefixes": ["VIEW."],
  "layer_words": {
    "ColRGB_Extra": [
      {"name": "Col", "component": 0, "shift": 24, "width": 8, "encode": "unorm_sqrt", "factors": ["material.Colour.0", "layer.Tint.0"]},
      {"name": "Col", "component": 1, "shift": 16, "width": 8, "encode": "unorm_sqrt", "factors": ["material.Colour.1", "layer.Tint.1"]},
      {"name": "Col", "component": 2, "shift": 8, "width": 8, "encode": "unorm_sqrt", "factors": ["material.Colour.2", "layer.Tint.2"]},
      {"name": "Extra", "shift": 0, "width": 8, "encode": "unorm", "factors": ["param.Extra"]}
    ],
    "Scale_Shine": [
      {"name": "Scale", "shift": 16, "width": 16, "encode": "half", "factors": ["param.Scale", "layer.Tiling"]},
      {"name": "Shine", "shift": 8, "width": 8, "encode": "unorm", "factors": ["material.Shine"], "divide": 255},
      {"name": "Model", "shift": 0, "width": 8, "encode": "uint", "factors": ["param.Model"]}
    ],
    "Flags": [
      {"name": "Index", "shift": 0, "width": 2, "encode": "uint", "factors": ["layer.Index"]},
      {"name": "Tinted", "shift": 2, "width": 1, "encode": "nonzero", "factors": ["layer.Index"]}
    ]
  },
  "palette": {
    "entries_prefix": "PAL[*].Entries[",
    "words": {
      "R_G": [
        {"part": "diffuse", "component": 0, "shift": 16, "width": 16},
        {"part": "diffuse", "component": 1, "shift": 0, "width": 16}
      ],
      "B_Gloss": [
        {"part": "diffuse", "component": 2, "shift": 16, "width": 16},
        {"part": "gloss", "shift": 0, "width": 16}
      ]
    }
  },
  "instance_words": {
    "INST.state": {
      "word": 0,
      "fields": [
        {"name": "Instance Wear", "shift": 0, "width": 8, "fold": false},
        {"name": "Instance Damage", "shift": 16, "width": 8}
      ]
    },
    "INST.paletteIndex": {"word": "has_palette"}
  },
  "instance_floats": {
    "Instance Dirt": 0.0,
    "INST.scale": 1.0
  },
  "instance_textures": {"DamageTex": [0.0, 0.0, 0.0, 0.0]},
  "view_textures": {"FogTex": {"channels": [0.0, 0.0, 0.0, 1.0], "assumed": "assumed: a test"}},
  "layer_textures": {},
  "material_textures": {},
  "engine_textures": {},
  "clamp_samplers": [],
  "lighting_models": {"0": "standard"}
}"#;

fn demo() -> Table {
    Table::parse(DEMO).expect("the demo table parses")
}

fn material() -> MaterialValues {
    let layer = LayerValues {
        sources: BTreeMap::from([
            ("material.Colour".to_owned(), vec![0.25, 1.0, 0.0]),
            ("layer.Tint".to_owned(), vec![1.0, 0.25, 1.0]),
            ("param.Extra".to_owned(), vec![0.5]),
            ("param.Scale".to_owned(), vec![2.0]),
            ("layer.Tiling".to_owned(), vec![0.75]),
            ("material.Shine".to_owned(), vec![51.0]),
            ("param.Model".to_owned(), vec![3.0]),
            ("layer.Index".to_owned(), vec![2.0]),
        ]),
        has_material: true,
    };
    MaterialValues {
        params: BTreeMap::from([
            ("Blend".to_owned(), vec![0.5]),
            ("Offset".to_owned(), vec![1.0, 2.0, 3.0, 4.0]),
            ("UseMask".to_owned(), vec![1.0]),
        ]),
        layers: BTreeMap::from([("Base".to_owned(), layer)]),
        has_palette: true,
        mesh: BTreeMap::from([
            ("in.TEXCOORD0.x".to_owned(), MeshSource::Attribute { attribute: MeshAttribute::Uv, component: 0 }),
            ("in.TEXCOORD0.w".to_owned(), MeshSource::Constant(1.0)),
            ("in.DIRT".to_owned(), MeshSource::Instance("Instance Dirt".to_owned())),
        ]),
        ..MaterialValues::default()
    }
}

#[test]
fn a_layer_word_is_packed_from_the_rules_of_its_fields() {
    let (table, m) = (demo(), material());
    let b = TableBinding::new(&table, &m);
    // sqrt(0.25 * 1) = 0.5 -> 128; sqrt(1 * 0.25) -> 128; 0 -> 0; 0.5 -> 128.
    assert_eq!(b.value(Kind::I, "MAT.Base.ColRGB_Extra"), Some(0x8080_0080));
    // half(2 * 0.75 = 1.5) = 0x3E00; 51 / 255 = 0.2 -> 51; model 3.
    assert_eq!(b.value(Kind::I, "MAT.Base.Scale_Shine"), Some(0x3E00_3303));
    // index 2, and the "tinted" bit.
    assert_eq!(b.value(Kind::I, "MAT.Base.Flags"), Some(0b110));
}

#[test]
fn a_word_with_a_source_that_the_material_does_not_have_has_no_value() {
    let (table, mut m) = (demo(), material());
    m.layers.get_mut("Base").unwrap().sources.remove("param.Extra");
    let b = TableBinding::new(&table, &m);
    assert_eq!(b.value(Kind::I, "MAT.Base.ColRGB_Extra"), None);
    assert_eq!(b.value(Kind::I, "MAT.Base.Flags"), Some(0b110));
    // A layer that the material does not have, and a word with no rule.
    assert_eq!(b.value(Kind::I, "MAT.Other.Flags"), None);
    assert_eq!(b.value(Kind::I, "MAT.Base.NoSuchWord"), None);
}

/// The engine loads a layer's material file like any material: a lighting
/// attribute that the file does not have is the loader's default, 0. A layer
/// with no material file has no such default.
#[test]
fn a_material_attribute_that_the_layer_material_does_not_have_is_0() {
    let (table, mut m) = (demo(), material());
    m.layers.get_mut("Base").unwrap().sources.remove("material.Shine");
    let b = TableBinding::new(&table, &m);
    // half(1.5) = 0x3E00; shine 0; model 3.
    assert_eq!(b.value(Kind::I, "MAT.Base.Scale_Shine"), Some(0x3E00_0003));
    m.layers.get_mut("Base").unwrap().has_material = false;
    let b = TableBinding::new(&table, &m);
    assert_eq!(b.value(Kind::I, "MAT.Base.Scale_Shine"), None);
}

#[test]
fn public_parameters_are_read_by_name_and_component() {
    let (table, m) = (demo(), material());
    let b = TableBinding::new(&table, &m);
    assert_eq!(b.value(Kind::F, "MAT.Blend"), Some(0.5f32.to_bits()));
    assert_eq!(b.value(Kind::F, "MAT.Offset.y"), Some(2.0f32.to_bits()));
    assert_eq!(b.value(Kind::F, "MAT.Offset.w"), Some(4.0f32.to_bits()));
    assert_eq!(b.value(Kind::B, "MAT.UseMask"), Some(1));
    assert_eq!(b.value(Kind::F, "MAT.Missing"), None);

    let blend = b.live("MAT.Blend", None, Unpack::Float).unwrap();
    assert_eq!((blend.name.as_str(), blend.component, blend.class), ("Blend", None, LiveClass::Parameter));
    let y = b.live("MAT.Offset.y", None, Unpack::Float).unwrap();
    assert_eq!((y.name.as_str(), y.component), ("Offset", Some(1)));
    let w = b.live("MAT.Offset.w", None, Unpack::Float).unwrap();
    assert_eq!((w.name.as_str(), w.component), ("Offset W", None));
}

#[test]
fn a_packed_field_gets_the_name_of_its_rule() {
    let (table, m) = (demo(), material());
    let b = TableBinding::new(&table, &m);
    let green = b.live("MAT.Base.ColRGB_Extra", Some((16, 8)), Unpack::Unorm).unwrap();
    assert_eq!((green.name.as_str(), green.component), ("Base Col", Some(1)));
    assert_eq!((green.class, green.foldable), (LiveClass::PackedField, true));
    let scale = b.live("MAT.Base.Scale_Shine", Some((16, 16)), Unpack::Half).unwrap();
    assert_eq!((scale.name.as_str(), scale.component), ("Base Scale", None));
    // The shader reads bits that no rule describes: the table is not for this shader.
    let err = b.live("MAT.Base.Scale_Shine", Some((0, 16)), Unpack::Half).unwrap_err();
    assert_eq!(err, "packed field without a rule: MAT.Base.Scale_Shine[0:16]");
}

#[test]
fn palette_and_instance_values() {
    let (table, mut m) = (demo(), material());
    let b = TableBinding::new(&table, &m);
    // The palette has no value in the material: the node tree connects it.
    assert_eq!(b.value(Kind::I, "PAL[*].Entries[1].R_G"), None);
    let green = b.live("PAL[*].Entries[1].R_G", Some((0, 16)), Unpack::Half).unwrap();
    assert_eq!(green.name, "Palette Entry 2 Diffuse");
    assert_eq!(green.component, Some(1));
    assert_eq!(green.class, LiveClass::Palette { entry: 2, part: PalettePart::Diffuse });
    assert!(!green.foldable);
    let gloss = b.live("PAL[*].Entries[0].B_Gloss", Some((0, 16)), Unpack::Half).unwrap();
    assert_eq!((gloss.name.as_str(), gloss.component), ("Palette Entry 1 Gloss", None));

    assert_eq!(b.value(Kind::I, "INST.state"), Some(0));
    let wear = b.live("INST.state", Some((0, 8)), Unpack::Unorm).unwrap();
    assert_eq!((wear.name.as_str(), wear.foldable, wear.class), ("Instance Wear", false, LiveClass::Parameter));
    assert!(b.live("INST.state", Some((16, 8)), Unpack::Unorm).unwrap().foldable);
    assert_eq!(b.value(Kind::I, "INST.paletteIndex"), Some(1));
    assert_eq!(b.value(Kind::F, "INST.scale"), Some(1.0f32.to_bits()));
    assert_eq!(b.constant_texture("DamageTex"), Some([0.0; 4]));
    assert_eq!(b.constant_texture("Other"), None);
    assert_eq!(b.constant_texture("FogTex"), Some([0.0, 0.0, 0.0, 1.0]));

    m.has_palette = false;
    assert_eq!(TableBinding::new(&table, &m).value(Kind::I, "INST.paletteIndex"), Some(0));
}

#[test]
fn stage_inputs_come_from_the_mesh_binding() {
    let (table, m) = (demo(), material());
    let b = TableBinding::new(&table, &m);
    assert!(b.external("in.TEXCOORD0.x"));
    assert!(b.external("VIEW.sun.x"));
    assert!(!b.external("MAT.Blend"));
    // A component that the vertex shader sets to a constant.
    assert!(!b.external("in.TEXCOORD0.w"));
    assert_eq!(b.constant("in.TEXCOORD0.w"), Some(1.0));
    // A value that the vertex shader makes from data of the instance.
    assert!(!b.external("in.DIRT"));
    assert_eq!(b.value(Kind::F, "in.DIRT"), Some(0.0f32.to_bits()));
    assert_eq!(b.live("in.DIRT", None, Unpack::Float).unwrap().name, "Instance Dirt");
    // A stage input that the vertex stage did not explain stays a leaf; the
    // writer of the graph file refuses it.
    assert!(b.external("in.TEXCOORD7.x"));
}

/// `half(word >> 16) * mesh u + (index == 2 ? wear : 0)`
#[test]
fn the_table_binding_drives_a_variant() {
    let mut g = Graph::new();
    let word = g.leaf(Kind::I, "MAT.Base.Scale_Shine");
    let sixteen = g.int(16);
    let top = g.op(ScalarOp::Shr, &[word, sixteen]);
    let scale = g.op(ScalarOp::Half, &[top]);
    let u = g.leaf(Kind::F, "in.TEXCOORD0.x");
    let scaled = g.op(ScalarOp::Mul, &[scale, u]);
    let flags = g.leaf(Kind::I, "MAT.Base.Flags");
    let (three, two) = (g.int(3), g.int(2));
    let index = g.op(ScalarOp::BAnd, &[flags, three]);
    let is_two = g.op(ScalarOp::IEq, &[index, two]);
    let state = g.leaf(Kind::I, "INST.state");
    let mask = g.int(0xFF);
    let wear = g.op(ScalarOp::BAnd, &[state, mask]);
    let wear = g.op(ScalarOp::U2F, &[wear]);
    let byte = g.float(1.0 / 255.0);
    let wear = g.op(ScalarOp::Mul, &[wear, byte]);
    let zero = g.float(0.0);
    let chosen = g.select(is_two, wear, zero);
    let out = g.op(ScalarOp::Add, &[scaled, chosen]);

    let (table, m) = (demo(), material());
    let v = specialize(&g, &[out], &TableBinding::new(&table, &m)).unwrap();
    assert_eq!(v.structural, BTreeMap::from([("MAT.Base.Flags[0:2]".to_owned(), 2)]));
    let live: Vec<(&str, Option<f32>)> = v.live.iter().map(|(k, l)| (k.as_str(), l.value)).collect();
    assert_eq!(live, [("live:Base Scale", Some(1.5)), ("live:Instance Wear", Some(0.0))]);
}

/// The normal of a hair card, `normalize(cross(ddy(P), ddx(P)))`, with the
/// position in `in.var.TEXCOORD5`. With no pixel input for the tangent (no
/// normal map) a constant for each derivative made the cross product 0 and
/// the normalize 0 / 0, a NaN (WOR-893). The derivatives are the mesh tangent
/// and bitangent times the table value, with or without a pixel input.
#[test]
fn the_position_derivative_is_the_tangent_frame_also_with_no_tangent_input() {
    let mut g = Graph::new();
    let p: Vec<_> = ["x", "y", "z"].iter().map(|c| g.leaf(Kind::F, &format!("in.var.TEXCOORD5.{c}"))).collect();
    let dy: Vec<_> = p.iter().map(|&c| g.deriv(Deriv::Dy, c)).collect();
    let dx: Vec<_> = p.iter().map(|&c| g.deriv(Deriv::Dx, c)).collect();
    let mut cross = Vec::new();
    for (i, j) in [(1, 2), (2, 0), (0, 1)] {
        let a = g.op(ScalarOp::Mul, &[dy[i], dx[j]]);
        let b = g.op(ScalarOp::Mul, &[dy[j], dx[i]]);
        cross.push(g.op(ScalarOp::Sub, &[a, b]));
    }
    let squares: Vec<_> = cross.iter().map(|&c| g.op(ScalarOp::Mul, &[c, c])).collect();
    let sum = g.op(ScalarOp::Add, &[squares[0], squares[1]]);
    let sum = g.op(ScalarOp::Add, &[sum, squares[2]]);
    let length = g.op(ScalarOp::Sqrt, &[sum]);
    let normal: Vec<_> = cross.iter().map(|&c| g.op(ScalarOp::Div, &[c, length])).collect();

    let all = tables().unwrap();
    let hair = all.iter().find(|t| t.family == "HairPBR").unwrap();
    let attribute = |attribute, component| MeshSource::Attribute { attribute, component };
    let mut m = MaterialValues::default();
    for c in 0..3u8 {
        let name = format!("in.var.TEXCOORD5.{}", ["x", "y", "z"][c as usize]);
        m.mesh.insert(name, attribute(MeshAttribute::Position, c));
    }
    let leaves = |m: &MaterialValues| {
        let v = specialize(&g, &normal, &TableBinding::new(hair, m)).unwrap();
        for &r in &v.roots {
            let bits = v.graph.const_bits(r);
            assert!(bits.is_none_or(|b| f32::from_bits(b).is_finite()), "a constant normal: {bits:?}");
        }
        let mut names: Vec<String> = v
            .graph
            .live(&v.roots)
            .into_iter()
            .filter_map(|n| match &v.graph.node(n).op {
                Op::Leaf(name) => Some(name.clone()),
                _ => None,
            })
            .collect();
        names.sort();
        names
    };
    // No pixel input for the tangent frame: the mesh attributes.
    let frame = ["mesh.bitangent.x", "mesh.bitangent.y", "mesh.bitangent.z", "mesh.tangent.x", "mesh.tangent.y", "mesh.tangent.z"];
    assert_eq!(leaves(&m), frame);
    // With pixel inputs for them: those inputs.
    for c in 0..3u8 {
        let x = ["x", "y", "z"][c as usize];
        m.mesh.insert(format!("in.var.TEXCOORD2.{x}"), attribute(MeshAttribute::Tangent, c));
        m.mesh.insert(format!("in.var.TEXCOORD3.{x}"), attribute(MeshAttribute::Bitangent, c));
    }
    let inputs: Vec<String> = ["2", "3"].iter().flat_map(|t| ["x", "y", "z"].map(|c| format!("in.var.TEXCOORD{t}.{c}"))).collect();
    assert_eq!(leaves(&m), inputs);
}

/// The materials whose vertex colour has packed values (`packed_color`): in
/// `Vegetation` a parameter has to say it too.
#[test]
fn the_plant_tables_name_the_materials_with_a_packed_vertex_colour() {
    let tables = starbreaker_shadergraph::binding::tables().unwrap();
    let applies = |family: &str, mask: &str, parameter: Option<f32>| {
        let rule = tables.iter().find(|t| t.family == family).unwrap().packed_color.clone().unwrap();
        rule.applies(mask, |name| parameter.filter(|_| name == "PackedVertexData"))
    };
    assert!(applies("Organic", "%BLENDLAYER%ORGANIC_WIND_BENDING", None));
    assert!(!applies("Organic", "%BLENDLAYER", None));
    assert!(applies("Vegetation", "%WIND_BENDING_VEGETATION", Some(1.0)));
    assert!(!applies("Vegetation", "%WIND_BENDING_VEGETATION", Some(0.0)));
    assert!(!applies("Vegetation", "%WIND_BENDING_VEGETATION", None));
    assert!(!applies("Vegetation", "", Some(1.0)));
}

/// HardSurface (`mesh_steps`, WOR-1219): each screen derivative of the
/// position and of both UV sets is the mesh step of its axis and component,
/// with no factor; a derivative of any other input stays in the graph. The
/// rule names the variants by their flags.
#[test]
fn hard_surface_derivatives_of_the_position_and_the_uv_sets_are_mesh_steps() {
    let all = tables().unwrap();
    let hard = all.iter().find(|t| t.family == "HardSurface").unwrap();
    let rule = hard.mesh_steps.as_ref().unwrap();
    assert!(rule.applies("%PARALLAX_OCCLUSION_MAPPING%MACRO_HEIGHT_MAP%USE_UV2_FOR_MACRO_MAPS%WEAR_BLEND"));
    assert!(!rule.applies("%PARALLAX_OCCLUSION_MAPPING%USE_UV2_FOR_MACRO_MAPS"));

    let attribute = |attribute, component| MeshSource::Attribute { attribute, component };
    let mut m = MaterialValues::default();
    m.mesh.insert("in.P.y".into(), attribute(MeshAttribute::Position, 1));
    m.mesh.insert("in.UV.x".into(), attribute(MeshAttribute::Uv, 0));
    m.mesh.insert("in.UV2.y".into(), attribute(MeshAttribute::Uv2, 1));
    m.mesh.insert("in.N.x".into(), attribute(MeshAttribute::Normal, 0));
    let mut g = Graph::new();
    let mut roots = Vec::new();
    for leaf in ["in.P.y", "in.UV.x", "in.UV2.y"] {
        let x = g.leaf(Kind::F, leaf);
        roots.push(g.deriv(Deriv::Dx, x));
        roots.push(g.deriv(Deriv::Dy, x));
    }
    let v = specialize(&g, &roots, &TableBinding::new(hard, &m)).unwrap();
    let names: Vec<String> = v
        .roots
        .iter()
        .map(|&r| match &v.graph.node(r).op {
            Op::Leaf(name) => name.clone(),
            other => panic!("not a leaf: {other:?}"),
        })
        .collect();
    let want = [
        "mesh.position_step_x.y", "mesh.position_step_y.y", "mesh.uv_step_x.x", "mesh.uv_step_y.x", "mesh.uv2_step_x.y", "mesh.uv2_step_y.y",
    ];
    assert_eq!(names, want);
    // The normal has no step: its derivative stays.
    let n = g.leaf(Kind::F, "in.N.x");
    let dn = g.deriv(Deriv::Dx, n);
    let kept = specialize(&g, &[dn], &TableBinding::new(hard, &m)).unwrap();
    assert!(matches!(kept.graph.node(kept.roots[0]).op, Op::Deriv(_)));
}

#[test]
fn a_table_with_a_defect_is_refused() {
    let overlap = DEMO.replace(r#""name": "Model", "shift": 0, "width": 8"#, r#""name": "Model", "shift": 4, "width": 8"#);
    let err = Table::parse(&overlap).unwrap_err();
    assert!(err.contains("Scale_Shine") && err.contains("overlap"), "{err}");
    let wide = DEMO.replace(r#""shift": 16, "width": 16, "encode": "half""#, r#""shift": 24, "width": 16, "encode": "half""#);
    assert!(Table::parse(&wide).unwrap_err().contains("Scale_Shine"));
    let unknown = DEMO.replace(r#""family": "Demo","#, r#""family": "Demo", "extra": 1,"#);
    assert!(Table::parse(&unknown).is_err());
    let no_note = DEMO.replace(r#""assumed": "assumed: a test"}},"#, r#""assumed": ""}},"#);
    assert!(Table::parse(&no_note).unwrap_err().contains("FogTex"));
}

#[test]
fn the_glass_fog_volume_is_no_fog() {
    // GlassPBR_PS with the runtime flag %_RT_FOG: VolFog_Apply (volumetricFog
    // in the shader include) makes the inscatter vf.xyz and the outscatter
    // vf.w. (0, 0, 0, 1) gives the values of the shader with no fog, 0 and 1.
    let all = tables().unwrap();
    let glass = all.iter().find(|t| t.family == "GlassPBR").unwrap();
    assert_eq!(glass.view_textures["VolFog_Texture"].channels, [0.0, 0.0, 0.0, 1.0]);
}

#[test]
fn the_planet_probe_of_an_interior_window_is_no_planet() {
    // GetInteriorEmissive (shader include Interior) lights the room behind the
    // window with roomTint * (emissive + ambient), ambient = envMapCUBE *
    // LightAmbientMultiplier. An export has no planet, so its probe adds 0
    // (WOR-2577).
    let all = tables().unwrap();
    let hard = all.iter().find(|t| t.family == "HardSurface").unwrap();
    assert_eq!(hard.view_textures["envMapCUBE"].channels, [0.0, 0.0, 0.0, 1.0]);
}

#[test]
fn the_glass_emissive_image_is_read_at_the_mesh_uv() {
    // GlassPBR's emissive map (renderToTextureLib): RTT_GetUVOffsetScale is
    // RenderToTextureSizeParams[0], the shader reads at uv * zw + xy. The
    // values are those of UIPlane, the other family that reads the image.
    let all = tables().unwrap();
    let glass = all.iter().find(|t| t.family == "GlassPBR").unwrap();
    let plane = all.iter().find(|t| t.family == "UIPlane").unwrap();
    for c in ["x", "y", "z", "w"] {
        for row in 0..2 {
            let leaf = format!("PER_INSTANCE.RenderToTextureSizeParams[{row}].{c}");
            assert_eq!(glass.view_constants[&leaf].value, plane.view_constants[&leaf].value, "{leaf}");
        }
    }
    // The texture matrix of the slot: the material value TexCoordMatrix, row by row.
    for (row, c, at) in [(0, "x", 0), (0, "y", 1), (1, "x", 4), (3, "w", 15)] {
        let rule = &glass.material_attributes[&format!("PER_MATERIAL.MatDecalOverlayTCMatrix[{row}].{c}")];
        assert_eq!((rule.attribute.as_str(), rule.absent.is_none()), (format!("TexSlot9.TexCoordMatrix.{at}").as_str(), true));
    }
}

#[test]
fn the_illum_hologram_is_read_at_the_place_on_the_whole_picture() {
    // Illum %HOLOGRAPHIC_PROJECTION: screenUV = screenProj.xy / screenProj.w *
    // g_RenderOffsetAndScale.zw + .xy (frag_get_vert_inputs, vertexLib), then
    // times g_RenderResolution.xy. The render of a whole picture is offset 0
    // and scale 1; the size is that of the other interference holograms.
    let all = tables().unwrap();
    let illum = all.iter().find(|t| t.family == "Illum").unwrap();
    let hologram = all.iter().find(|t| t.family == "Hologram").unwrap();
    for (c, value) in [("x", 0.0), ("y", 0.0), ("z", 1.0), ("w", 1.0)] {
        assert_eq!(illum.view_constants[&format!("CB_PER_VIEW_COMMON.g_RenderOffsetAndScale.{c}")].value, value, "{c}");
    }
    for leaf in ["g_RenderResolution.x", "g_RenderResolution.y", "g_Time.x"] {
        let leaf = format!("CB_PER_VIEW_COMMON.{leaf}");
        assert_eq!(illum.view_constants[&leaf].value, hologram.view_constants[&leaf].value, "{leaf}");
    }
}

#[test]
fn the_decal_render_to_texture_image_is_read_at_the_mesh_uv() {
    // MeshDecal with USE_RTT_UV_FOR_DIFFUSE reads its diffuse image at
    // uv * RTT_GetUVOffsetScale().zw + .xy (renderToTextureLib), the same
    // helper as UIPlane, so the offset and size are those of UIPlane.
    let all = tables().unwrap();
    let decal = all.iter().find(|t| t.family == "MeshDecal").unwrap();
    let plane = all.iter().find(|t| t.family == "UIPlane").unwrap();
    for c in ["x", "y", "z", "w"] {
        let leaf = format!("PER_INSTANCE.RenderToTextureSizeParams[0].{c}");
        assert_eq!(decal.view_constants[&leaf].value, plane.view_constants[&leaf].value, "{leaf}");
    }
    // The flags (premultiplied source): none, as for UIPlane.
    let flags = "PER_INSTANCE.RenderToTextureSizeParams[1].w";
    assert_eq!(decal.instance_floats[flags], plane.view_constants[flags].value);
}

#[test]
fn the_shipped_tables_parse() {
    let all = tables().expect("the shipped tables parse");
    for family in ["HardSurface", "Illum", "MeshDecal", "LayerBlend_V2", "HumanSkin_V2", "Eye", "HairPBR"] {
        assert!(all.iter().any(|t| t.family == family), "{family}");
    }
    // The layers of both families are the same struct of the shader includes.
    let hard_surface = all.iter().find(|t| t.family == "HardSurface").unwrap();
    let layer_blend = all.iter().find(|t| t.family == "LayerBlend_V2").expect("a table for LayerBlend_V2");
    assert_eq!(layer_blend.layer_words, hard_surface.layer_words);
    for t in &all {
        match &t.gbuffer_entry {
            Some(entry) => assert!(
                !entry.is_empty() && !t.lighting_models.is_empty() && t.forward.iter().all(|p| p.flag.is_some()),
                "{}",
                t.family
            ),
            None => assert!(!t.forward.is_empty(), "{}", t.family),
        }
    }
    for family in ["Hologram", "HologramCIG", "UIPlane", "UIMesh"] {
        assert!(all.iter().any(|t| t.family == family && !t.forward.is_empty()), "{family}");
    }
    // Only a family with layers has layer words (the character families have none).
    assert!(!hard_surface.layer_words.is_empty());
}

/// The non-massive instance word `glowB_dissolveBiasScale…` is one struct of
/// the shader include `FXConstantDefs` for every family: `HairPBR` with
/// `%HAIR_STRANDS` reads it too (WOR-1117), and the `HumanSkin_V2` pixel
/// shaders with `%_RT_DISSOLVE` (5.0 PTU, WOR-1461) read its dissolve scale
/// through `frag_get_vert_inputs` (shader include `vertexLib`); both with the
/// rule of `HardSurface`.
#[test]
fn hair_and_skin_have_the_instance_glow_dissolve_word() {
    let all = tables().unwrap();
    let leaf = "cbInstanceBuffer.InstanceBuffer[*].nonMassInstData.glowB_dissolveBiasScale_skinningExtraWeights_projEffects_unused";
    let rule = |family: &str| all.iter().find(|t| t.family == family).unwrap().instance_words.get(leaf).cloned();
    assert!(rule("HardSurface").is_some());
    assert_eq!(rule("HairPBR"), rule("HardSurface"));
    assert_eq!(rule("HumanSkin_V2"), rule("HardSurface"));
}

/// The instance glow (`instData.glow`, three half floats in two instance
/// words) is the only glow of a `*_Linked` material: the shader adds it as
/// `glow * GetPerInstanceGlowFactor()` (`CalculateEmissive`, WOR-1381). In
/// the families that read it this way, it is one live vector input
/// `Instance Glow` that never folds (the add-on drives it from the linked
/// lights), and the factor (`_TintOverWrite_Opacity_fAlphaRef_GlowFactor.w`)
/// is the material's `$GlowFactor`, which the export derives as the engine's
/// CPU does (0, 1 or 2, WOR-1463). A material without it has no value.
#[test]
fn the_instance_glow_is_a_live_vector_input_scaled_by_the_material_glow_factor() {
    let all = tables().unwrap();
    let rg = "cbInstanceBuffer.InstanceBuffer[*].nonMassInstData.glowRG";
    let b = "cbInstanceBuffer.InstanceBuffer[*].nonMassInstData.glowB_dissolveBiasScale_skinningExtraWeights_projEffects_unused";
    let factor = "PER_MATERIAL._TintOverWrite_Opacity_fAlphaRef_GlowFactor.w";
    let m = MaterialValues { attributes: [("$GlowFactor".to_owned(), vec![2.0])].into(), ..MaterialValues::default() };
    let none = MaterialValues::default();
    for family in ["MeshDecal", "Illum", "HardSurface"] {
        let table = all.iter().find(|t| t.family == family).unwrap();
        let binding = TableBinding::new(table, &m);
        for (leaf, field, component) in [(rg, (16, 16), 0), (rg, (0, 16), 1), (b, (16, 16), 2)] {
            let live = binding.live(leaf, Some(field), Unpack::Half).unwrap();
            assert_eq!((live.name.as_str(), live.component, live.foldable), ("Instance Glow", Some(component), false), "{family} {leaf}");
        }
        assert!(!table.view_constants.contains_key(factor), "{family}");
        assert_eq!(binding.value(Kind::F, factor), Some(2.0f32.to_bits()), "{family}");
        assert_eq!(TableBinding::new(table, &none).value(Kind::F, factor), None, "{family}");
    }
}

/// A pass with no blend state and no `IgnoreMaterialState` (`Monitor`) takes
/// its blend from the material: additive with the additive flag, an alpha
/// blend with an opacity below 1, else none.
#[test]
fn a_pass_with_the_material_state_blends_as_the_material_says() {
    let all = tables().expect("the shipped tables parse");
    let monitor = all.iter().find(|t| t.family == "Monitor").expect("the Monitor table");
    let blend = |additive, opacity| monitor.pass(&[], additive, opacity).unwrap().blend;
    assert_eq!(blend(true, 0.5), Some(Blend::Additive));
    assert_eq!(blend(false, 0.08), Some(Blend::Alpha));
    assert_eq!(blend(false, 1.0), Some(Blend::Opaque));
    assert!(monitor.pass(&[], false, 0.5).unwrap().runtime_flags.is_empty());
}

/// The demo table with forward passes in place of the G-buffer entry.
fn forward_table() -> Table {
    let passes = r#""forward": [
        {"entry": "ShadowPS", "flag": "SHADOW", "blend": "dual_source"},
        {"entry": "PlainPS", "blend": "additive", "alpha_blend_flag": "%_RT_BLEND"}
    ],"#;
    Table::parse(&DEMO.replace(r#""gbuffer_entry": "DemoPS","#, passes)).expect("the table parses")
}

#[test]
fn a_material_takes_the_first_forward_pass_whose_flag_it_has() {
    let t = forward_table();
    let flags = |f: &[&str]| f.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
    let shadow = t.pass(&flags(&["OTHER", "SHADOW"]), false, 1.0).unwrap();
    assert_eq!((shadow.entry.as_str(), shadow.blend), ("ShadowPS", Some(Blend::DualSource)));
    assert!(shadow.runtime_flags.is_empty());
    // No flag: the pass of all other materials. The additive flag of the
    // material decides its blend and its runtime flag.
    let additive = t.pass(&flags(&["OTHER"]), true, 1.0).unwrap();
    assert_eq!((additive.entry.as_str(), additive.blend), ("PlainPS", Some(Blend::Additive)));
    assert!(additive.runtime_flags.is_empty());
    let blended = t.pass(&[], false, 1.0).unwrap();
    assert_eq!((blended.blend, blended.runtime_flags), (Some(Blend::Alpha), vec!["%_RT_BLEND".to_owned()]));
    // A G-buffer table has one pass with no blend.
    let gbuffer = demo().pass(&flags(&["SHADOW"]), true, 1.0).unwrap();
    assert_eq!((gbuffer.entry.as_str(), gbuffer.blend), ("DemoPS", None));
}

/// DEPTHPASS draws a depth-only pass then the alpha-blended UIMeshPS.
/// Without it the SINGLE_PASS_ADDITIVE_BLENDING flag selects additive colour.
#[test]
fn uimesh_keeps_its_depth_and_single_additive_techniques() {
    let all = tables().expect("the shipped tables parse");
    let ui = all.iter().find(|t| t.family == "UIMesh").unwrap();
    let depth = ui.pass(&["DEPTHPASS".into()], false, 1.0).unwrap();
    assert_eq!((depth.entry.as_str(), depth.blend), ("UIMeshPS", Some(Blend::Alpha)));
    assert_eq!(depth.alpha_entry, None);
    let single = ui.pass(&["SINGLE_PASS_ADDITIVE_BLENDING".into()], false, 1.0).unwrap();
    assert_eq!((single.entry.as_str(), single.blend), ("UIMeshAdditivePS", Some(Blend::Additive)));
    assert_eq!(single.alpha_entry, None);
}

/// The engine draws an `Illum` material with an opacity below 1 or the
/// additive flag only in its transparent pass: technique `General`, pass
/// `p0`, `IlluminationPS`. That pass has no blend state, so it blends as the
/// material says. Its object flags are its own: the cache compiles
/// `IlluminationPS` with `%_RT_OBJECT_TINT` and `%_RT_DISSOLVE`, never with
/// the G-buffer's `%_RT_MOTION_VECTORS` or `%_RT_EMISSIVE`. An opaque
/// material keeps the G-buffer pass.
#[test]
fn illum_draws_a_transparent_material_in_its_forward_pass() {
    let all = tables().expect("the shipped tables parse");
    let illum = all.iter().find(|t| t.family == "Illum").expect("the Illum table");
    let opaque = illum.pass(&[], false, 1.0).unwrap();
    assert_eq!((opaque.entry.as_str(), opaque.blend), ("IlluminationZPassPS", None));
    assert_eq!(opaque.runtime_flags, illum.runtime_flags);
    let object = ["%_RT_OBJECT_TINT".to_owned(), "%_RT_DISSOLVE".to_owned()];
    let faded = illum.pass(&[], false, 0.5).unwrap();
    assert_eq!((faded.entry.as_str(), faded.blend), ("IlluminationPS", Some(Blend::Alpha)));
    assert_eq!(faded.runtime_flags, object);
    let additive = illum.pass(&[], true, 1.0).unwrap();
    assert_eq!((additive.entry.as_str(), additive.blend), ("IlluminationPS", Some(Blend::Additive)));
    assert_eq!(additive.runtime_flags, object);
    assert!(illum.lit.is_some(), "the transparent pass is lit");
    // The engine draws a material with `DECAL` as a decal: it keeps the G-buffer pass.
    let decal = illum.pass(&["DECAL".to_owned()], false, 0.5).unwrap();
    assert_eq!((decal.entry.as_str(), decal.blend), ("IlluminationZPassPS", None));
}

/// When the cache has no G-buffer shader for the flags, the export can take
/// the transparent pass for any opacity (WOR-964): an opaque material then
/// blends as the material says, with the pass's own runtime flags. A pure
/// forward table and a decal have no such pass.
#[test]
fn the_transparent_pass_is_there_for_any_opacity_of_a_g_buffer_family() {
    let all = tables().expect("the shipped tables parse");
    let illum = all.iter().find(|t| t.family == "Illum").expect("the Illum table");
    let opaque = illum.transparent_pass(&[], false, 1.0).unwrap();
    assert_eq!((opaque.entry.as_str(), opaque.blend), ("IlluminationPS", Some(Blend::Opaque)));
    assert_eq!(opaque.runtime_flags, ["%_RT_OBJECT_TINT".to_owned(), "%_RT_DISSOLVE".to_owned()]);
    let faded = illum.transparent_pass(&[], false, 0.5).unwrap();
    assert_eq!(faded.blend, Some(Blend::Alpha));
    assert_eq!(illum.transparent_pass(&["DECAL".to_owned()], false, 1.0), None);
    let uimesh = all.iter().find(|t| t.family == "UIMesh").expect("the UIMesh table");
    assert_eq!(uimesh.transparent_pass(&[], false, 1.0), None);
}

#[test]
fn a_transparent_pass_is_for_a_g_buffer_family_and_blends_as_the_material_says() {
    let pass = r#""transparent": {"entry": "T", "blend": "opaque", "material_state": true},"#;
    let forward = DEMO.replace(r#""gbuffer_entry": "DemoPS","#, &format!(r#""forward": [{{"entry": "F", "blend": "additive"}}], {pass}"#));
    assert!(Table::parse(&forward).unwrap_err().contains("transparent pass"));
    let fixed = DEMO.replace(r#""gbuffer_entry": "DemoPS","#, r#""gbuffer_entry": "DemoPS", "transparent": {"entry": "T", "blend": "alpha"},"#);
    assert!(Table::parse(&fixed).unwrap_err().contains("transparent pass"));
    let good = DEMO.replace(r#""gbuffer_entry": "DemoPS","#, &format!(r#""gbuffer_entry": "DemoPS", {pass}"#));
    assert!(Table::parse(&good).is_ok());
    // Only the transparent pass has its own runtime flags: a pure forward
    // pass takes the table's.
    let own = r#""forward": [{"entry": "F", "blend": "additive", "runtime_flags": ["%_RT_FOG"]}],"#;
    let forward_flags = DEMO.replace(r#""gbuffer_entry": "DemoPS","#, own);
    assert!(Table::parse(&forward_flags).unwrap_err().contains("runtime flags"));
}

#[test]
fn a_forward_table_with_no_pass_for_the_flags_gives_no_pass() {
    let only_flagged = r#""forward": [{"entry": "ShadowPS", "flag": "SHADOW", "blend": "premultiplied"}],"#;
    let t = Table::parse(&DEMO.replace(r#""gbuffer_entry": "DemoPS","#, only_flagged)).unwrap();
    assert_eq!(t.pass(&[], false, 1.0), None);
}

#[test]
fn a_table_has_a_g_buffer_entry_or_forward_passes() {
    let both = DEMO.replace(r#""gbuffer_entry": "DemoPS","#, r#""gbuffer_entry": "DemoPS", "forward": [{"entry": "F", "blend": "additive"}],"#);
    assert!(Table::parse(&both).unwrap_err().contains("each forward pass has a flag"));
    let neither = DEMO.replace(r#""gbuffer_entry": "DemoPS","#, "");
    assert!(Table::parse(&neither).unwrap_err().contains("not neither"));
}

/// A G-buffer family whose technique has no Z pass for a flag (HairPBR
/// `%HAIR_CAP`: only `HairPS`, alpha blended): the flag selects a forward
/// pass in place of the G-buffer pass. Other materials keep the G-buffer.
#[test]
fn a_flag_selects_a_forward_pass_in_place_of_the_g_buffer_pass() {
    let flagged = r#""gbuffer_entry": "DemoPS", "forward": [{"entry": "CapPS", "flag": "CAP", "blend": "alpha"}],"#;
    let t = Table::parse(&DEMO.replace(r#""gbuffer_entry": "DemoPS","#, flagged)).expect("the table parses");
    let cap = t.pass(&["CAP".to_owned()], false, 1.0).unwrap();
    assert_eq!((cap.entry.as_str(), cap.blend), ("CapPS", Some(Blend::Alpha)));
    let other = t.pass(&["OTHER".to_owned()], false, 1.0).unwrap();
    assert_eq!((other.entry.as_str(), other.blend), ("DemoPS", None));
}

/// A layer texture with no file: the table gives the channels for six of the
/// slots. Each such value is assumed (the game data does not say which
/// texture the game binds), so each has a note that says so and names the
/// place in the hand-made shader that does the same thing.
#[test]
fn each_value_for_a_texture_with_no_file_is_marked_as_assumed() {
    let all = tables().expect("the shipped tables parse");
    let hard = all.iter().find(|t| t.family == "HardSurface").expect("the HardSurface table");
    for slot in ["Diffuse", "Normal", "Gloss", "Height", "Specular", "Detail", "Blend"] {
        let absent = hard.layer_textures[slot].absent.as_ref().unwrap_or_else(|| panic!("{slot} has no value"));
        let note = &absent.assumed;
        assert!(note.starts_with("assumed"), "{slot}: {note}");
        assert!(note.contains("blender_addon/") && note.contains(".py:"), "{slot}: {note}");
    }
    // A flat surface for a layer with no normal map: the shader reads signed values.
    assert_eq!(hard.layer_textures["Normal"].absent.as_ref().map(|a| a.channels), Some([0.0; 4]));
    // The same rule for each texture of the material that has a value.
    for (name, slot) in &hard.material_textures {
        if let Some(absent) = &slot.absent {
            let note = &absent.assumed;
            assert!(note.starts_with("assumed") && note.contains("blender_addon/") && note.contains(".py:"), "{name}: {note}");
        }
    }

    // A value with no note is not a table.
    let with = |absent: &str| {
        let slot = format!(r#""layer_textures": {{"Mask": {{"slot": "TexSlot8", "absent": {absent}}}}},"#);
        Table::parse(&DEMO.replacen(r#""layer_textures": {},"#, &slot, 1))
    };
    assert!(with(r#"{"channels": [1.0, 1.0, 1.0, 1.0], "assumed": "assumed: a test"}"#).is_ok());
    assert!(with("[1.0, 1.0, 1.0, 1.0]").is_err());
    assert!(with(r#"{"channels": [1.0, 1.0, 1.0, 1.0], "assumed": ""}"#).unwrap_err().contains("assumed"));
}

#[test]
fn a_vertex_component_becomes_a_mesh_source() {
    use starbreaker_shadergraph::vertex::Component;
    let mut table = demo();
    table.vertex_instance.insert("Instance.dirt".into(), "Instance Dirt".into());
    let derived = |from: &[&str]| Component::Derived(from.iter().map(|s| (*s).to_owned()).collect());
    let uv = Component::Mesh { attribute: MeshAttribute::Uv, component: 1 };
    assert_eq!(table.mesh_source(&uv), Some(MeshSource::Attribute { attribute: MeshAttribute::Uv, component: 1 }));
    assert_eq!(table.mesh_source(&Component::Constant(1.0)), Some(MeshSource::Constant(1.0)));
    // A value that the vertex shader makes from a member of the instance
    // that the table names is that instance value.
    assert_eq!(
        table.mesh_source(&derived(&["Instance.dirt", "in.var.TANGENT"])),
        Some(MeshSource::Instance("Instance Dirt".into()))
    );
    // The name must be a value of the table.
    let unknown = DEMO.replacen(r#""instance_floats""#, r#""vertex_instance": {"Instance.dirt": "No Such Value"}, "instance_floats""#, 1);
    assert!(Table::parse(&unknown).unwrap_err().contains("No Such Value"));
    // No binding: the handedness sign, and a value made from the mesh only.
    assert_eq!(table.mesh_source(&Component::Handedness), None);
    assert_eq!(table.mesh_source(&derived(&["in.var.TANGENT"])), None);
}

#[test]
fn the_distance_from_the_camera_is_a_mesh_source_that_stays_a_leaf() {
    use starbreaker_shadergraph::vertex::Component;
    let table = demo();
    assert_eq!(table.mesh_source(&Component::ViewDistance), Some(MeshSource::ViewDistance));
    let source: MeshSource = serde_json::from_str(r#"{"view": "distance"}"#).unwrap();
    assert_eq!(source, MeshSource::ViewDistance);
    assert!(serde_json::from_str::<MeshSource>(r#"{"view": "height"}"#).is_err());
    assert!(serde_json::from_str::<MeshSource>(r#"{"view": "distance", "component": 0}"#).is_err());
    // The value is not known at export: the leaf stays an input of the graph.
    let mut m = material();
    m.mesh.insert("in.TEXCOORD9".to_owned(), MeshSource::ViewDistance);
    let b = TableBinding::new(&table, &m);
    assert!(b.external("in.TEXCOORD9"));
    assert_eq!(b.constant("in.TEXCOORD9"), None);
    assert_eq!(b.value(Kind::F, "in.TEXCOORD9"), None);
}

/// A shader can read the size of a texture (the aspect of a height map for
/// parallax). It is the size of the material's file, at detail level 0.
#[test]
fn the_size_of_a_texture_comes_from_its_file() {
    let table = demo();
    let mut m = material();
    m.texture_sizes = BTreeMap::from([("heightMap".to_owned(), (512, 256))]);
    let b = TableBinding::new(&table, &m);
    assert_eq!(b.value(Kind::I, &size_name("heightMap", 0)), Some(512));
    assert_eq!(b.value(Kind::I, &size_name("heightMap", 1)), Some(256));
    // A 2-D texture has no third component, and a texture with no file has no size.
    assert_eq!(b.value(Kind::I, &size_name("heightMap", 2)), None);
    assert_eq!(b.value(Kind::I, &size_name("diffuse", 0)), None);
}

/// The game fills some shader values from attributes of the material itself.
#[test]
fn a_material_attribute_fills_its_leaf() {
    let rules = r#""material_attributes": {
    "MAT.Emit.y": {"attribute": "Emissive.1", "absent": {"value": 0.0, "assumed": "assumed: a test"}},
    "MAT.Emit.w": {"attribute": "Glow", "encode": "linear_glow", "input": "Emission Strength", "controlled_with": "Emissive",
                   "absent": {"value": 0.0, "assumed": "assumed: a test"}},
    "MAT.Spec.w": {"attribute": "Shininess", "divide": 255.0},
    "MAT.Dif.w": {"attribute": "Opacity", "absent": {"value": 1.0, "assumed": "assumed: a test"}}
  },
  "instance_floats": {"#;
    let table = Table::parse(&DEMO.replace(r#""instance_floats": {"#, rules)).expect("the table parses");
    let mut m = material();
    m.attributes = BTreeMap::from([
        ("Emissive".to_owned(), vec![0.0, 0.5, 1.0]),
        ("Glow".to_owned(), vec![0.5]),
        ("Shininess".to_owned(), vec![51.0]),
        ("Opacity".to_owned(), vec![0.25]),
    ]);
    {
        let b = TableBinding::new(&table, &m);
        assert_eq!(b.value(Kind::F, "MAT.Emit.y").map(f32::from_bits), Some(0.5));
        // A value from 0 to 255 in the material file is 0 to 1 in the shader.
        assert_eq!(b.value(Kind::F, "MAT.Spec.w").map(f32::from_bits), Some(0.2));
        assert_eq!(b.value(Kind::F, "MAT.Dif.w").map(f32::from_bits), Some(0.25));
        // The glow of the material as a linear strength: 400 * 0.5 * 0.5.
        assert_eq!(b.value(Kind::F, "MAT.Emit.w").map(f32::from_bits), Some(100.0));
        // The add-on controls the input of a material with an emissive colour: it is never folded.
        let live = b.live("MAT.Emit.w", None, Unpack::Float).unwrap();
        assert_eq!((live.name.as_str(), live.component, live.foldable), ("Emission Strength", None, false));
        // A rule with no input name: the leaf is an input by the rule of its kind.
        let live = b.live("MAT.Emit.y", None, Unpack::Float).unwrap();
        assert_eq!((live.name.as_str(), live.component, live.foldable), ("Emit", Some(1), true));
    }
    // No emissive colour: the input is folded when it is 0. No attribute: the
    // value of the rule for an absent attribute.
    m.attributes = BTreeMap::new();
    let b = TableBinding::new(&table, &m);
    assert!(b.live("MAT.Emit.w", None, Unpack::Float).unwrap().foldable);
    assert_eq!(b.value(Kind::F, "MAT.Emit.w").map(f32::from_bits), Some(0.0));
    assert_eq!(b.value(Kind::F, "MAT.Emit.y").map(f32::from_bits), Some(0.0));
    assert_eq!(b.value(Kind::F, "MAT.Dif.w").map(f32::from_bits), Some(1.0));
    // A rule with no such value: the leaf has no value, so the material has no
    // graph and the report names the leaf. Nothing is invented.
    assert_eq!(b.value(Kind::F, "MAT.Spec.w"), None);
    // The value for an absent attribute is assumed, so its note says so.
    let bad = rules.replace(r#""assumed": "assumed: a test"}},"#, r#""assumed": "a test"}},"#);
    assert!(Table::parse(&DEMO.replace(r#""instance_floats": {"#, &bad)).unwrap_err().contains("assumed"));
}

/// A material file can leave out each attribute. Each shipped table then
/// gives the value that the export reads for it (`starbreaker-3d` `mtl.rs`
/// and the tiling of a slot with no `TexMod`), so such a material keeps its
/// graph. Before the `absent` field, the binding used 0 for every attribute.
/// Slot-specific texture matrices and `$GlowFactor` are computed by the
/// exporter. Empty MaterialValues do not invent them; animated modifiers have
/// no static value.
#[test]
fn each_shipped_table_gives_the_export_value_for_an_absent_attribute() {
    let export_value = |attribute: &str| -> f32 {
        let base = attribute.split('.').next().unwrap();
        match base {
            "Diffuse" => 1.0,
            "Specular" => 0.04,
            "Shininess" => 128.0,
            // Opacity: the engine's value starts at 0 (WOR-2125).
            "Emissive" | "Glow" | "AlphaTest" | "Opacity" => 0.0,
            _ if attribute.contains(".Tiling.") => 1.0,
            _ => panic!("no export value known for the attribute {attribute}"),
        }
    };
    let empty = MaterialValues::default();
    for table in tables().expect("the shipped tables parse") {
        let b = TableBinding::new(&table, &empty);
        for (leaf, rule) in &table.material_attributes {
            let got = b.value(Kind::F, leaf).map(f32::from_bits);
            if rule.attribute.contains(".TexCoordMatrix.") || rule.attribute == "$GlowFactor" {
                assert_eq!(got, None, "{}: {leaf}", table.family);
                continue;
            }
            let raw = export_value(&rule.attribute);
            let v = match rule.encode {
                starbreaker_shadergraph::binding::AttributeEncode::Plain => raw,
                starbreaker_shadergraph::binding::AttributeEncode::LinearGlow => 400.0 * raw * raw,
            } / rule.divide.unwrap_or(1.0);
            assert_eq!(got, Some(v), "{}: {leaf} ({})", table.family, rule.attribute);
        }
    }
}

#[test]
fn the_table_names_the_runtime_flags_of_the_surface_pass() {
    let flags = r#""gbuffer_entry": "DemoPS", "runtime_flags": ["%_RT_A", "%_RT_B"], "alpha_test_flag": "%_RT_CUT","#;
    let table = Table::parse(&DEMO.replace(r#""gbuffer_entry": "DemoPS","#, flags)).expect("the table parses");
    assert_eq!(table.runtime_flags, ["%_RT_A", "%_RT_B"]);
    assert_eq!(table.alpha_test_flag.as_deref(), Some("%_RT_CUT"));
    assert!(demo().runtime_flags.is_empty() && demo().alpha_test_flag.is_none());
}

#[test]
fn the_table_names_the_parameter_that_is_the_depth_of_the_parallax() {
    let with = r#""gbuffer_entry": "DemoPS", "parallax_scale": "Depth","#;
    let table = Table::parse(&DEMO.replace(r#""gbuffer_entry": "DemoPS","#, with)).expect("the table parses");
    assert_eq!(table.parallax_scale.as_deref(), Some("Depth"));
    assert!(demo().parallax_scale.is_none());
}

/// The demo table with the rules of a stencil: a palette word outside the
/// entries, a virtual input and a view constant.
fn stencil_table(extra: &str) -> Result<Table, String> {
    let palette_words = r#""palette_words": {
      "PAL[*].MarkR": {"entry": 1, "fields": [
        {"part": "decal", "component": 0, "shift": 24, "width": 8, "sqrt": true},
        {"part": "decal", "component": 1, "shift": 16, "width": 8, "sqrt": true},
        {"part": "decal", "component": 2, "shift": 8, "width": 8, "sqrt": true}
      ]},
      "PAL[*].MarkB": {"entry": 3, "fields": [{"part": "decal", "component": 0, "shift": 24, "width": 8, "sqrt": true}]}
    },
    "entries_prefix""#;
    let rules = format!(
        r#""virtual_inputs": {{"MAT.Flags4.x": {{"virtual_input": "$PaletteMark", "input": "Palette Mark", "assumed": "assumed: a test"}}}},
  "view_constants": {{"VIEW.samples.z": {{"value": 2.0, "assumed": "assumed: a test"}}}},
  {extra}
  "instance_floats""#
    );
    Table::parse(&DEMO.replacen(r#""entries_prefix""#, palette_words, 1).replacen(r#""instance_floats""#, &rules, 1))
}

#[test]
fn a_palette_word_outside_the_entries_is_a_palette_input() {
    let (table, m) = (stencil_table("").unwrap(), material());
    let b = TableBinding::new(&table, &m);
    // The palette has no value in the material: the node tree connects it.
    assert_eq!(b.value(Kind::I, "PAL[*].MarkR"), None);
    let green = b.live("PAL[*].MarkR", Some((16, 8)), Unpack::Unorm).unwrap();
    assert_eq!((green.name.as_str(), green.component), ("Palette Entry 1 Decal", Some(1)));
    assert_eq!(green.class, LiveClass::Palette { entry: 1, part: PalettePart::Decal });
    // The field holds the square root, and the input is the colour.
    assert!(green.sqrt && !green.foldable);
    let blue = b.live("PAL[*].MarkB", Some((24, 8)), Unpack::Unorm).unwrap();
    assert_eq!(blue.class, LiveClass::Palette { entry: 3, part: PalettePart::Decal });
    // Bits with no rule are refused by name. A field of an entry has no square root.
    let err = b.live("PAL[*].MarkR", Some((0, 8)), Unpack::Unorm).unwrap_err();
    assert!(err.contains("PAL[*].MarkR[0:8]"), "{err}");
    assert!(!b.live("PAL[*].Entries[1].R_G", Some((0, 16)), Unpack::Half).unwrap().sqrt);
}

/// The shader squares the field of a decal colour (the field is a square
/// root). The graph reads the square root of the input, so the input is the
/// colour.
#[test]
fn the_graph_reads_the_square_root_of_a_decal_colour() {
    let mut g = Graph::new();
    let word = g.leaf(Kind::I, "PAL[*].MarkR");
    let (shift, mask) = (g.int(24), g.int(0xFF));
    let red = g.op(ScalarOp::Shr, &[word, shift]);
    let red = g.op(ScalarOp::BAnd, &[red, mask]);
    let red = g.op(ScalarOp::U2F, &[red]);
    let byte = g.float(1.0 / 255.0);
    let red = g.op(ScalarOp::Mul, &[red, byte]);
    let out = g.op(ScalarOp::Mul, &[red, red]);

    let (table, m) = (stencil_table("").unwrap(), material());
    let v = specialize(&g, &[out], &TableBinding::new(&table, &m)).unwrap();
    assert_eq!(v.live.keys().collect::<Vec<_>>(), ["live:Palette Entry 1 Decal.x"]);
    struct Colour;
    impl starbreaker_shadergraph::graph::Inputs for Colour {
        fn leaf(&mut self, _: Kind, name: &str) -> u32 {
            assert_eq!(name, "live:Palette Entry 1 Decal.x");
            0.25f32.to_bits()
        }
        fn texture(&mut self, _: &starbreaker_shadergraph::graph::TexRead, _: &[f32], _: Option<f32>) -> [f32; 4] {
            unreachable!("the graph has no texture")
        }
    }
    let result = f32::from_bits(v.graph.evaluate(&v.roots, &mut Colour)[0]);
    assert!((result - 0.25).abs() < 1e-6, "{result}");
}

#[test]
fn a_virtual_input_of_the_material_sets_its_value() {
    let (table, mut m) = (stencil_table("").unwrap(), material());
    let leaf = "MAT.Flags4.x";
    assert_eq!(TableBinding::new(&table, &m).value(Kind::F, leaf), Some(0.0f32.to_bits()));
    // The material record has the name in lower case.
    m.virtual_inputs.insert("$palettemark".into());
    let b = TableBinding::new(&table, &m);
    assert_eq!(b.value(Kind::F, leaf), Some(1.0f32.to_bits()));
    let live = b.live(leaf, None, Unpack::Float).unwrap();
    assert_eq!((live.name.as_str(), live.class, live.foldable), ("Palette Mark", LiveClass::Parameter, true));
    // Another component of the same value has no rule from this one.
    assert_eq!(b.value(Kind::F, "MAT.Flags4.y"), None);
}

#[test]
fn a_view_constant_is_a_constant_of_the_graph() {
    let (table, m) = (stencil_table("").unwrap(), material());
    let b = TableBinding::new(&table, &m);
    assert_eq!(b.constant("VIEW.samples.z"), Some(2.0));
    assert_eq!(b.constant("VIEW.samples.x"), None);
    // A pixel input that the vertex stage names is not a view value.
    assert_eq!(b.constant("in.TEXCOORD0.x"), None);

    // With the constant, a branch that depends on it is not in the graph.
    let mut g = Graph::new();
    let samples = g.leaf(Kind::F, "VIEW.samples.z");
    let (one, zero) = (g.float(1.0), g.float(0.0));
    let many = g.op(ScalarOp::FGt, &[samples, one]);
    let other = g.leaf(Kind::F, "VIEW.other.x");
    let out = g.select(many, zero, other);
    let v = specialize(&g, &[out], &b).unwrap();
    assert_eq!(v.graph.const_bits(v.roots[0]), Some(0.0f32.to_bits()));
}

#[test]
fn a_stencil_rule_with_a_defect_is_refused() {
    assert!(stencil_table("").is_ok());
    let with = |rule: &str| Table::parse(&DEMO.replacen(r#""instance_floats""#, &format!(r#"{rule}, "instance_floats""#), 1));
    // A rule that the game data does not give has a note that says so.
    let err = with(r#""view_constants": {"VIEW.samples.z": {"value": 2.0, "assumed": "a guess"}}"#).unwrap_err();
    assert!(err.contains("VIEW.samples.z") && err.contains("assumed"), "{err}");
    let err = with(r#""virtual_inputs": {"MAT.F.x": {"virtual_input": "$X", "input": "X", "assumed": ""}}"#).unwrap_err();
    assert!(err.contains("MAT.F.x") && err.contains("assumed"), "{err}");
    let entry = r#""palette": {"palette_words": {"PAL.M": {"entry": 0, "fields": []}}, "#;
    let err = Table::parse(&DEMO.replacen(r#""palette": {"#, entry, 1)).unwrap_err();
    assert!(err.contains("PAL.M"), "{err}");
}

/// A field can depend on a mode: `zero_when` names a source and the number
/// for which the field is 0.
#[test]
fn a_field_is_zero_when_a_source_has_the_number_of_its_rule() {
    let tinted = r#"{"name": "Tinted", "shift": 2, "width": 1, "encode": "nonzero", "factors": ["layer.Index"]}"#;
    let by_mode = r#"{"name": "Tinted", "shift": 2, "width": 1, "encode": "nonzero", "factors": ["layer.Index"], "zero_when": {"param.Mode": 2}},
      {"name": "Shiny", "shift": 3, "width": 1, "encode": "nonzero", "factors": ["layer.Index"], "zero_when": {"param.Mode": 1}}"#;
    let table = Table::parse(&DEMO.replace(tinted, by_mode)).expect("the table parses");
    let word = |mode: Option<f32>, index: f32| {
        let mut m = material();
        let sources = &mut m.layers.get_mut("Base").unwrap().sources;
        sources.insert("layer.Index".to_owned(), vec![index]);
        if let Some(mode) = mode {
            sources.insert("param.Mode".to_owned(), vec![mode]);
        }
        TableBinding::new(&table, &m).value(Kind::I, "MAT.Base.Flags")
    };
    assert_eq!(word(Some(0.0), 2.0), Some(0b1110));
    assert_eq!(word(Some(1.0), 2.0), Some(0b0110));
    assert_eq!(word(Some(2.0), 2.0), Some(0b1010));
    assert_eq!(word(Some(0.0), 0.0), Some(0));
    // The mode is a source as the factors are: without it the word has no value.
    assert_eq!(word(None, 2.0), None);
    // A rule can only make a field 0. A field that is already 0 does not
    // read the mode, so the mode needs no value (WOR-1114: a layer whose
    // material file has a shader with no such parameter).
    assert_eq!(word(None, 0.0), Some(0));
}

/// The palette word of a `HardSurface` layer: the entry, the bit that lets
/// the palette tint the albedo and the bit that lets it tint the
/// reflectance. The tint mode of the layer selects the bits.
#[test]
fn the_tint_mode_of_a_hard_surface_layer_selects_the_palette_bits() {
    let all = tables().expect("the shipped tables parse");
    let table = all.iter().find(|t| t.family == "HardSurface").expect("the HardSurface table");
    let word = |tint_mode: f32, palette_tint: f32| {
        let sources = BTreeMap::from([
            ("layer.PaletteTint".to_owned(), vec![palette_tint]),
            ("param.TintMode".to_owned(), vec![tint_mode]),
        ]);
        let layers = BTreeMap::from([("Primary".to_owned(), LayerValues { sources, has_material: false })]);
        let m = MaterialValues { layers, has_palette: true, ..MaterialValues::default() };
        TableBinding::new(table, &m).value(Kind::I, "PER_MATERIAL.Primary.Padding_TintIdx")
    };
    // Mode 0: albedo and reflectance. Mode 1: albedo only. Mode 2: reflectance only.
    assert_eq!(word(0.0, 3.0), Some(0b1111));
    assert_eq!(word(1.0, 3.0), Some(0b0111));
    assert_eq!(word(2.0, 3.0), Some(0b1011));
    // A layer that takes no palette entry has no bit, with each mode.
    for mode in [0.0, 1.0, 2.0] {
        assert_eq!(word(mode, 0.0), Some(0));
    }
}

/// WOR-2129 capture (Gladius hull, eid 2421): a layer with a `TexSlot6` spec
/// map has its specular words scaled by the map's header average; a layer
/// with no spec map keeps the constant.
#[test]
fn the_specular_words_of_a_layer_are_scaled_by_its_spec_map_average() {
    let all = tables().expect("the shipped tables parse");
    // LayerBlend_V2 has the words of HardSurface (`the_shipped_tables_parse`).
    for family in ["HardSurface", "Organic"] {
        let table = all.iter().find(|t| t.family == family).expect("the table");
        let layer = "Wear".to_owned();
        // `average`: the entry of the layer's TexSlot6 (none: the slot has no file).
        let word = |specular: f32, average: Option<Option<f32>>, word: &str| {
            let sources = BTreeMap::from([
                ("material.Specular".to_owned(), vec![specular; 3]),
                ("param.WearSpecularColor".to_owned(), vec![specular; 3]),
                ("layer.TintColor".to_owned(), vec![1.0; 3]),
                ("layer.WearTint".to_owned(), vec![1.0; 3]),
                ("param.DetailBump".to_owned(), vec![0.2]),
                ("param.WearGlossiness".to_owned(), vec![0.5]),
                ("layer.WearGloss".to_owned(), vec![1.0]),
            ]);
            let layers = BTreeMap::from([(layer.clone(), LayerValues { sources, has_material: true })]);
            let texture_averages = average.map(|a| (format!("{layer}_TexSlot6"), a)).into_iter().collect();
            let m = MaterialValues { layers, texture_averages, ..MaterialValues::default() };
            TableBinding::new(table, &m).value(Kind::I, &format!("{}{layer}.{word}", table.material_block))
        };
        // Wear layer: Specular 1, spec map average 0.0293 -> sqrt * 255 = 43.7 -> 0x2C.
        assert_eq!(word(1.0, Some(Some(0.0293)), "SpecRGB_DetailBump"), Some(0x2C2C_2C33), "{family}");
        assert_eq!(word(1.0, Some(Some(0.0293)), "WearSpecRGB_WearGloss").map(|w| w >> 8), Some(0x2C2C2C), "{family}");
        // Primary layer, no spec map: the constant alone, Specular 0.0382 -> 0x32.
        assert_eq!(word(0.0382, None, "SpecRGB_DetailBump").map(|w| w >> 8), Some(0x323232), "{family}");
        // A spec map whose file has no known average gives no value.
        assert_eq!(word(1.0, Some(None), "SpecRGB_DetailBump"), None, "{family}");
    }
}

/// WOR-2860: the layer packer of the LIVE 5.0 game (0x14066bc90) tints the
/// specular of a metal layer. `HardSurface`, `Organic` and `LayerBlend_V2`
/// layers all go through that packer.
#[test]
fn the_tint_of_a_metal_layer_tints_its_specular_words() {
    // A made-up tint. Over its largest channel it is 1, 0.5, 0.25.
    const TINT: [f32; 3] = [0.5, 0.25, 0.125];
    let all = tables().expect("the shipped tables parse");
    for (family, layer, member) in [
        ("HardSurface", "Secondary", "Secondary"),
        ("Organic", "Secondary", "Secondary"),
        ("LayerBlend_V2", "BaseLayer1", "layerDefinition[0]"),
    ] {
        let table = all.iter().find(|t| t.family == family).expect("the table");
        // The specular and the wear specular word, both from the same colours.
        let words = |specular: f32, tint: Option<[f32; 3]>, modes: Option<(f32, f32)>| {
            let mut sources = BTreeMap::from([
                ("material.Specular".to_owned(), vec![specular; 3]),
                ("param.WearSpecularColor".to_owned(), vec![specular; 3]),
                ("param.DetailBump".to_owned(), vec![1.0]),
                ("param.WearGlossiness".to_owned(), vec![1.0]),
                ("layer.WearGloss".to_owned(), vec![1.0]),
            ]);
            if let Some(tint) = tint {
                sources.insert("layer.TintColor".to_owned(), tint.to_vec());
                sources.insert("layer.WearTint".to_owned(), tint.to_vec());
            }
            if let Some((tint_mode, shading_model)) = modes {
                sources.insert("param.TintMode".to_owned(), vec![tint_mode]);
                sources.insert("param.ShadingModel".to_owned(), vec![shading_model]);
            }
            let layers = BTreeMap::from([(layer.to_owned(), LayerValues { sources, has_material: true })]);
            let m = MaterialValues { layers, ..MaterialValues::default() };
            let b = TableBinding::new(table, &m);
            let [spec, wear] = ["SpecRGB_DetailBump", "WearSpecRGB_WearGloss"]
                .map(|w| b.value(Kind::I, &format!("{}{member}.{w}", table.material_block)));
            assert_eq!(spec, wear, "{family}");
            spec
        };
        // Modes 0 and 2: the tint over its largest channel.
        assert_eq!(words(1.0, Some(TINT), Some((0.0, 0.0))), Some(0xFFB4_80FF), "{family}");
        assert_eq!(words(1.0, Some(TINT), Some((2.0, 0.0))), Some(0xFFB4_80FF), "{family}");
        // Mode 1 tints the albedo only, with each shading model.
        assert_eq!(words(1.0, Some(TINT), Some((1.0, 0.0))), Some(0xFFFF_FFFF), "{family}");
        assert_eq!(words(1.0, Some(TINT), Some((1.0, 4.0))), Some(0xFFFF_FFFF), "{family}");
        // Not a metal: the largest specular channel must be above 0.25.
        assert_eq!(words(0.25, Some(TINT), Some((0.0, 0.0))), Some(0x8080_80FF), "{family}");
        assert_eq!(words(0.26, Some(TINT), Some((0.0, 0.0))), Some(0x825C_41FF), "{family}");
        // A black tint has no colour to give.
        assert_eq!(words(1.0, Some([0.0; 3]), Some((0.0, 0.0))), Some(0xFFFF_FFFF), "{family}");
        // Shading model 4: the full tint, with no test of either colour.
        assert_eq!(words(1.0, Some(TINT), Some((0.0, 4.0))), Some(0xB480_5AFF), "{family}");
        assert_eq!(words(0.25, Some(TINT), Some((2.0, 4.0))), Some(0x5A40_2DFF), "{family}");
        assert_eq!(words(1.0, Some([0.0; 3]), Some((0.0, 4.0))), Some(0x0000_00FF), "{family}");
        // The modes are sources. A white tint gives the same word with each
        // mode, and specular 0 stays 0, so neither reads them.
        assert_eq!(words(1.0, Some(TINT), None), None, "{family}");
        assert_eq!(words(1.0, Some([1.0; 3]), None), Some(0xFFFF_FFFF), "{family}");
        assert_eq!(words(0.0, Some(TINT), None), Some(0x0000_00FF), "{family}");
        // A layer with no tint keeps its word if the tint cannot change it:
        // mode 1, or not a metal.
        assert_eq!(words(1.0, None, Some((1.0, 0.0))), Some(0xFFFF_FFFF), "{family}");
        assert_eq!(words(1.0, None, Some((1.0, 4.0))), Some(0xFFFF_FFFF), "{family}");
        assert_eq!(words(0.25, None, Some((0.0, 0.0))), Some(0x8080_80FF), "{family}");
        assert_eq!(words(0.25, None, Some((2.0, 0.0))), Some(0x8080_80FF), "{family}");
        // If the tint can change the word, the word is refused.
        assert_eq!(words(1.0, None, Some((0.0, 0.0))), None, "{family}");
        assert_eq!(words(0.25, None, Some((0.0, 4.0))), None, "{family}");
    }
}

/// WOR-2877: the same packer (0x14066bd09) tints the diffuse colours of a
/// layer with `TintMode` 0 and 1 only. Mode 2 is "Specular only".
#[test]
fn the_tint_mode_of_a_layer_selects_the_tint_of_its_diffuse_words() {
    let all = tables().expect("the shipped tables parse");
    for (family, layer, member) in [
        ("HardSurface", "Secondary", "Secondary"),
        ("Organic", "Secondary", "Secondary"),
        ("LayerBlend_V2", "BaseLayer1", "layerDefinition[0]"),
    ] {
        let table = all.iter().find(|t| t.family == family).expect("the table");
        // The diffuse and the wear diffuse word, each with its own tint.
        let words = |tints: Option<[[f32; 3]; 2]>, mode: Option<f32>| {
            let mut sources = BTreeMap::from([
                ("material.Diffuse".to_owned(), vec![1.0; 3]),
                ("param.WearDiffuseColor".to_owned(), vec![1.0; 3]),
                ("param.DetailDiffuse".to_owned(), vec![1.0]),
                ("param.DetailGloss".to_owned(), vec![1.0]),
            ]);
            if let Some([tint, wear]) = tints {
                sources.insert("layer.TintColor".to_owned(), tint.to_vec());
                sources.insert("layer.WearTint".to_owned(), wear.to_vec());
            }
            if let Some(mode) = mode {
                sources.insert("param.TintMode".to_owned(), vec![mode]);
            }
            let layers = BTreeMap::from([(layer.to_owned(), LayerValues { sources, has_material: true })]);
            let m = MaterialValues { layers, ..MaterialValues::default() };
            let b = TableBinding::new(table, &m);
            ["DiffRGB_DetailDiff", "WearDiffRGB_DetailGloss"]
                .map(|w| b.value(Kind::I, &format!("{}{member}.{w}", table.material_block)))
        };
        let tints = Some([[0.5, 0.25, 0.125], [0.0; 3]]);
        let white = [Some(0xFFFF_FFFF); 2];
        for mode in [0.0, 1.0] {
            assert_eq!(words(tints, Some(mode)), [Some(0xB480_5AFF), Some(0x0000_00FF)], "{family} {mode}");
            assert_eq!(words(None, Some(mode)), [None; 2], "{family} {mode}");
        }
        assert_eq!(words(tints, Some(2.0)), white, "{family}");
        assert_eq!(words(None, Some(2.0)), white, "{family}");
        // The mode is a source, but a white tint needs none.
        assert_eq!(words(tints, None), [None; 2], "{family}");
        assert_eq!(words(Some([[1.0; 3]; 2]), None), white, "{family}");
    }
}

/// WOR-2861: the same packer (0x14066c04c, 0x14066c051) multiplies the detail
/// tiling by the layer's own tiling. The shaders read the detail map at the
/// UV before the layer tiling (`LayerAttribs_ReadDetail` of `layerLib`).
#[test]
fn the_detail_tiling_of_a_layer_has_the_layer_tiling() {
    let all = tables().expect("the shipped tables parse");
    for (family, member) in
        [("HardSurface", "Secondary"), ("Organic", "Secondary"), ("LayerBlend_V2", "layerDefinition[0]")]
    {
        let table = all.iter().find(|t| t.family == family).expect("the table");
        let layer = if family == "LayerBlend_V2" { "BaseLayer1" } else { member };
        let word = |layer_tiling: f32, uv_tiling: f32, detail_tiling: f32| {
            let sources = BTreeMap::from([
                ("param.LayerTiling".to_owned(), vec![layer_tiling]),
                ("layer.UVTiling".to_owned(), vec![uv_tiling]),
                ("param.DetailTiling".to_owned(), vec![detail_tiling]),
            ]);
            let layers = BTreeMap::from([(layer.to_owned(), LayerValues { sources, has_material: true })]);
            let m = MaterialValues { layers, ..MaterialValues::default() };
            let leaf = format!("{}{member}.Tiling_DetailTiling", table.material_block);
            TableBinding::new(table, &m).value(Kind::I, &leaf)
        };
        // Halves: 0x3C00 is 1, 0x4000 is 2, 0x4200 is 3, 0x4600 is 6, 0x4A00 is 12.
        assert_eq!(word(1.0, 1.0, 3.0), Some(0x3C00_4200), "{family}");
        assert_eq!(word(2.0, 1.0, 3.0), Some(0x4000_4600), "{family}");
        assert_eq!(word(1.0, 2.0, 3.0), Some(0x4000_4600), "{family}");
        assert_eq!(word(2.0, 2.0, 3.0), Some(0x4400_4A00), "{family}");
    }
}

/// The threshold is on the constant of the layer material: the average of the
/// spec map comes after it.
#[test]
fn the_spec_map_average_does_not_change_which_layer_is_a_metal() {
    let all = tables().expect("the shipped tables parse");
    let table = all.iter().find(|t| t.family == "HardSurface").expect("the table");
    let sources = BTreeMap::from([
        ("material.Specular".to_owned(), vec![1.0; 3]),
        ("layer.TintColor".to_owned(), vec![0.5, 0.25, 0.0]),
        ("param.DetailBump".to_owned(), vec![0.0]),
        ("param.TintMode".to_owned(), vec![0.0]),
        ("param.ShadingModel".to_owned(), vec![0.0]),
    ]);
    let layers = BTreeMap::from([("Wear".to_owned(), LayerValues { sources, has_material: true })]);
    let texture_averages = BTreeMap::from([("Wear_TexSlot6".to_owned(), Some(0.04))]);
    let m = MaterialValues { layers, texture_averages, ..MaterialValues::default() };
    // sqrt(0.04) = 0.2 -> 0x33; sqrt(0.02) -> 0x24.
    assert_eq!(TableBinding::new(table, &m).value(Kind::I, "PER_MATERIAL.Wear.SpecRGB_DetailBump"), Some(0x3324_0000));
}

#[test]
fn a_metal_tint_is_a_rule_of_one_component_of_a_layer_word() {
    let mut json: serde_json::Value =
        serde_json::from_str(include_str!("../data/HardSurface.json")).expect("the table is JSON");
    let rule = json["layer_words"]["SpecRGB_DetailBump"][0]["metal_tint"].clone();
    json["layer_words"]["SpecRGB_DetailBump"][3]["metal_tint"] = rule;
    let err = Table::parse(&json.to_string()).unwrap_err();
    assert!(err.contains("metal_tint"), "{err}");
}

#[test]
fn a_texture_average_factor_must_name_a_layer_texture_of_a_layer_word() {
    let mut json: serde_json::Value =
        serde_json::from_str(include_str!("../data/HardSurface.json")).expect("the table is JSON");
    json["layer_words"]["SpecRGB_DetailBump"][0]["factors"][1] = "texture_average.Specular".into();
    let err = Table::parse(&json.to_string()).unwrap_err();
    assert!(err.contains("texture_average.Specular"), "{err}");
}

#[test]
fn a_material_attribute_can_be_divided() {
    let rules = r#""material_attributes": {"MAT.Spec.w": {"attribute": "Shine", "divide": 255}},
  "instance_floats": {"#;
    let table = Table::parse(&DEMO.replace(r#""instance_floats": {"#, rules)).expect("the table parses");
    let mut m = material();
    m.attributes = BTreeMap::from([("Shine".to_owned(), vec![51.0])]);
    let b = TableBinding::new(&table, &m);
    assert_eq!(b.value(Kind::F, "MAT.Spec.w").map(f32::from_bits), Some(0.2));
}

#[test]
fn the_depth_and_the_vector_to_the_camera_are_mesh_sources_that_stay_leaves() {
    use starbreaker_shadergraph::vertex::Component;
    let table = demo();
    assert_eq!(table.mesh_source(&Component::ViewDepth), Some(MeshSource::ViewDepth));
    assert_eq!(table.mesh_source(&Component::ViewTangent(2)), Some(MeshSource::ViewTangent(2)));
    let mut m = material();
    m.mesh.insert("in.VIEW.w".to_owned(), MeshSource::ViewDepth);
    m.mesh.insert("in.VIEW.y".to_owned(), MeshSource::ViewTangent(1));
    let b = TableBinding::new(&table, &m);
    for leaf in ["in.VIEW.w", "in.VIEW.y"] {
        assert!(b.external(leaf));
        assert_eq!(b.constant(leaf), None);
        assert_eq!(b.value(Kind::F, leaf), None);
    }
}

#[test]
fn the_json_forms_of_the_view_and_uniform_sources() {
    let read = |json: &str| serde_json::from_str::<MeshSource>(json);
    assert_eq!(read(r#"{"view": "depth"}"#).unwrap(), MeshSource::ViewDepth);
    assert_eq!(read(r#"{"view_tangent": 2}"#).unwrap(), MeshSource::ViewTangent(2));
    let uniforms = MeshSource::Uniforms { factor: 2.0, leaves: vec!["A.x".into(), "B".into(), "B".into()] };
    assert_eq!(read(r#"{"uniforms": ["A.x", "B", "B"], "factor": 2.0}"#).unwrap(), uniforms);
    // The form that the writer gives reads back to the same source.
    assert_eq!(read(r#"{"camera_right": 1}"#).unwrap(), MeshSource::CameraRight(1));
    for source in [MeshSource::ViewDepth, MeshSource::ViewTangent(0), MeshSource::CameraRight(2), uniforms] {
        assert_eq!(read(&source.to_json().to_string()).unwrap(), source);
    }
    assert!(read(r#"{"uniforms": ["A"]}"#).is_err());
    assert!(read(r#"{"view_tangent": 1, "component": 0}"#).is_err());
}

/// A table with a material attribute, an instance value of a vertex member
/// and the time of the view, for the products of [`MeshSource::Uniforms`].
fn uniforms_table() -> Table {
    let rules = r#""material_attributes": {"V.Dif.w": {"attribute": "Opacity"}},
  "view_constants": {"VIEW.Time.x": {"value": 0.0, "assumed": "assumed: a test"}},
  "vertex_instance": {"V.opacity": "Instance Opacity"},
  "instance_floats": {"Instance Opacity": 0.5, "V.gain": 3.0, "#;
    Table::parse(&DEMO.replace(r#""instance_floats": {"#, rules)).expect("the table parses")
}

#[test]
fn a_product_of_uniforms_is_one_number_for_each_material() {
    use starbreaker_shadergraph::vertex::Component;
    let table = uniforms_table();
    let product = |factor: f32, leaves: &[&str]| MeshSource::Uniforms {
        factor,
        leaves: leaves.iter().map(|s| (*s).to_owned()).collect(),
    };
    let mut m = material();
    m.attributes.insert("Opacity".to_owned(), vec![0.8]);
    m.mesh.insert("in.ALPHA".to_owned(), product(2.0, &["V.Dif.w", "V.gain", "V.opacity"]));
    m.mesh.insert("in.TIME".to_owned(), product(2.0, &["V.Unknown", "VIEW.Time.x"]));
    m.mesh.insert("in.NONE".to_owned(), product(2.0, &["V.Dif.w", "V.Unknown"]));
    let b = TableBinding::new(&table, &m);
    // 2 * 0.8 (material attribute) * 3 (instance value by leaf) * 0.5 (by the vertex member's name).
    assert!(!b.external("in.ALPHA"));
    assert_eq!(b.constant("in.ALPHA"), None);
    assert_eq!(b.value(Kind::F, "in.ALPHA").map(f32::from_bits), Some(2.0 * 0.8 * 3.0 * 0.5));
    // A factor that is 0 makes the product 0, also with a factor that has no value.
    assert_eq!(b.value(Kind::F, "in.TIME").map(f32::from_bits), Some(0.0));
    // Else a factor with no value gives no value.
    assert_eq!(b.value(Kind::F, "in.NONE"), None);
    let live = b.live("in.ALPHA", None, Unpack::Float).unwrap();
    assert_eq!((live.class, live.component, live.foldable), (LiveClass::Parameter, None, true));
    assert_eq!(live.name, "2 * V.Dif.w * V.gain * V.opacity");

    // In a variant, the value of the material is the value of the input; 0 is folded.
    let mut g = Graph::new();
    let (alpha, time) = (g.leaf(Kind::F, "in.ALPHA"), g.leaf(Kind::F, "in.TIME"));
    let out = g.op(ScalarOp::Add, &[alpha, time]);
    let v = specialize(&g, &[out], &b).unwrap();
    let live: Vec<(&str, Option<f32>)> = v.live.iter().map(|(k, l)| (k.as_str(), l.value)).collect();
    assert_eq!(live, [("live:2 * V.Dif.w * V.gain * V.opacity", Some(2.0 * 0.8 * 3.0 * 0.5))]);

    // The vertex stage's product becomes this source. One instance member
    // alone stays the instance value of its name.
    let component = Component::Uniforms { factor: 2.0, leaves: vec!["V.Dif.w".into(), "V.gain".into()] };
    assert_eq!(table.mesh_source(&component), Some(product(2.0, &["V.Dif.w", "V.gain"])));
    let member = Component::Uniforms { factor: 1.0, leaves: vec!["V.opacity".into()] };
    assert_eq!(table.mesh_source(&member), Some(MeshSource::Instance("Instance Opacity".into())));
}

#[test]
fn a_mesh_value_times_uniforms_is_two_leaves_and_their_product() {
    use starbreaker_shadergraph::graph::Op;
    use starbreaker_shadergraph::vertex::Component;
    let table = uniforms_table();
    // The vertex colour alpha times the material opacity and the instance gain.
    let component = Component::ScaledMesh {
        attribute: MeshAttribute::ColorAlpha,
        component: 0,
        factor: 2.0,
        leaves: vec!["V.Dif.w".into(), "V.gain".into()],
    };
    assert_eq!(table.mesh_source(&component), None);
    let sources = table.mesh_sources("in.ALPHA", &component);
    let uniforms = MeshSource::Uniforms { factor: 2.0, leaves: vec!["V.Dif.w".into(), "V.gain".into()] };
    assert_eq!(
        sources,
        [
            ("in.ALPHA*mesh".to_owned(), MeshSource::Attribute { attribute: MeshAttribute::ColorAlpha, component: 0 }),
            ("in.ALPHA*uniforms".to_owned(), uniforms),
        ]
    );
    // A source that is one leaf stays one leaf.
    let one = Component::Mesh { attribute: MeshAttribute::Uv, component: 1 };
    assert_eq!(
        table.mesh_sources("in.UV", &one),
        [("in.UV".to_owned(), MeshSource::Attribute { attribute: MeshAttribute::Uv, component: 1 })]
    );

    let mut m = material();
    m.attributes.insert("Opacity".to_owned(), vec![0.8]);
    m.mesh.extend(sources);
    let b = TableBinding::new(&table, &m);
    assert_eq!(b.product("in.ALPHA"), Some(["in.ALPHA*mesh".to_owned(), "in.ALPHA*uniforms".to_owned()]));
    assert_eq!(b.product("in.UV"), None);

    // In a variant the leaf is the mesh value times the live product.
    let mut g = Graph::new();
    let alpha = g.leaf(Kind::F, "in.ALPHA");
    let v = specialize(&g, &[alpha], &b).unwrap();
    let node = v.graph.node(v.roots[0]);
    assert!(matches!(node.op, Op::Scalar(ScalarOp::Mul)), "{:?}", node.op);
    let mut names: Vec<String> = node
        .args
        .iter()
        .map(|&a| match &v.graph.node(a).op {
            Op::Leaf(name) => name.clone(),
            other => format!("{other:?}"),
        })
        .collect();
    names.sort();
    assert_eq!(names, ["in.ALPHA*mesh", "live:2 * V.Dif.w * V.gain"]);
    assert_eq!(v.live["live:2 * V.Dif.w * V.gain"].value, Some(2.0 * 0.8 * 3.0));
}

#[test]
fn a_uniform_with_a_source_rule_is_a_mesh_value() {
    use starbreaker_shadergraph::vertex::Component;
    let rule = |assumed: &str| {
        format!(
            r#""uniform_sources": {{"VIEW.ray.x": {{"source": {{"attribute": "position", "component": 0}}, "assumed": "{assumed}"}}}},
  "instance_floats": {{"#
        )
    };
    let table = Table::parse(&DEMO.replace(r#""instance_floats": {"#, &rule("assumed: a test"))).unwrap();
    assert!(Table::parse(&DEMO.replace(r#""instance_floats": {"#, &rule("a test"))).is_err());

    // The sources of a pixel shader: its inputs from the vertex stage, and the uniforms with a rule.
    let inputs = BTreeMap::from([("in.UV".to_owned(), Component::Mesh { attribute: MeshAttribute::Uv, component: 1 })]);
    let position = MeshSource::Attribute { attribute: MeshAttribute::Position, component: 0 };
    assert_eq!(
        table.pixel_sources(&inputs),
        BTreeMap::from([
            ("VIEW.ray.x".to_owned(), position),
            ("in.UV".to_owned(), MeshSource::Attribute { attribute: MeshAttribute::Uv, component: 1 }),
        ])
    );

    // The uniform is then an input of the graph from the mesh, not a constant.
    let mut m = material();
    m.mesh = table.pixel_sources(&inputs);
    let b = TableBinding::new(&table, &m);
    assert!(b.external("VIEW.ray.x"));
    assert_eq!(b.constant("VIEW.ray.x"), None);
    assert_eq!(b.value(Kind::F, "VIEW.ray.x"), None);
}

#[test]
fn the_size_of_a_texture_is_a_value_only_when_the_material_has_its_file() {
    let m = MaterialValues {
        texture_sizes: BTreeMap::from([("Opacity".to_owned(), (512, 256))]),
        ..MaterialValues::default()
    };
    let table = demo();
    let b = TableBinding::new(&table, &m);
    assert_eq!(b.value(Kind::I, "size(Opacity).x"), Some(512));
    assert_eq!(b.value(Kind::I, "size(Opacity).y"), Some(256));
    assert_eq!(b.value(Kind::F, "size(Opacity).x"), Some(512.0f32.to_bits()));
    // No file, no size; a depth or a layer count is not a size of a 2-D file.
    assert_eq!(b.value(Kind::I, "size(Other).x"), None);
    assert_eq!(b.value(Kind::I, "size(Opacity).z"), None);
}

/// A material block with an array of layers, image arrays and words of the
/// material itself (the layout of a family that blends layers by masks).
const BLOCK: &str = r#"{
  "family": "Block",
  "gbuffer_entry": "BlockPS",
  "material_block": "MAT.",
  "stage_input_prefix": "in.",
  "view_prefixes": [],
  "layer_array": "layers",
  "layer_names": ["Base", "Wear"],
  "layer_words": {
    "Flags": [{"name": "Index", "shift": 0, "width": 2, "encode": "uint", "factors": ["layer.Index"]}]
  },
  "material_words": {
    "pair_flags": [
      {"name": "Pair", "shift": 16, "width": 16, "encode": "half", "factors": ["param.Blend"]},
      {"name": "Linked", "shift": 0, "width": 1, "encode": "nonzero", "constant": {"value": 0, "assumed": "assumed: invented for the test"}},
      {"name": "Rotate", "shift": 1, "width": 1, "encode": "nonzero", "factors": ["param.UseMask"]},
      {"name": "Glow", "shift": 2, "width": 1, "encode": "nonzero", "factors": ["material.Glow"]},
      {"name": "Decal", "shift": 3, "width": 1, "encode": "nonzero", "factors": ["virtual.$Decal"]}
    ],
    "strength_flags": [
      {"name": "Strength", "shift": 16, "width": 16, "encode": "half", "factors": ["param.Strength"], "if_missing": {"value": 0, "assumed": "assumed: invented for the test"}},
      {"name": "Rotate", "shift": 1, "width": 1, "encode": "nonzero", "factors": ["param.UseMask"]}
    ]
  },
  "parameter_names": {"strength": "Blend"},
  "texture_ids": {"ids.x": "Base", "ids.y": "Wear"},
  "texture_arrays": {"diffArray": "Diffuse"},
  "palette": {"entries_prefix": "PAL[*].Entries[", "words": {}},
  "instance_words": {},
  "instance_floats": {},
  "instance_textures": {},
  "layer_textures": {"Diffuse": {"slot": "TexSlot1"}},
  "material_textures": {},
  "engine_textures": {},
  "clamp_samplers": [],
  "lighting_models": {"0": "standard"}
}"#;

fn block_material() -> MaterialValues {
    let layer = |index: f32| LayerValues { sources: BTreeMap::from([("layer.Index".to_owned(), vec![index])]), has_material: false };
    MaterialValues {
        params: BTreeMap::from([("Blend".to_owned(), vec![0.5]), ("UseMask".to_owned(), vec![1.0])]),
        layers: BTreeMap::from([("Base".to_owned(), layer(1.0)), ("Wear".to_owned(), layer(3.0))]),
        ..MaterialValues::default()
    }
}

#[test]
fn an_element_of_the_layer_array_is_the_layer_of_that_name() {
    let table = Table::parse(BLOCK).unwrap();
    let m = block_material();
    let b = TableBinding::new(&table, &m);
    assert_eq!(b.value(Kind::I, "MAT.layers[0].Flags"), Some(1));
    assert_eq!(b.value(Kind::I, "MAT.layers[1].Flags"), Some(3));
    assert_eq!(b.value(Kind::I, "MAT.layers[2].Flags"), None);
    let index = b.live("MAT.layers[1].Flags", Some((0, 2)), Unpack::Integer).unwrap();
    assert_eq!(index.name, "Wear Index");
}

#[test]
fn a_word_of_the_material_is_packed_from_its_parameters_and_attributes() {
    let table = Table::parse(BLOCK).unwrap();
    let mut m = block_material();
    // half(0.5) = 0x3800; "Rotate" is set; no Glow attribute is 0; no virtual input.
    assert_eq!(TableBinding::new(&table, &m).value(Kind::I, "MAT.pair_flags"), Some(0x3800_0002));
    m.attributes.insert("Glow".to_owned(), vec![0.25]);
    m.virtual_inputs.insert("$decal".to_owned());
    let b = TableBinding::new(&table, &m);
    assert_eq!(b.value(Kind::I, "MAT.pair_flags"), Some(0x3800_000E));
    // A float member that holds the word, read as a float and not converted
    // to an integer (that conversion reads the word, `packed_float`): a float
    // is exact only up to 2^24, and this word is above it. No source says
    // which float the game holds, so it has no value (WOR-648 review).
    assert_eq!(b.value(Kind::F, "MAT.pair_flags"), None);
    assert!(b.packed_float("MAT.pair_flags"));
    assert!(!b.packed_float("MAT.strength"));
    let pair = b.live("MAT.pair_flags", Some((16, 16)), Unpack::Half).unwrap();
    assert_eq!((pair.name.as_str(), pair.class, pair.foldable), ("Pair", LiveClass::PackedField, true));
    assert!(b.live("MAT.pair_flags", Some((4, 4)), Unpack::Integer).is_err());
    // A parameter without a value: the word has none.
    m.params.remove("Blend");
    assert_eq!(TableBinding::new(&table, &m).value(Kind::I, "MAT.pair_flags"), None);
}

#[test]
fn a_member_with_another_name_reads_its_parameter() {
    let table = Table::parse(BLOCK).unwrap();
    let m = block_material();
    let b = TableBinding::new(&table, &m);
    assert_eq!(b.value(Kind::F, "MAT.strength"), Some(0.5f32.to_bits()));
    assert_eq!(b.live("MAT.strength", None, Unpack::Float).unwrap().name, "Blend");
}

#[test]
fn the_index_of_an_image_array_selects_the_image_of_a_layer() {
    let table = Table::parse(BLOCK).unwrap();
    let m = block_material();
    let b = TableBinding::new(&table, &m);
    // Each byte of the word is the index of the layer in `layer_names`.
    assert_eq!(b.value(Kind::I, "MAT.ids.x"), Some(0));
    assert_eq!(b.value(Kind::I, "MAT.ids.y"), Some(0x0101_0101));
    // As a float: exact for 0; 0x0101_0101 is above 2^24 and is no float.
    assert_eq!(b.value(Kind::F, "MAT.ids.x"), Some(0.0f32.to_bits()));
    assert_eq!(b.value(Kind::F, "MAT.ids.y"), None);
    assert!(b.structural("MAT.ids.y"));
    assert!(!b.structural("MAT.pair_flags"));
    assert_eq!(b.array_image("diffArray", 1).as_deref(), Some("Wear_Diffuse"));
    assert_eq!(b.array_image("diffArray", 2), None);
    assert_eq!(b.array_image("other", 0), None);
}

#[test]
fn a_table_with_a_defect_in_its_block_rules_is_refused() {
    let unknown_layer = BLOCK.replace(r#""ids.y": "Wear""#, r#""ids.y": "Top""#);
    assert!(Table::parse(&unknown_layer).unwrap_err().contains("Top"));
    let unknown_texture = BLOCK.replace(r#""diffArray": "Diffuse""#, r#""diffArray": "Normal""#);
    assert!(Table::parse(&unknown_texture).unwrap_err().contains("Normal"));
    let no_note = BLOCK.replace("assumed: invented for the test", "invented");
    assert!(Table::parse(&no_note).unwrap_err().contains("assumed"));
    let both = BLOCK.replace(r#""constant": {"value": 0"#, r#""factors": ["param.Blend"], "constant": {"value": 0"#);
    assert!(Table::parse(&both).is_err());
    let overlap = BLOCK.replace(r#""name": "Rotate", "shift": 1"#, r#""name": "Rotate", "shift": 0"#);
    assert!(Table::parse(&overlap).unwrap_err().contains("overlap"));
}

#[test]
fn a_field_with_a_value_for_a_missing_source_keeps_its_word() {
    let table = Table::parse(BLOCK).unwrap();
    let mut m = block_material();
    assert_eq!(TableBinding::new(&table, &m).value(Kind::I, "MAT.strength_flags"), Some(0x0000_0002));
    m.params.insert("Strength".to_owned(), vec![1.0]);
    assert_eq!(TableBinding::new(&table, &m).value(Kind::I, "MAT.strength_flags"), Some(0x3C00_0002));
    // The other fields still need their sources.
    m.params.remove("UseMask");
    assert_eq!(TableBinding::new(&table, &m).value(Kind::I, "MAT.strength_flags"), None);
    let no_note = BLOCK.replace(r#""if_missing": {"value": 0, "assumed": "assumed: invented for the test"}"#, r#""if_missing": {"value": 0, "assumed": "x"}"#);
    assert!(Table::parse(&no_note).unwrap_err().contains("assumed"));
}

/// An instance value that the add-on drives after import (a wrinkle weight
/// of the skin, keyed by animation) is an input with the table's name. It is
/// never folded, also at 0, its first state.
#[test]
fn an_instance_input_keeps_its_name_and_is_never_folded() {
    let with = |inputs: &str| {
        Table::parse(&DEMO.replacen(r#""instance_floats""#, &format!(r#""instance_inputs": {inputs}, "instance_floats""#), 1))
    };
    let table = with(r#"{"Instance Dirt": "Dirt"}"#).expect("an instance input of a value of the table parses");
    let m = material();
    let b = TableBinding::new(&table, &m);
    assert_eq!(b.value(Kind::F, "Instance Dirt"), Some(0.0f32.to_bits()));
    let live = b.live("Instance Dirt", None, Unpack::Float).unwrap();
    assert_eq!((live.name.as_str(), live.foldable, live.class), ("Dirt", false, LiveClass::Parameter));

    let mut g = Graph::new();
    let dirt = g.leaf(Kind::F, "Instance Dirt");
    let v = specialize(&g, &[dirt], &b).unwrap();
    let live: Vec<(&str, Option<f32>)> = v.live.iter().map(|(k, l)| (k.as_str(), l.value)).collect();
    assert_eq!(live, [("live:Dirt", Some(0.0))]);
    assert!(v.folded.is_empty());

    // The leaf must be a value of the table (`INST.wrinkle[0].x` is not).
    let err = with(r#"{"INST.wrinkle[0].x": "wrinkle_00"}"#).unwrap_err();
    assert!(err.contains("INST.wrinkle[0].x"), "{err}");
}

/// The glass colour of the palette is one word, `Glass`, in the table of
/// GlassPBR: entry 1, part `glass`, the same field layout as a decal colour.
#[test]
fn the_glass_word_of_the_palette_is_the_part_glass() {
    let table = tables().unwrap().into_iter().find(|t| t.family == "GlassPBR").expect("a table for GlassPBR");
    let m = material();
    let b = TableBinding::new(&table, &m);
    let word = "PackedTintPaletteBuffer.0[*].Glass";
    assert_eq!(b.value(Kind::I, word), None);
    for (component, shift) in [(0u8, 24u32), (1, 16), (2, 8)] {
        let live = b.live(word, Some((shift, 8)), Unpack::Unorm).expect("the glass field binds");
        assert_eq!((live.name.as_str(), live.component), ("Palette Entry 1 Glass", Some(component)));
        assert_eq!(live.class, LiveClass::Palette { entry: 1, part: PalettePart::Glass });
        assert!(live.sqrt && !live.foldable);
    }
    assert_eq!(PalettePart::Glass.value_type(), starbreaker_shadergraph::ValueType::Vector);
    let err = b.live(word, Some((0, 8)), Unpack::Unorm).unwrap_err();
    assert!(err.contains("Glass[0:8]"), "{err}");
}

#[test]
fn a_layer_blend_decal_coordinate_is_zero_so_no_decal_branch_runs() {
    // LayerBlend_V2 with DECALS: the vertex shader decodes DECAL_TC from the
    // vertex colour for each vertex, which the graph cannot do. The table
    // makes it 0, and each decal branch of the pixel shader tests a
    // coordinate above 0, so the branch and its stencil reads fold away.
    let all = tables().unwrap();
    let table = all.iter().find(|t| t.family == "LayerBlend_V2").unwrap();
    let sources = table.pixel_sources(&BTreeMap::new());
    for leaf in ["in.var.DECAL_TC.x", "in.var.DECAL_TC.y"] {
        assert_eq!(sources.get(leaf), Some(&MeshSource::Constant(0.0)), "{leaf}");
    }

    let m = MaterialValues { mesh: sources, ..MaterialValues::default() };
    let b = TableBinding::new(table, &m);
    let mut g = Graph::new();
    let tc = g.leaf(Kind::F, "in.var.DECAL_TC.x");
    let zero = g.float(0.0);
    let decal = g.op(ScalarOp::FGt, &[tc, zero]);
    let stencil = g.leaf(Kind::F, "CustomMaterialData.g_layerBlendData[0].stencilData.diffRGB1_opacity");
    let base = g.float(0.25);
    let out = g.select(decal, stencil, base);
    let v = specialize(&g, &[out], &b).unwrap();
    assert_eq!(v.graph.const_bits(v.roots[0]), Some(0.25f32.to_bits()));
}

/// `HairPBR` with `%HAIR_CAP` and `Eye` with an overlay flag have no Z pass:
/// the technique `General` draws only the forward pass (`HairPS`, alpha
/// blended; `EyePS`, `ONE, SRC_ALPHA` for the wet layer, no blend for the AO
/// overlay, whose pixels are all discarded). Other materials keep the G-buffer.
#[test]
fn hair_caps_and_eye_overlays_draw_their_forward_pass() {
    let all = tables().expect("the shipped tables parse");
    let pass = |family: &str, flag: &str| {
        let t = all.iter().find(|t| t.family == family).unwrap();
        let p = t.pass(&[flag.to_owned()], false, 1.0).unwrap();
        (p.entry, p.blend, t.lit.as_ref().is_some_and(|rule| rule.lights(&[flag.to_owned()])))
    };
    assert_eq!(pass("HairPBR", "HAIR_CAP"), ("HairPS".into(), Some(Blend::Alpha), true));
    assert_eq!(pass("HairPBR", "HAIR_CARDS"), ("ZPassPS".into(), None, false));
    assert_eq!(pass("Eye", "EYE_SPECULAR_OVERLAY"), ("EyePS".into(), Some(Blend::OneSrcAlpha), true));
    assert_eq!(pass("Eye", "EYE_AO_OVERLAY"), ("EyePS".into(), Some(Blend::Opaque), false));
    assert_eq!(pass("Eye", "EYE_PROCEDURAL_EYEBALL"), ("EyeZPassPS".into(), None, false));
}

/// A pixel input whose vertex binding assumes the probe's uniform values
/// keeps its binding only for a material with those values (WOR-975).
#[test]
fn a_binding_that_assumes_a_probe_uniform_holds_only_for_a_material_with_that_value() {
    use starbreaker_shadergraph::vertex::Assumption;
    let table = uniforms_table();
    let assume = |leaf: &str, kind: Kind, bits: u32| Assumption { leaf: leaf.to_owned(), kind, bits };
    let mut m = material();
    m.params.insert("Tiling".to_owned(), vec![0.0]);
    m.params.insert("WorldTiling".to_owned(), vec![2.0]);
    m.params.insert("PosScale".to_owned(), vec![1.0]);
    let assumed = BTreeMap::from([
        // The material has the probe's value: the binding holds.
        ("in.UV.x".to_owned(), vec![assume("MAT.Tiling", Kind::F, 0.0f32.to_bits())]),
        ("in.P.x".to_owned(), vec![assume("MAT.PosScale", Kind::F, 1.0f32.to_bits())]),
        // The material has another value.
        ("in.UV.y".to_owned(), vec![assume("MAT.WorldTiling", Kind::F, 0.0f32.to_bits())]),
        // A member of the material block with no value keeps the probe's.
        ("in.UV.z".to_owned(), vec![assume("MAT.Missing", Kind::F, 0.0f32.to_bits())]),
        // The first assumption that fails is the reason.
        (
            "in.UV.w".to_owned(),
            vec![assume("MAT.Missing", Kind::F, 0), assume("MAT.PosScale", Kind::F, 0), assume("MAT.WorldTiling", Kind::F, 0)],
        ),
        // Not of the material, and no value: the view is not moved.
        ("in.S.x".to_owned(), vec![assume("CAM.Pos.x", Kind::F, 0.0f32.to_bits())]),
        // Not of the material, with a value of the table that differs.
        ("in.S.y".to_owned(), vec![assume("V.gain", Kind::F, 0.0f32.to_bits())]),
    ]);
    let failures = TableBinding::new(&table, &m).assumption_failures(&assumed);
    let keys: Vec<&str> = failures.keys().map(String::as_str).collect();
    assert_eq!(keys, ["in.S.y", "in.UV.w", "in.UV.y"]);
    assert_eq!(
        failures["in.UV.y"],
        "the vertex stage binds the pixel input in.UV.y for MAT.WorldTiling = 0; the material has 2"
    );
    assert!(failures["in.UV.w"].contains("MAT.PosScale = 0; the material has 1"), "{}", failures["in.UV.w"]);
}

/// A material parameter that only bends the mesh in the vertex stage (wind)
/// keeps the probe's value there, as the export writes the mesh unbent
/// (WOR-4054). Another parameter that differs still fails, and the pixel
/// stage still reads the material's value.
#[test]
fn a_still_uniform_keeps_the_probe_value_in_the_vertex_stage_only() {
    use starbreaker_shadergraph::vertex::Assumption;
    let mut json: serde_json::Value = serde_json::from_str(DEMO).unwrap();
    json["still_uniforms"] = serde_json::json!({"MAT.Wind_": "assumed: the mesh is not bent"});
    let table = Table::parse(&json.to_string()).unwrap();
    let mut m = material();
    m.params.insert("Wind_Noise".to_owned(), vec![0.3]);
    m.params.insert("Falloff".to_owned(), vec![0.5]);
    let assume = |leaf: &str| Assumption { leaf: leaf.to_owned(), kind: Kind::F, bits: 0 };
    let assumed = BTreeMap::from([
        ("in.P.x".to_owned(), vec![assume("MAT.Wind_Noise")]),
        ("in.P.y".to_owned(), vec![assume("MAT.Wind_Noise"), assume("MAT.Falloff")]),
    ]);
    let binding = TableBinding::new(&table, &m);
    let failures = binding.assumption_failures(&assumed);
    assert_eq!(failures.keys().collect::<Vec<_>>(), ["in.P.y"]);
    assert!(failures["in.P.y"].contains("MAT.Falloff = 0; the material has 0.5"), "{}", failures["in.P.y"]);
    assert_eq!(binding.vertex_value(Kind::F, "MAT.Wind_Noise"), None);
    assert_eq!(binding.value(Kind::F, "MAT.Wind_Noise"), Some(0.3f32.to_bits()));

    for (prefix, note) in [("MAT.Wind_", "no wind"), ("MAT.", "assumed: all"), ("CAM.Wind_", "assumed: not the material")] {
        json["still_uniforms"] = serde_json::json!({prefix: note});
        assert!(Table::parse(&json.to_string()).is_err(), "{prefix} {note}");
    }
}

/// The number of steps of a loop is a parameter of the material (WOR-4939).
#[test]
fn a_loop_count_is_a_part_of_the_material_block() {
    let parse = |leaf: &str, note: &str| {
        let mut json: serde_json::Value = serde_json::from_str(DEMO).unwrap();
        json["loop_counts"] = serde_json::json!({leaf: note});
        Table::parse(&json.to_string()).map(|t| t.loop_counts)
    };
    let block = Table::parse(DEMO).unwrap().material_block;
    let leaf = format!("{block}Steps");
    assert!(parse(&leaf, "engine: the steps of the search").unwrap().contains_key(&leaf));
    for (leaf, note) in [(leaf.as_str(), "the steps"), (block.as_str(), "engine: all"), ("other.Steps", "engine: the steps")] {
        assert!(parse(leaf, note).is_err(), "{leaf}: {note}");
    }
}

/// The note of a texture that only moves the mesh says that its value is
/// assumed (WOR-4424).
#[test]
fn a_still_texture_has_a_note_that_starts_with_assumed() {
    let mut json: serde_json::Value = serde_json::from_str(DEMO).unwrap();
    json["still_textures"] = serde_json::json!({"Water": "assumed: the mesh is at rest"});
    assert!(Table::parse(&json.to_string()).unwrap().still_textures.contains_key("Water"));
    json["still_textures"] = serde_json::json!({"Water": "the mesh is at rest"});
    assert!(Table::parse(&json.to_string()).is_err());
}

#[test]
fn texture_matrix_rules_bind_every_cell_and_require_a_value() {
    let mut json: serde_json::Value = serde_json::from_str(DEMO).unwrap();
    json["texture_matrices"] = serde_json::json!({"MAT.SyntheticMatrix": "SyntheticSlot"});
    let table = Table::parse(&json.to_string()).unwrap();
    let mut values = MaterialValues::default();
    values.attributes.insert("SyntheticSlot.TexCoordMatrix".into(), (0..16).map(|i| i as f32).collect());
    let binding = TableBinding::new(&table, &values);
    for r in 0..4 {
        for (c, name) in ["x", "y", "z", "w"].into_iter().enumerate() {
            assert_eq!(binding.value(Kind::F, &format!("MAT.SyntheticMatrix[{r}].{name}")), Some(((r * 4 + c) as f32).to_bits()));
        }
    }
    let assumed = BTreeMap::from([("in.uv.x".into(), vec![starbreaker_shadergraph::vertex::Assumption {
        leaf: "MAT.SyntheticMatrix[0].x".into(), kind: Kind::F, bits: 1.0f32.to_bits(),
    }])]);
    assert_eq!(binding.assumption_failures(&assumed).len(), 1);
    let missing = MaterialValues::default();
    assert_eq!(TableBinding::new(&table, &missing).assumption_failures(&assumed).len(), 1);
}

#[test]
fn affine_uv_specialization_evaluates_and_keys_each_transform() {
    use starbreaker_shadergraph::graph::{Inputs, TexRead};
    struct UV;
    impl Inputs for UV {
        fn leaf(&mut self, _: Kind, name: &str) -> u32 {
            match name { "mesh.uv.x" => 0.25f32, "mesh.uv.y" => 0.75, _ => panic!("{name}") }.to_bits()
        }
        fn texture(&mut self, _: &TexRead, _: &[f32], _: Option<f32>) -> [f32; 4] { panic!("no texture") }
    }
    let table = Table::parse(DEMO).unwrap();
    let mut graph = Graph::new();
    let root = graph.leaf(Kind::F, "in.uv.x");
    let mut m = MaterialValues::default();
    m.mesh.insert("in.uv.x".into(), MeshSource::UvAffine([3.0, -2.0, 0.0, 0.0, 0.125]));
    let a = specialize(&graph, &[root], &TableBinding::new(&table, &m)).unwrap();
    assert_eq!(a.graph.evaluate(&a.roots, &mut UV), vec![(-0.625f32).to_bits()]);
    m.mesh.insert("in.uv.x".into(), MeshSource::UvAffine([5.0, -2.0, 0.0, 0.0, 0.125]));
    let b = specialize(&graph, &[root], &TableBinding::new(&table, &m)).unwrap();
    assert_eq!(b.graph.evaluate(&b.roots, &mut UV), vec![(-0.125f32).to_bits()]);
    assert_ne!(a.key("same shader"), b.key("same shader"));
}

/// WOR-1111: a texture matrix cell that the material moves with time is
/// written as its expression of the `time` input; the expression is in the
/// key. All values are synthetic.
#[test]
fn a_moving_matrix_cell_reads_the_time_input() {
    use starbreaker_shadergraph::fold::ScalarOp;
    use starbreaker_shadergraph::graph::{Inputs, TexRead};
    use starbreaker_shadergraph::time::{TIME, TimeExpr};
    use starbreaker_shadergraph::vertex::AffineCells;
    struct At(f32);
    impl Inputs for At {
        fn leaf(&mut self, _: Kind, name: &str) -> u32 {
            match name { "mesh.uv.x" => 0.25f32, "mesh.uv.y" => 0.75, TIME => self.0, _ => panic!("{name}") }.to_bits()
        }
        fn texture(&mut self, _: &TexRead, _: &[f32], _: Option<f32>) -> [f32; 4] { panic!("no texture") }
    }
    let mut json: serde_json::Value = serde_json::from_str(DEMO).unwrap();
    json["texture_matrices"] = serde_json::json!({"MAT.SyntheticMatrix": "SyntheticSlot"});
    let table = Table::parse(&json.to_string()).unwrap();
    let mut graph = Graph::new();
    let root = graph.leaf(Kind::F, "in.uv.x");
    // u' = 2 u + offset(t), offset(t) = 0.5 t (the cell [3].x, element 12).
    let cell = "MAT.SyntheticMatrix[3].x";
    let affine = AffineCells { base: [2.0, 0.0, 0.0, 0.0, 0.0], cells: BTreeMap::from([(cell.to_owned(), [0.0, 0.0, 0.0, 0.0, 1.0])]) };
    let mut m = MaterialValues::default();
    m.mesh.insert("in.uv.x".into(), MeshSource::UvAffineCells(affine));
    m.moving.insert("SyntheticSlot.TexCoordMatrix.12".into(), TimeExpr::Time * TimeExpr::from(0.5));
    let a = specialize(&graph, &[root], &TableBinding::new(&table, &m)).unwrap();
    assert_eq!(a.graph.evaluate(&a.roots, &mut At(0.0)), vec![0.5f32.to_bits()]);
    assert_eq!(a.graph.evaluate(&a.roots, &mut At(3.0)), vec![2.0f32.to_bits()]);
    m.moving.insert("SyntheticSlot.TexCoordMatrix.12".into(), TimeExpr::op(ScalarOp::Sin, vec![TimeExpr::Time]));
    let b = specialize(&graph, &[root], &TableBinding::new(&table, &m)).unwrap();
    assert_ne!(a.key("same shader"), b.key("same shader"));
    // The pixel shader reads the moving cell itself.
    let mut direct = Graph::new();
    let read = direct.leaf(Kind::F, cell);
    let c = specialize(&direct, &[read], &TableBinding::new(&table, &m)).unwrap();
    assert_eq!(c.graph.evaluate(&c.roots, &mut At(0.5)), vec![0.5f32.sin().to_bits()]);
    // With no expression for the cell, no graph.
    m.moving.clear();
    assert!(specialize(&graph, &[root], &TableBinding::new(&table, &m)).is_err());
    let source = m.mesh["in.uv.x"].clone();
    let decoded: MeshSource = serde_json::from_value(source.to_json()).unwrap();
    assert_eq!(decoded, source);
}

#[test]
fn affine_uv_mesh_bindings_roundtrip_through_the_cache_json() {
    let source = MeshSource::UvAffine([3.0, -2.0, 0.5, -0.25, 0.125]);
    let decoded: MeshSource = serde_json::from_value(source.to_json()).unwrap();
    assert_eq!(decoded, source);
}

/// General without DEPTHPASS draws both compiled entries; DEPTHPASS keeps
/// the one-pass shader. The material blend does not change the technique.
#[test]
fn uimesh_general_uses_the_compiled_colour_and_alpha_passes() {
    let all = tables().unwrap();
    let ui = all.iter().find(|t| t.family == "UIMesh").unwrap();
    let general = ui.fallback_pass(&[], false, 1.0).unwrap();
    assert_eq!((general.entry.as_str(), general.blend), ("UIMeshAdditivePS", Some(Blend::Premultiplied)));
    let depth = ui.pass(&["DEPTHPASS".into()], false, 1.0).unwrap();
    assert_eq!((depth.entry.as_str(), depth.blend), ("UIMeshPS", Some(Blend::Alpha)));
}

/// A composed forward pass names its alpha entry explicitly; it does not
/// pretend that the colour shader returned the alpha of the other pass.
#[test]
fn a_forward_pass_can_name_the_compiled_alpha_entry() {
    let pair = r#""forward": [{"entry":"ColourPS", "alpha_entry":"AlphaPS", "blend":"premultiplied"}],"#;
    let json = DEMO.replace(r#""gbuffer_entry": "DemoPS","#, pair);
    assert!(Table::parse(&json).is_ok(), "a paired premultiplied pass must parse");
}

#[test]
fn an_alpha_entry_cannot_silently_change_the_blend() {
    for state in [r#""blend":"additive""#, r#""blend":"premultiplied", "material_state":true"#] {
        let pair = format!(r#""forward": [{{"entry":"ColourPS", "alpha_entry":"AlphaPS", {state}}}],"#);
        let json = DEMO.replace(r#""gbuffer_entry": "DemoPS","#, &pair);
        assert!(Table::parse(&json).unwrap_err().contains("fixed premultiplied"));
    }
}

#[test]
fn the_screen_main_view_fallback_ignores_material_blend_state() {
    let all = tables().unwrap();
    let screen = all.iter().find(|t| t.family == "DisplayScreen").unwrap();
    for (additive, opacity) in [(false, 1.0), (true, 1.0), (false, 0.25)] {
        assert_eq!(screen.pass(&[], additive, opacity).unwrap().blend, None);
        let pass = screen.fallback_pass(&[], additive, opacity).unwrap();
        assert_eq!((pass.entry.as_str(), pass.blend), ("DisplayScreenPS", Some(Blend::Opaque)));
        assert_eq!(pass.vertex_entry.as_deref(), Some("DisplayScreenVS"));
        assert_eq!(pass.runtime_flags, ["%_RT_TILED_SHADING", "%_RT_FOG"]);
    }
    assert!(screen.lit.as_ref().is_some_and(|r| r.lights(&[])));
}

/// Use the existing equivalent single-module shader when it is cached;
/// only its absence needs the alpha-plus-additive representation.
#[test]
fn uimesh_keeps_the_preferred_equivalent_and_offers_the_compiled_pair_as_fallback() {
    let all = tables().unwrap();
    let ui = all.iter().find(|t| t.family == "UIMesh").unwrap();
    assert_eq!(ui.pass(&[], false, 1.0).unwrap().entry, "UIMeshPS");
    let fallback = ui.fallback_pass(&[], false, 1.0).unwrap();
    assert_eq!(fallback.entry, "UIMeshAdditivePS");
    assert_eq!(fallback.alpha_entry.as_deref(), Some("UIMeshAlphaPS"));
    let both = vec!["DEPTHPASS".into(), "SINGLE_PASS_ADDITIVE_BLENDING".into()];
    let additive = ui.pass(&both, false, 1.0).unwrap();
    assert_eq!((additive.entry.as_str(), additive.blend), ("UIMeshAdditivePS", Some(Blend::Additive)));
    assert!(ui.fallback_pass(&both, false, 1.0).is_none());
}

/// WOR-1125: the volume pixel shader of HolographicProjection reads the
/// render target of the holographic volume, which the engine draws at run
/// time (the particle pass reads it before the pixel stage, in
/// `CalculateParticlePosition`), so the table names it (and the scene
/// behind) as run-time textures.
#[test]
fn the_holographic_projection_table_names_its_run_time_textures() {
    let all = tables().expect("the shipped tables parse");
    let holo = all.iter().find(|t| t.family == "HolographicProjection").expect("a table for HolographicProjection");
    for image in ["RTTTexture", "SceneTexture", "SceneDepthTexture"] {
        assert!(holo.runtime_textures.contains_key(image), "{image}");
    }
    let volume = holo.pass(&[], false, 1.0).unwrap();
    assert_eq!((volume.entry.as_str(), volume.blend), ("HolographicProjectionPS", Some(Blend::Opaque)));
    let particles = holo.pass(&["PARTICLE_PROJECTION".into()], false, 1.0).unwrap();
    assert_eq!((particles.entry.as_str(), particles.blend), ("HolographicProjection2DPS", Some(Blend::Additive)));
}

/// WOR-1130 / WOR-1269: Vegetation reads the season at the camera, a value
/// of the world that the engine sets for each frame: the table names it as
/// the `view` input `season`, not as a run-time value. It writes lighting
/// models 0, 3, 6 and 11, each with the lighting type `standard`.
#[test]
fn the_vegetation_table_names_the_season_as_a_view_input() {
    let all = tables().expect("the shipped tables parse");
    let veg = all.iter().find(|t| t.family == "Vegetation").expect("a table for Vegetation");
    assert!(veg.runtime_values.is_empty());
    let fields = &veg.view_fields["CB_PER_VIEW_COMMON.g_PlanetData.y"];
    assert_eq!(fields.iter().map(|f| (f.shift, f.width, f.input.as_str())).collect::<Vec<_>>(), [(0, 16, "season")]);
    for model in ["0", "3", "6", "11"] {
        assert_eq!(veg.lighting_models.get(model), Some(&LightingType::Standard), "{model}");
    }
}

#[test]
fn a_view_field_says_why_and_names_a_known_input() {
    let json = include_str!("../data/Vegetation.json");
    let veg = Table::parse(json).unwrap();
    let why = &veg.view_fields["CB_PER_VIEW_COMMON.g_PlanetData.y"][0].why;
    let blank = json.replace(why.as_str(), " ");
    assert!(Table::parse(&blank).unwrap_err().contains("view field"));
    let unknown = json.replace("\"input\": \"season\"", "\"input\": \"weather\"");
    assert!(Table::parse(&unknown).unwrap_err().contains("view field"));
}

/// WOR-1547: with %DBA_GLOBAL the engine multiplies a screen's (a hologram's,
/// a glass's) emission by `GetGlobalDBAMultiplier_HDR()` (OpticsExposure):
/// the frame's adapted luminance / 0.18, which follows the auto exposure. A
/// constant 0.18 is right only at exposure 1; in a dark interior (exposure
/// ~67) every such screen was ~67x too bright. Each family names the
/// exposure state as `view` inputs, not as constants.
#[test]
fn the_exposure_state_is_a_view_input_of_each_family_that_reads_it() {
    let all = tables().expect("the shipped tables parse");
    for family in ["DisplayScreen", "UIPlane", "UIMesh", "HolographicProjection", "GlassPBR", "HologramCIG"] {
        let t = all.iter().find(|t| t.family == family).expect(family);
        let adapted = "ExposureState.0[*].adaptedLuminance";
        assert!(!t.view_constants.contains_key(adapted), "{family}");
        assert_eq!(t.view_inputs[adapted].input, "adapted_luminance", "{family}");
        let mean = "ExposureState.0[*].logLumAvg";
        assert!(!t.view_constants.contains_key(mean), "{family}");
        if let Some(rule) = t.view_inputs.get(mean) {
            assert_eq!(rule.input, "mean_log_luminance", "{family}");
        }
    }
}

/// `RTT_HasPremultipliedSrc()` is `(asuint(RenderToTextureSizeParams[1].w)
/// & 0x200) != 0` (renderToTextureLib). The render target input gives the
/// game's premultiplied atlas value (WOR-2174), and the engine sets the flag
/// per draw. The 400i holo MFD (UIPlane) shows a 0.1-alpha fill at c·a², so
/// the flag is off there; the Gladius physical MFDs (DisplayScreen) show
/// their low-alpha fills at c·a or brighter, so the flag is on there: the
/// shader divides by the alpha and multiplies by it again (WOR-2199).
#[test]
fn the_premultiplied_source_flag_follows_the_family() {
    let all = tables().expect("the shipped tables parse");
    let flag = |family: &str| {
        let t = all.iter().find(|t| t.family == family).expect(family);
        let m = MaterialValues::default();
        let mut g = Graph::new();
        let w = g.leaf(Kind::F, "PER_INSTANCE.RenderToTextureSizeParams[1].w");
        let bits = g.op(ScalarOp::F2Bits, &[w]);
        let (mask, zero) = (g.int(0x200), g.int(0));
        let and = g.op(ScalarOp::BAnd, &[bits, mask]);
        let on = g.op(ScalarOp::INe, &[and, zero]);
        let v = specialize(&g, &[on], &TableBinding::new(t, &m)).unwrap();
        v.graph.const_bits(v.roots[0]).unwrap_or_else(|| panic!("{family}: the flag folds")) != 0
    };
    assert!(flag("DisplayScreen"));
    assert!(!flag("UIPlane"));
    assert!(!flag("GlassPBR"));
}

#[test]
fn a_view_input_says_why_and_names_a_known_input() {
    let json = include_str!("../data/DisplayScreen.json");
    let screen = Table::parse(json).unwrap();
    let why = &screen.view_inputs["ExposureState.0[*].adaptedLuminance"].why;
    let blank = json.replace(why.as_str(), " ");
    assert!(Table::parse(&blank).unwrap_err().contains("view input"));
    let unknown = json.replace("\"input\": \"adapted_luminance\"", "\"input\": \"weather\"");
    assert!(Table::parse(&unknown).unwrap_err().contains("view input"));
}

/// `GetGlobalDBAMultiplier_HDR()` is `clamp(adaptedLum, 2^-11.97, 2.048) /
/// 0.18`: the variant reads the `view` input `adapted_luminance` in place of
/// `ExposureState[0].adaptedLuminance`, so the clamp and the divide stay in
/// the graph (WOR-1547).
#[test]
fn the_dba_multiplier_reads_the_adapted_luminance() {
    let screen = Table::parse(include_str!("../data/DisplayScreen.json")).unwrap();
    let m = MaterialValues::default();
    let mut g = Graph::new();
    let lum = g.leaf(Kind::F, "ExposureState.0[*].adaptedLuminance");
    let (lo, hi) = (g.float(0.00025), g.float(2.048));
    let low = g.op(ScalarOp::Max, &[lum, lo]);
    let clamped = g.op(ScalarOp::Min, &[low, hi]);
    let scale = g.float(5.5556);
    let out = g.op(ScalarOp::Mul, &[clamped, scale]);
    let v = specialize(&g, &[out], &TableBinding::new(&screen, &m)).unwrap();
    let leaves: Vec<String> = v
        .graph
        .live(&v.roots)
        .into_iter()
        .filter_map(|n| match &v.graph.node(n).op {
            Op::Leaf(name) => Some(name.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(leaves, [starbreaker_shadergraph::bind::ADAPTED_LUMINANCE]);
    assert!(v.live.is_empty() && v.structural.is_empty());
}

/// `GetSeasonAtCamera()` is `UnpackHalf2(asuint(g_PlanetData.y)).y`, and
/// CIGMathLib's `UnpackHalf2` is `float2(f16tof32(p >> 16), f16tof32(p))`:
/// the season is the low half, `f16tof32` of the whole word, as the compiled
/// shader reads it. The variant reads the `view` input `season` in its place
/// (WOR-1269). The high half (`GetBedrockMaxAngle`) has no rule: refused.
#[test]
fn the_low_half_of_the_planet_word_is_the_season() {
    let veg = Table::parse(include_str!("../data/Vegetation.json")).unwrap();
    let m = MaterialValues::default();
    let mut g = Graph::new();
    let word = g.leaf(Kind::F, "CB_PER_VIEW_COMMON.g_PlanetData.y");
    let bits = g.op(ScalarOp::F2Bits, &[word]);
    let season = g.op(ScalarOp::Half, &[bits]);
    let offset = g.float(0.25);
    let shifted = g.op(ScalarOp::Add, &[season, offset]);
    let out = g.op(ScalarOp::Fract, &[shifted]);
    let v = specialize(&g, &[out], &TableBinding::new(&veg, &m)).unwrap();
    let leaves: Vec<String> = v
        .graph
        .live(&v.roots)
        .into_iter()
        .filter_map(|n| match &v.graph.node(n).op {
            Op::Leaf(name) | Op::Field { leaf: name, .. } => Some(name.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(leaves, [starbreaker_shadergraph::bind::SEASON]);
    assert!(v.live.is_empty() && v.structural.is_empty());

    let sixteen = g.int(16);
    let high = g.op(ScalarOp::Shr, &[bits, sixteen]);
    let bedrock = g.op(ScalarOp::Half, &[high]);
    let err = specialize(&g, &[bedrock], &TableBinding::new(&veg, &m)).unwrap_err().to_string();
    assert!(err.contains("g_PlanetData.y[16:16]"), "{err}");
}

/// WOR-1133: both Shield pixel shaders read the scene behind the shield
/// (`$SceneTarget`), which the engine draws at run time; each is one forward
/// pass with tessellation, blended as its technique says.
#[test]
fn the_shield_tables_name_the_scene_behind_as_a_run_time_texture() {
    let all = tables().expect("the shipped tables parse");
    for (family, blend) in [("Shield", Blend::Alpha), ("Shield_Holo", Blend::Additive)] {
        let table = all.iter().find(|t| t.family == family).expect(family);
        assert!(table.runtime_textures.contains_key("envMapRefr"), "{family}");
        assert_eq!(table.domain_entry.as_deref(), Some("ShieldDS"), "{family}");
        let pass = table.pass(&[], false, 1.0).unwrap();
        assert_eq!((pass.entry.as_str(), pass.blend), ("ShieldPS", Some(blend)), "{family}");
    }
}

/// LayerBlend_V2 adds the instance glow only when the material word has
/// `MISC_FLAG_LINKED_GLOW` (bit 0 of `pomDispl_miscFlags`), times its own
/// glow factor (the low half of `mtlGlow_glowFactor`), not
/// `GetPerInstanceGlowFactor()` (WOR-1397). The flag is the material's
/// MtlFlags bit 0x8000 (a `mtl_flags.` factor), the factor the engine's
/// per-instance glow factor `$GlowFactor` (WOR-1463/1466), and the instance
/// glow is the same live vector input as in WOR-1381.
#[test]
fn layer_blend_links_the_instance_glow_by_the_mtl_flags() {
    let all = tables().unwrap();
    let table = all.iter().find(|t| t.family == "LayerBlend_V2").unwrap();
    let block = "CustomMaterialData.g_layerBlendData[*].";
    let misc = format!("{block}pomDispl_miscFlags");
    let glow = format!("{block}mtlGlow_glowFactor");
    let mut m = MaterialValues::default();
    m.params.insert("PomDisplacement".to_owned(), vec![0.0]);
    m.params.insert("RotateLayerUVs".to_owned(), vec![0.0]);
    m.params.insert("EmissiveMode".to_owned(), vec![0.0]);
    let word = |m: &MaterialValues, leaf: &str| TableBinding::new(table, m).value(Kind::I, leaf);
    assert_eq!(word(&m, &misc), Some(0), "no MtlFlags: not linked");
    m.mtl_flags = 0x0300_00A0;
    assert_eq!(word(&m, &misc), Some(0), "an unlinked material");
    m.mtl_flags = 0x0300_80A0;
    assert_eq!(word(&m, &misc), Some(1), "a linked material");
    // Material Glow 0 in the high half; the low half is half($GlowFactor).
    m.attributes.insert("$GlowFactor".to_owned(), vec![1.0]);
    assert_eq!(word(&m, &glow), Some(0x3C00), "linked: factor 1");
    m.attributes.insert("$GlowFactor".to_owned(), vec![2.0]);
    assert_eq!(word(&m, &glow), Some(0x4000), "linked with a TexSlot1 texture: factor 2");
    let binding = TableBinding::new(table, &m);
    let rg = "cbInstanceBuffer.InstanceBuffer[*].nonMassInstData.glowRG";
    let b = "cbInstanceBuffer.InstanceBuffer[*].nonMassInstData.glowB_dissolveBiasScale_skinningExtraWeights_projEffects_unused";
    for (leaf, field, component) in [(rg, (16, 16), 0), (rg, (0, 16), 1), (b, (16, 16), 2)] {
        let live = binding.live(leaf, Some(field), Unpack::Half).unwrap();
        assert_eq!((live.name.as_str(), live.component, live.foldable), ("Instance Glow", Some(component), false), "{leaf}");
    }
}

/// A `mtl_flags.<mask>` factor needs a mask: a table with a bad one is refused.
#[test]
fn a_mtl_flags_factor_has_a_mask() {
    let bad = include_str!("../data/LayerBlend_V2.json").replace("mtl_flags.0x8000", "mtl_flags.linked");
    assert!(Table::parse(&bad).unwrap_err().contains("mtl_flags"));
}

/// `mtl_flags.` and `virtual.` factors read the material itself: a layer word
/// with one is refused when the table loads, not left to resolve to nothing.
#[test]
fn a_layer_word_has_no_material_only_factor() {
    for factor in ["mtl_flags.0x8000", "virtual.$TintPaletteDecal"] {
        let bad = include_str!("../data/LayerBlend_V2.json").replacen("\"layer.HeightScale\"", &format!("\"{factor}\""), 1);
        assert!(Table::parse(&bad).unwrap_err().contains("not of a layer"), "{factor}");
    }
}

/// A public parameter that the add-on controls after import (a control of
/// the character customizer, `MaterialValues::live_params`) stays an input
/// when the material's value is 0. Another parameter at 0 still folds.
#[test]
fn a_listed_parameter_stays_live_at_zero() {
    let table = Table::parse(DEMO).expect("the table parses");
    let mut m = material();
    m.params.insert("Freckles".to_owned(), vec![0.0]);
    m.params.insert("Tone".to_owned(), vec![0.0, 0.0, 0.0]);
    m.params.insert("Other".to_owned(), vec![0.0]);
    m.live_params = ["Freckles", "Tone"].map(str::to_owned).into();
    let b = TableBinding::new(&table, &m);
    assert!(!b.live("MAT.Freckles", None, Unpack::Float).unwrap().foldable);
    assert!(!b.live("MAT.Tone.y", None, Unpack::Float).unwrap().foldable);
    assert!(b.live("MAT.Other", None, Unpack::Float).unwrap().foldable);

    let mut g = Graph::new();
    let leaves = ["MAT.Freckles", "MAT.Tone.y", "MAT.Other"].map(|l| g.leaf(Kind::F, l));
    let sum = g.op(ScalarOp::Add, &leaves[..2]);
    let out = g.op(ScalarOp::Add, &[sum, leaves[2]]);
    let v = specialize(&g, &[out], &b).unwrap();
    let live: Vec<(&str, Option<f32>)> = v.live.iter().map(|(k, l)| (k.as_str(), l.value)).collect();
    assert_eq!(live, [("live:Freckles", Some(0.0)), ("live:Tone.y", Some(0.0))]);
    assert_eq!(v.folded.keys().map(String::as_str).collect::<Vec<_>>(), ["live:Other"]);
}
