//! Tests of what an empty texture slot reads (WOR-1109): the engine's
//! default texture of the slot ([`EmptySlot::Default`]) before the binding
//! table's assumed value, a default that is an image ([`EmptySlot::Image`]), and a slot that
//! the public engine rule does not cover. [`uniform_texel`] reads a file as
//! the shader samples it. The last test checks each file of the engine slot
//! and use tables in `Data.p4k` (found as the CLI finds it; skips when absent).

use starbreaker_p4k::MappedP4k;
use starbreaker_shadergraph::binding::{SLOT_DEFAULTS, Table, USAGE_DEFAULTS, USAGE_FALL_THROUGH, declaration_default};

use super::ShaderGraphs;
use super::missing_data::MissingCause;
use super::textures::{DefaultTexel, EmptySlot, NotOneValue, material_textures, uniform_texel};

/// Synthetic table: four material textures with empty slots.
const TABLE: &str = r#"{
  "family": "Demo", "gbuffer_entry": "DemoPS", "material_block": "MAT.", "stage_input_prefix": "in.",
  "view_prefixes": [], "layer_words": {}, "palette": {"entries_prefix": "PAL[", "words": {}},
  "instance_words": {}, "instance_floats": {}, "instance_textures": {}, "layer_textures": {},
  "material_textures": {
    "BlendMap": {"slot": "TexSlot12", "absent": {"channels": [0.0, 0.0, 0.0, 0.0], "assumed": "assumed: a test"}},
    "ColourMap": {"slot": "TexSlot1", "absent": {"channels": [1.0, 1.0, 1.0, 1.0], "assumed": "assumed: a test"}},
    "StencilMap": {"slot": "TexSlot7", "absent": {"channels": [0.5, 0.5, 0.5, 0.5], "assumed": "assumed: a test"}},
    "DetailMap": {"slot": "TexSlot13"}
  },
  "engine_textures": {}, "clamp_samplers": [], "lighting_models": {}
}"#;

#[test]
fn an_empty_slot_reads_the_engine_default_before_the_assumed_value() {
    let table = Table::parse(TABLE).unwrap();
    // Synthetic texel and file, not a copy of a game file.
    let texel = DefaultTexel { file: "Engine/Test/Default.dds".to_owned(), channels: [0.25, 0.5, 0.75, 1.0], size: (4, 2) };
    let mut slot = |name: &str| match name {
        "BlendMap" => EmptySlot::Default(texel.clone()),
        "ColourMap" => EmptySlot::Image("Engine/Test/Image.dds".to_owned()),
        _ => EmptySlot::Unknown(format!("no rule for {name}")),
    };
    let record = serde_json::json!({"texture_slots": [{"slot": "TexSlot13", "source_path": ""}]});
    let t = material_textures(&table, &record, &mut |_| unreachable!("no slot has a file"), &mut slot);
    // The default replaces the assumed value and proves the size.
    assert_eq!(t.constants["BlendMap"], [0.25, 0.5, 0.75, 1.0]);
    assert_eq!(t.sizes["BlendMap"], (4, 2));
    assert_eq!(t.defaults["BlendMap"], "Engine/Test/Default.dds");
    // A default that is not one value is bound as its image (WOR-1287), with
    // no assumed value in its place.
    assert!(!t.constants.contains_key("ColourMap") && !t.missing.contains_key("ColourMap"));
    assert_eq!(t.images["ColourMap"], "Engine/Test/Image.dds");
    // A slot with no engine rule keeps the assumed value, with no size.
    assert_eq!(t.constants["StencilMap"], [0.5; 4]);
    assert!(!t.sizes.contains_key("StencilMap") && !t.defaults.contains_key("StencilMap"));
    // With no assumed value either, it has no value and says why.
    assert_eq!(t.missing["DetailMap"], "the slot is empty, and no rule for DetailMap");
}

/// The size of an assumed value whose slot has no engine default is not
/// known: the refusal says that no source gives the slot's default, so it is
/// the missing data `engine_slot` (WOR-1118: Layer `$TexSlot3` height).
#[test]
fn the_size_of_an_assumed_value_with_no_engine_default_is_an_engine_slot() {
    let table = Table::parse(TABLE).unwrap();
    let why = "the public engine rule has no default for the engine slot $TexSlot7";
    let mut slot = |_: &str| EmptySlot::Unknown(why.to_owned());
    let t = material_textures(&table, &serde_json::json!({}), &mut |_| unreachable!("no slot has a file"), &mut slot);
    assert_eq!(t.constants["StencilMap"], [0.5; 4]);
    let reason = super::with_size_reason("not supported: input without a value: size(StencilMap).x".to_owned(), &t);
    assert!(reason.contains(why), "{reason}");
    assert_eq!(MissingCause::of(&reason), Some(MissingCause::EngineSlot), "{reason}");
    // A slot that declares no engine slot stays a refusal.
    let mut none = |_: &str| EmptySlot::Unknown("the shader declares no engine slot for it".to_owned());
    let t = material_textures(&table, &serde_json::json!({}), &mut |_| unreachable!("no slot has a file"), &mut none);
    let reason = super::with_size_reason("not supported: input without a value: size(StencilMap).x".to_owned(), &t);
    assert_eq!(MissingCause::of(&reason), None, "{reason}");
}

#[test]
fn a_uniform_texel_reads_as_the_shader_samples_it() {
    // A two-channel format: blue reads 0 and alpha 1, whatever the decoder made.
    let bc5 = [127u8, 127, 255, 255].repeat(16);
    assert_eq!(uniform_texel(&bc5, 2, false, false).unwrap(), [127.0 / 255.0, 127.0 / 255.0, 0.0, 1.0]);
    let one = [51u8, 0, 0, 255].repeat(4);
    assert_eq!(uniform_texel(&one, 1, false, false).unwrap(), [0.2, 0.0, 0.0, 1.0]);
    // An sRGB format reads linear colour; its alpha stays linear.
    let srgb = uniform_texel(&[255u8, 0, 188, 51].repeat(4), 4, true, false).unwrap();
    assert_eq!([srgb[0], srgb[1], srgb[3]], [1.0, 0.0, 0.2]);
    assert!((srgb[2] - 0.5029).abs() < 1e-3, "{srgb:?}");
    // A signed format: each of the 255 values comes back from the byte that
    // the decoder makes of it (`starbreaker_dds` BC5 with `is_snorm`).
    for k in -127i32..=127 {
        let value = k as f32 / 127.0;
        let byte = ((value * 0.5 + 0.5) * 255.0).round() as u8;
        let texel = uniform_texel(&[byte, byte, 0, 255].repeat(4), 2, false, true).unwrap();
        assert_eq!(texel, [value, value, 0.0, 1.0], "k = {k}");
    }
    let mut mixed = [10u8, 20, 30, 40].repeat(4);
    mixed[5] = 21;
    assert_eq!(uniform_texel(&mixed, 4, false, false).unwrap_err(), "its texels are not one value");
}

/// Each file of the engine slot table is in the game data. The report shows
/// what each reads as, or why it is not one value (the slot then refuses).
#[test]
fn each_engine_default_file_is_in_the_game_data() {
    let Ok(found) = starbreaker_common::discover::find_p4k() else {
        eprintln!("skipping: no Data.p4k installed");
        return;
    };
    let p4k = MappedP4k::open(found.path).expect("open p4k");
    let graphs = ShaderGraphs::open(&p4k, None).expect("the shader cache opens");
    for default in SLOT_DEFAULTS.iter().chain(USAGE_DEFAULTS).chain([&USAGE_FALL_THROUGH]) {
        let entry = p4k.entry_case_insensitive(&default.file.replace('/', "\\"));
        assert!(entry.is_some(), "${}: {} is not in the game data", default.slot, default.file);
        match graphs.shared.default_texel(&p4k, default.file) {
            Ok(t) => eprintln!("${}: {} {:?} {:?}", default.slot, t.file, t.size, t.channels),
            Err(why) => eprintln!("${}: {why:?}", default.slot),
        }
    }
    // Each default of the slot table is one value, as the binding tables use
    // it. A use default may be an image (the TexUsage switch gives EdgeWear
    // and Iridescence one, WOR-1287): the slot binds that image.
    for default in SLOT_DEFAULTS {
        let t = graphs.shared.default_texel(&p4k, default.file).unwrap_or_else(|e| panic!("${}: {e:?}", default.slot));
        assert!(t.channels.iter().all(|c| c.is_finite()), "${}", default.slot);
    }
    for default in USAGE_DEFAULTS.iter().chain([&USAGE_FALL_THROUGH]) {
        match graphs.shared.default_texel(&p4k, default.file) {
            Ok(t) => assert!(t.channels.iter().all(|c| c.is_finite()), "${}", default.slot),
            Err(NotOneValue::Image(_) | NotOneValue::CubeMap) => {}
            Err(NotOneValue::Refused(why)) => panic!("${}: {why}", default.slot),
        }
    }
    // The Env default is a cube map with one grey on all faces (WOR-2577).
    let env = graphs.shared.default_texel(&p4k, "Engine/EngineAssets/Textures/gray_cm.dds").unwrap();
    let grey = env.channels[0];
    assert!((grey - 0.0156).abs() < 1e-4 && env.channels == [grey, grey, grey, 1.0], "{:?}", env.channels);
    // The flat normal map reads 0 in its two signed channels.
    let flat = graphs.shared.default_texel(&p4k, "Engine/EngineAssets/Textures/White_ddn.dds").unwrap();
    assert_eq!((flat.channels, flat.size), ([0.0, 0.0, 0.0, 1.0], (4, 4)));
    // The Stencil default (WOR-1240) reads 0 in every channel: no stencil, no tint.
    let stencil = graphs.shared.default_texel(&p4k, "Engine/EngineAssets/Textures/BlackAlpha.dds").unwrap();
    assert_eq!(stencil.channels, [0.0; 4]);
    // The Height default (WOR-1242) reads about 0.5 in red: no displacement.
    let height = graphs.shared.default_texel(&p4k, "Engine/EngineAssets/Textures/flatHeight_displ.dds").unwrap();
    assert!((height.channels[0] - 0.506).abs() < 0.001, "{:?}", height.channels);
    // No table keeps an assumed value for a texture whose slot the engine
    // rule covers: the default replaces it (with the source's default flags).
    let source = graphs.shared.source(&p4k).expect("the shader cache opens");
    let mut stale = Vec::new();
    for table in &graphs.shared.tables {
        let decls = source.texture_slots(&table.family, &[]);
        for (name, _) in table.material_textures.iter().filter(|(_, r)| r.absent.is_some() && !r.attached) {
            let usage = decls.usages.get(name).map(String::as_str);
            let Some(slot) = decls.slots.get(name) else { continue };
            if let Some(default) = declaration_default(slot, usage) {
                stale.push(format!("{} {name} (${slot}, {usage:?}: {})", table.family, default.file));
            }
        }
    }
    assert!(stale.is_empty(), "assumed values that the engine default replaces: {stale:?}");
}

/// A material with no entry for a texture reads the default of the texture's
/// declared `TexUsage`, also in a named slot (WOR-3877, a capture of the
/// running game: `Illum` binds `White` to `$Diffuse` and `flatHeight_displ`
/// to both height slots). An entry whose file does not load is another case:
/// the colour slot then reads the failed-load image (WOR-4759).
#[test]
fn a_named_slot_with_no_entry_reads_the_default_of_its_use() {
    let Ok(found) = starbreaker_common::discover::find_p4k() else {
        eprintln!("skipping: no Data.p4k installed");
        return;
    };
    let p4k = MappedP4k::open(found.path).expect("open p4k");
    let graphs = ShaderGraphs::open(&p4k, None).expect("the shader cache opens");
    let source = graphs.shared.source(&p4k).expect("the shader cache opens");
    let table = graphs.shared.tables.iter().position(|t| t.family == "Illum").expect("the Illum table");
    let file = |entry: &str, name: &str| {
        let xml = format!(r#"<Material Shader="Illum" StringGenMask="%BLENDLAYER"><Textures>{entry}</Textures></Material>"#);
        let mtl = crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).expect("the synthetic material parses");
        match graphs.shared.empty_slots(&p4k, Some(source), table, &mtl.materials[0])(name) {
            EmptySlot::Default(texel) => texel.file.rsplit('/').next().unwrap().to_owned(),
            other => format!("{other:?}"),
        }
    };
    assert_eq!(file("", "diffuseMap"), "White.dds");
    assert_eq!(file("", "heightMapTexture"), "flatHeight_displ.dds");
    assert_eq!(file("", "normalMapTexture"), "White_ddn.dds");
    for path in ["", "synthetic/not_in_p4k.dds"] {
        let entry = format!(r#"<Texture Map="TexSlot1" File="{path}"/>"#);
        assert_eq!(file(&entry, "diffuseMap"), "ReplaceMeRelease.dds", "{path:?}");
    }
}

/// A synthetic 4x4 BC6H DDS (DX10 header), one face or a cube of six, with
/// the given block for each face. Not a copy of a game file.
fn bc6h_dds(faces: &[[u8; 16]]) -> Vec<u8> {
    let mut bytes = vec![0u8; 148];
    bytes[..4].copy_from_slice(b"DDS ");
    let put = |b: &mut Vec<u8>, o: usize, v: u32| b[o..o + 4].copy_from_slice(&v.to_le_bytes());
    for (o, v) in [(4, 124), (8, 0xA1007), (12, 4), (16, 4), (20, 16), (28, 1), (76, 32), (80, 4), (128, 95), (132, 3), (140, 1)] {
        put(&mut bytes, o, v);
    }
    bytes[84..88].copy_from_slice(b"DX10");
    if faces.len() == 6 {
        // The legacy cube capability with all six faces, and the DX10 cube flag.
        put(&mut bytes, 112, 0xFE00);
        put(&mut bytes, 136, 0x4);
    }
    bytes.extend(faces.iter().flatten());
    bytes
}

/// A BC6H block of the one-region 10-bit mode (mode bits `00011`): both
/// endpoints are `grey` in each channel, so its 16 texels are one value.
fn bc6h_block(grey: u128) -> [u8; 16] {
    let endpoints = (0..6).fold(0u128, |bits, k| bits | grey << (5 + 10 * k));
    (0b00011 | endpoints).to_le_bytes()
}

/// A default cube map (the `Env` default `gray_cm`) reads as one constant
/// only when each face has the same one value: then the direction does not
/// change the read (WOR-2577). A cube whose faces differ has no 2-D image
/// that stands for it, and a file that does not read says why (WOR-1287).
#[test]
fn a_default_cube_map_is_a_constant_only_when_all_its_faces_are_one_value() {
    let grey = bc6h_block(300);
    let mut last_face = [grey; 6];
    last_face[5] = bc6h_block(400);
    let (cube, mixed, flat) = (bc6h_dds(&[grey; 6]), bc6h_dds(&last_face), bc6h_dds(&[grey]));
    let files: [(&str, &[u8]); 5] = [
        (r"Engine\ShaderCache_Vulkan.pak", b"not a shader cache"),
        (r"Engine\ShaderCache_EXT.pak", b"not a shader cache"),
        (r"Engine\Test\cube_cm.dds", &cube),
        (r"Engine\Test\mixed_cm.dds", &mixed),
        (r"Engine\Test\flat.dds", &flat),
    ];
    let dir = std::env::temp_dir().join(format!("sb-shader-graph-cube-default-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Data.p4k"), super::tests::stored_zip(&files)).unwrap();
    let p4k = MappedP4k::open(dir.join("Data.p4k")).unwrap();
    let graphs = ShaderGraphs::for_export(&p4k, None, 0).unwrap();
    let texel = graphs.shared.default_texel(&p4k, "Engine/Test/cube_cm.dds").expect("one value on all faces");
    let [r, g, b, a] = texel.channels;
    assert!(r > 0.0 && r == g && g == b, "{:?}", texel.channels);
    assert_eq!((a, texel.size), (1.0, (4, 4)), "the format has no alpha, so it reads 1");
    assert_eq!(graphs.shared.default_texel(&p4k, "Engine/Test/mixed_cm.dds"), Err(NotOneValue::CubeMap));
    assert!(matches!(graphs.shared.default_texel(&p4k, "Engine/Test/flat.dds"), Err(NotOneValue::Image(_))));
    assert!(matches!(graphs.shared.default_texel(&p4k, "Engine/Test/none.dds"), Err(NotOneValue::Refused(_))));
    std::fs::remove_dir_all(dir).ok();
}
