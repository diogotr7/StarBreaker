//! Tests of the shader graph export on synthetic material files and
//! synthetic cache entries. Nothing here comes from the game.

use std::collections::{BTreeMap, BTreeSet};

use starbreaker_shadercache::{Masks, Permutation, Stage};

use super::select::{
    VertexFlags, best_permutation, cache_key_flags, engine_flags, material_mask, missing_flags, no_entry_reason,
    of_pass, same_runtime_flags, tested_flags, twin_flags,
};
use super::values::{ParamDefaults, material_values, numbers, with_parameter};
use crate::mtl::{MtlFile, parse_mtl};

pub(super) fn mtl(xml: &str) -> MtlFile {
    parse_mtl(&crate::test_xml::encode(xml)).expect("the synthetic material file parses")
}

const LAYER: &str = r#"<Material Name="paint_a" Shader="Layer" StringGenMask="%DETAIL" Diffuse="0.5,0.25,1" Specular="0.04,0.04,0.04" Shininess="128">
  <PublicParams LayerTiling="4" DetailBump="0.5"/>
</Material>"#;

pub(super) const HULL: &str = r#"<Material Name="hull" Shader="HardSurface" StringGenMask="%WEAR_LAYER%VERTCOLORS">
  <PublicParams WearBlendBase="0.25" Offset="1,2,3,4" Label="not a number"/>
  <MatLayers>
    <Layer Name="Primary" Path="layers/paint_a.mtl" TintColor="1,0.5,0.25" PaletteTint="2" GlossMult="0.5" UVTiling="2"/>
  </MatLayers>
</Material>"#;

/// Defaults by family, as the decoded shader source would give them.
struct Defaults;

impl ParamDefaults for Defaults {
    fn defaults(&self, family: &str, flags: &BTreeSet<String>) -> BTreeMap<String, Vec<f32>> {
        match family {
            "HardSurface" => BTreeMap::from([
                ("WearBlendBase".to_owned(), vec![0.0]),
                ("MacroTiling".to_owned(), vec![1.0]),
                // A default that the material's flags select.
                ("WearScale".to_owned(), vec![if flags.contains("WEAR_LAYER") { 2.0 } else { 9.0 }]),
            ]),
            "Layer" => BTreeMap::from([
                ("LayerTiling".to_owned(), vec![1.0]),
                ("DetailTiling".to_owned(), vec![if flags.contains("DETAIL") { 8.0 } else { 1.0 }]),
            ]),
            _ => BTreeMap::new(),
        }
    }
}

pub(super) fn hull() -> crate::mtl::SubMaterial {
    let layer = mtl(LAYER);
    let mut hull = mtl(HULL);
    let mut sub = hull.materials.remove(0);
    sub.layers[0].resolved_material = Some(layer.materials[0].resolved_layer_material());
    sub
}

#[test]
fn numbers_are_read_from_the_text_of_an_attribute() {
    assert_eq!(numbers("0.25"), Some(vec![0.25]));
    assert_eq!(numbers("1, 0.5,0"), Some(vec![1.0, 0.5, 0.0]));
    assert_eq!(numbers("metal_dense"), None);
    assert_eq!(numbers(""), None);
    assert_eq!(numbers("1,,2"), None);
}

#[test]
fn public_parameters_take_the_material_value_then_the_shader_default() {
    let v = material_values(&hull(), &Defaults, true);
    assert_eq!(v.params["WearBlendBase"], [0.25]);
    assert_eq!(v.params["MacroTiling"], [1.0]);
    assert_eq!(v.params["WearScale"], [2.0]);
    assert_eq!(v.params["Offset"], [1.0, 2.0, 3.0, 4.0]);
    assert!(v.params["Label"].is_empty());
    assert!(v.has_palette);
}

#[test]
fn a_layer_gives_its_own_attributes_and_those_of_its_material() {
    let v = material_values(&hull(), &Defaults, false);
    let primary = &v.layers["Primary"].sources;
    assert_eq!(primary["layer.TintColor"], [1.0, 0.5, 0.25]);
    assert_eq!(primary["layer.PaletteTint"], [2.0]);
    assert_eq!(primary["layer.GlossMult"], [0.5]);
    assert_eq!(primary["material.Diffuse"], [0.5, 0.25, 1.0]);
    assert_eq!(primary["material.Shininess"], [128.0]);
    // From the layer's material file, then from the default of its shader
    // with the flags of that file.
    assert_eq!(primary["param.LayerTiling"], [4.0]);
    assert_eq!(primary["param.DetailTiling"], [8.0]);
    assert_eq!(primary["param.DetailBump"], [0.5]);
    // An attribute that the layer entry does not have is not invented.
    assert!(!primary.contains_key("layer.WearTint"));
    assert!(!v.has_palette);
}

#[test]
fn a_layer_with_no_material_file_gives_only_its_own_attributes() {
    let mut sub = hull();
    sub.layers[0].resolved_material = None;
    let v = material_values(&sub, &Defaults, false);
    let primary = &v.layers["Primary"].sources;
    assert!(primary.contains_key("layer.UVTiling"));
    assert!(!primary.keys().any(|k| k.starts_with("material.") || k.starts_with("param.")));
}

/// A layer value with no value says why: no layer, a layer with no file, a
/// file that the game data does not have, a file that is not read, or a
/// layer material without the value (WOR-951).
#[test]
fn a_layer_with_no_value_has_the_reason() {
    use super::values::layer_reason;
    let mut sub = hull();
    let all = |_: &str| true;
    assert_eq!(layer_reason(&sub, "Wear", &all, &[], None), "the material has no layer Wear");
    assert_eq!(layer_reason(&sub, "Primary", &all, &[], None), "the layer material layers/paint_a.mtl has no value for it");
    // WOR-1114: the layer file's shader does not have the parameters that the
    // word of the layer reads (a layer file of another shader family).
    assert_eq!(
        layer_reason(&sub, "Primary", &all, &["TintMode".to_owned(), "ShadingModel".to_owned()], None),
        "the shader Layer of the layer material layers/paint_a.mtl has no parameter TintMode, ShadingModel"
    );
    // WOR-2703: the word reads the average of a texture of the layer
    // material, and the game data does not have that file.
    assert_eq!(
        layer_reason(&sub, "Primary", &all, &[], Some("textures/x_spec.tif")),
        "the layer texture textures/x_spec.tif of the layer material layers/paint_a.mtl is not in the game data"
    );
    sub.layers[0].resolved_material = None;
    assert_eq!(layer_reason(&sub, "Primary", &|_| false, &[], None), "the layer file layers/paint_a.mtl is not in the game data");
    assert_eq!(layer_reason(&sub, "Primary", &all, &[], None), "the layer file layers/paint_a.mtl is not read");
    sub.layers[0].path.clear();
    assert_eq!(layer_reason(&sub, "Primary", &all, &[], None), "the layer Primary has no file");
}

/// The tiling of a texture slot is a value of the material: the engine puts
/// the tiling of the detail slot into `DetailTiling` (`PM_DetailTiling`).
/// A slot with no `TexMod`, or a `TexMod` with no tiling, has the engine's
/// tiling 1. A slot with no texture has no tiling.
#[test]
fn each_texture_slot_gives_its_tiling() {
    let skin = mtl(r#"<Material Name="skin" Shader="HumanSkin_V2" Shininess="200">
  <Textures>
    <Texture Map="TexSlot1" File="a_diff.tif"/>
    <Texture Map="TexSlot6" File="detail.tif"><TexMod TexMod_RotateType="0" TileU="30" TileV="20"/></Texture>
    <Texture Map="TexSlot7" File="mask.tif"><TexMod TexMod_RotateType="0" TileV="2"/></Texture>
  </Textures>
</Material>"#);
    let v = material_values(&skin.materials[0], &Defaults, false);
    assert_eq!(v.attributes["Shininess"], [200.0]);
    assert_eq!(v.attributes["TexSlot6.Tiling"], [30.0, 20.0]);
    assert_eq!(v.attributes["TexSlot7.Tiling"], [1.0, 2.0]);
    assert_eq!(v.attributes["TexSlot1.Tiling"], [1.0, 1.0]);
    assert!(!v.attributes.contains_key("TexSlot2.Tiling"));
}

/// The engine's per-instance glow factor (`GetPerInstanceGlowFactor`,
/// WOR-1463): 0 without the linked-glow flag `MtlFlags` 0x8000, 1 with it
/// and no `TexSlot1` texture, 2 with both.
#[test]
fn the_glow_factor_is_0_1_or_2_from_the_linked_glow_flag_and_texslot1() {
    let factor = |xml: &str| material_values(&mtl(xml).materials[0], &Defaults, false).attributes["$GlowFactor"].clone();
    assert_eq!(factor(r#"<Material Name="a" Shader="Illum" MtlFlags="524416"><Textures><Texture Map="TexSlot1" File="d.tif"/></Textures></Material>"#), [0.0]);
    assert_eq!(factor(r#"<Material Name="b" Shader="Illum" MtlFlags="557184"/>"#), [1.0]);
    assert_eq!(factor(r#"<Material Name="c" Shader="Illum" MtlFlags="0x8000"><Textures><Texture Map="TexSlot2" File="n.tif"/></Textures></Material>"#), [1.0]);
    assert_eq!(factor(r#"<Material Name="d" Shader="Illum" MtlFlags="557184"><Textures><Texture Map="TexSlot1" File="d.tif"/></Textures></Material>"#), [2.0]);
}

/// A material with no `TexMod` has the identity as the texture coordinate
/// matrix of its slots (`MatDecalOverlayTCMatrix`). An animated `TexMod` on this
/// slot has no static matrix. Other slots retain their own values.
#[test]
fn a_material_with_no_texmod_has_the_identity_texture_matrix() {
    let plain = mtl(r#"<Material Name="glass" Shader="GlassPBR">
  <Textures><Texture Map="TexSlot9" File="a_diff.tif"/></Textures>
</Material>"#);
    let v = material_values(&plain.materials[0], &Defaults, false);
    let identity: Vec<f32> = (0..16).map(|i| if i % 5 == 0 { 1.0 } else { 0.0 }).collect();
    assert_eq!(v.attributes["TexSlot9.TexCoordMatrix"], identity);

    let moving = mtl(r#"<Material Name="glass" Shader="GlassPBR">
  <Textures><Texture Map="TexSlot9" File="a_diff.tif"><TexMod TexMod_UOscillatorType="3" TexMod_UOscillatorRate="2" TexMod_UOscillatorAmplitude="0.5"/></Texture></Textures>
</Material>"#);
    let v = material_values(&moving.materials[0], &Defaults, false);
    assert!(!v.attributes.contains_key("TexSlot9.TexCoordMatrix"));
    assert!(v.unavailable["TexSlot9.TexCoordMatrix"].contains("moves by a random offset"), "{:?}", v.unavailable);
}

fn perm(entry: &str, gl: u64, rt: Option<u64>, mdv: Option<u64>) -> Permutation {
    Permutation {
        path: format!("Demo@{entry}({gl:x})({rt:?})({mdv:?})"),
        shader: "Demo".to_owned(),
        entry: entry.to_owned(),
        stage: Stage::Pixel,
        api: "Vulkan".to_owned(),
        masks: Masks { gl: Some(gl), rt, mdv },
    }
}

#[test]
fn the_shader_with_the_nearest_flags_and_no_runtime_flag_is_chosen() {
    let perms = [
        perm("DemoZPassPS", 0b0111, Some(0), None),
        perm("DemoZPassPS", 0b0101, Some(4), None),
        perm("DemoZPassPS", 0b0101, Some(0), Some(2)),
        perm("DemoZPassPS", 0b0101, Some(0), None),
        perm("DemoZPassPS", 0b0001, Some(0), None),
        // Another pass with exactly the wanted flags.
        perm("DemoShadowPS", 0b0101, Some(0), None),
    ];
    let best = best_permutation(perms.iter(), "Demo", "DemoZPassPS", 0b0101, 0).unwrap();
    assert_eq!(best.path, perms[3].path);
    // No exact fit: fewest missing flags first, then fewest extra.
    let best = best_permutation(perms.iter(), "Demo", "DemoZPassPS", 0b1101, 0).unwrap();
    assert_eq!(best.path, perms[3].path);
    assert!(best_permutation(perms.iter(), "Demo", "DemoForwardPS", 1, 0).is_none());
    assert!(best_permutation(perms.iter(), "Other", "DemoZPassPS", 1, 0).is_none());
}

#[test]
fn the_pixel_shader_key_has_only_the_flags_that_a_pixel_shader_of_the_family_has() {
    // HologramCIG: %EQUALIZER (0b0100) is in the keys of a vertex shader
    // only. The pixel shader key does not have it.
    let mut vertex = perm("DemoVS", 0b0100, Some(0), None);
    vertex.stage = Stage::Vertex;
    let perms = [
        perm("DemoForwardPS", 0b0000, Some(0), None),
        perm("DemoForwardPS", 0b0001, Some(0), None),
        perm("DemoForwardPS", 0b1010, Some(0), None),
        // A flag of another pass (HairPBR %HAIR_CAP in HairPS only).
        perm("DemoZPassPS", 0b10000, Some(0), None),
        vertex,
    ];
    assert_eq!(cache_key_flags(perms.iter(), "Demo", None, 0b0100), 0);
    assert_eq!(cache_key_flags(perms.iter(), "Demo", None, 0b0101), 0b0001);
    // A flag that a key has stays, also with no exact key.
    assert_eq!(cache_key_flags(perms.iter(), "Demo", None, 0b0011), 0b0011);
    // A flag of another pixel entry stays, so the material is refused with
    // the passes that have its flags (`no_entry_reason`).
    assert_eq!(cache_key_flags(perms.iter(), "Demo", None, 0b10001), 0b10001);
    assert_eq!(cache_key_flags(perms.iter(), "Other", None, 0b0101), 0);
    // The flag by which the table picks the pass of an entry that no cached
    // shader of the entry has: the technique uses it, so the key does not
    // (ScopePBR `%MASK` picks `ScopePBRMaskPS`, which tests no flag).
    assert_eq!(cache_key_flags(perms.iter(), "Demo", Some(("DemoForwardPS", 0b10000)), 0b10001), 0b0001);
    // Each other flag of another entry stays (UIPlane `%RTT_COMPOSITE`).
    assert_eq!(cache_key_flags(perms.iter(), "Demo", Some(("DemoForwardPS", 0)), 0b10001), 0b10001);
    // A selecting flag that the entry has stays (HairPBR `%HAIR_CAP`).
    assert_eq!(cache_key_flags(perms.iter(), "Demo", Some(("DemoZPassPS", 0b10000)), 0b10001), 0b10001);
}

#[test]
fn a_flag_that_no_shader_of_the_family_has_is_not_tested_by_the_shader() {
    let mut other = perm("OtherZPassPS", 0b1000, Some(0), None);
    other.shader = "Other".to_owned();
    let perms = [
        perm("DemoZPassPS", 0b0101, Some(0), None),
        perm("DemoZPassPS", 0b0001, Some(0), None),
        // Another entry point of the same shader file.
        perm("DemoPS", 0b0010, Some(0), None),
        other,
    ];
    assert_eq!(tested_flags(perms.iter(), "Demo"), 0b0111);
    assert_eq!(tested_flags(perms.iter(), "None"), 0);
}

#[test]
fn the_shader_with_the_nearest_runtime_flags_is_chosen_after_the_generation_flags() {
    let perms = [
        perm("DemoZPassPS", 0b0101, Some(0), None),
        perm("DemoZPassPS", 0b0101, Some(0b0110), None),
        perm("DemoZPassPS", 0b0101, Some(0b1110), None),
        perm("DemoZPassPS", 0b0101, Some(0b0010), None),
        // All the wanted runtime flags, but not the generation flags.
        perm("DemoZPassPS", 0b0001, Some(0b0110), None),
    ];
    let best = |want_rt| best_permutation(perms.iter(), "Demo", "DemoZPassPS", 0b0101, want_rt).unwrap().path.clone();
    assert_eq!(best(0b0110), perms[1].path);
    assert_eq!(best(0), perms[0].path);
    // No exact fit: fewest wanted flags missing first, then fewest that are not wanted.
    assert_eq!(best(0b0111), perms[1].path);
    assert_eq!(best(0b1010), perms[2].path);
    // The generation flags come first.
    let best = best_permutation(perms.iter(), "Demo", "DemoZPassPS", 0b0001, 0).unwrap();
    assert_eq!(best.path, perms[4].path);
}

/// Some flags take the Z pass out of the technique: the game draws such a
/// material only in its forward pass. The reason names the pixel shaders that
/// the cache has with the flags of the material.
#[test]
fn a_material_with_no_surface_pass_shader_names_the_passes_that_have_its_flags() {
    let perms = [
        perm("DemoZPassPS", 0b0001, Some(0), None),
        perm("DemoPS", 0b0101, Some(0), None),
        perm("DemoPS", 0b0101, Some(2), None),
        perm("DemoShadowPS", 0b0011, Some(0), None),
    ];
    let names = |mask: u64| (0..4).filter(|b| mask & (1 << b) != 0).map(|b| format!("%F{b}")).collect();
    assert_eq!(
        no_entry_reason(perms.iter(), "Demo", "DemoZPassPS", 0b0101, 0, names),
        "the shader cache has no DemoZPassPS with the flags of the material \
         (with these flags the cache has only: DemoPS)"
    );
    // No pixel shader has the flags: the reason names how the nearest
    // DemoZPassPS differs. Flag 3 is not in the cache key of the family.
    assert_eq!(
        no_entry_reason(perms.iter(), "Demo", "DemoZPassPS", 0b1010, 0, names),
        "the shader cache has no DemoZPassPS with the flags of the material \
         (the nearest lacks %F1; it adds %F0)"
    );
}

#[test]
fn a_mask_gives_the_names_of_its_flags_in_bit_order() {
    let flags = starbreaker_shadercache::GenMask::parse(
        "Property\n{\n  Name = %B\n  Mask = 0x4\n}\nProperty\n{\n  Name = %A\n  Mask = 0x1\n}\n",
    );
    assert_eq!(flags.names(0b1101), ["%A", "%B", "0x8"]);
}

#[test]
fn the_wanted_runtime_flags_that_the_chosen_shader_does_not_have_are_named() {
    let flags = starbreaker_shadercache::GenMask::parse(
        "Property\n{\n  Name = %_RT_GLOW\n  Mask = 0x2\n}\nProperty\n{\n  Name = %_RT_CUT\n  Mask = 0x4\n}\n",
    );
    let want = ["%_RT_GLOW".to_owned(), "%_RT_CUT".to_owned()];
    assert_eq!(missing_flags(&flags, &want, 0b0110), Vec::<String>::new());
    assert_eq!(missing_flags(&flags, &want, 0b0100), ["%_RT_GLOW"]);
    assert_eq!(missing_flags(&flags, &want, 0b1001), ["%_RT_GLOW", "%_RT_CUT"]);
    assert_eq!(missing_flags(&flags, &[], 0), Vec::<String>::new());
}

#[test]
fn a_vertex_shader_feeds_a_pixel_shader_with_the_same_value_of_each_flag_that_both_know() {
    // Flags: 1 and 2 are known to both, 4 only to the pixel shaders, 8 only to the vertex entry point.
    let (vertex_known, pixel_known) = (0b1011, 0b0111);
    let same = |vertex, pixel| same_runtime_flags(vertex, vertex_known, pixel, pixel_known);
    assert!(same(0b0001, 0b0001));
    assert!(!same(0b0001, 0b0011));
    assert!(!same(0b0011, 0b0001));
    // A flag that only one of them knows does not count.
    assert!(same(0b0001, 0b0101));
    assert!(same(0b1001, 0b0001));
    // A flag that another entry point of the family knows, but not this one.
    assert!(same_runtime_flags(0b0001, 0b0001, 0b0011, 0b0011));
}

#[test]
fn a_twin_pixel_shader_has_the_same_program_under_other_runtime_flags() {
    // Pixel shaders by (generation flags, runtime flags) with a program
    // number. Runtime flags 1 and 2 (two skinning paths) give one program;
    // runtime flag 4 (emission) changes it.
    let programs: BTreeMap<(u64, u64), u32> =
        [((0, 1), 10), ((0, 2), 10), ((0, 4), 11), ((8, 1), 20), ((8, 4), 21), ((16, 1), 30), ((16, 2), 31)].into();
    let twins = |key: u64, rt: u64| {
        let own = programs[&(key, rt)];
        twin_flags(&programs, key, rt, |p| Ok(*p == own), |a, b| Ok(a == b)).unwrap()
    };
    // The cache has both: the same program.
    assert_eq!(twins(0, 1), [2]);
    // Key 8 has no shader of runtime flags 2: key 0 has both and the same
    // program, but key 16 has both and two programs, so 2 is no twin.
    assert_eq!(twins(8, 1), Vec::<u64>::new());
    // Without key 16 the one witness, key 0, makes 2 a twin of key 8.
    let witness: BTreeMap<(u64, u64), u32> = programs.iter().filter(|((gl, _), _)| *gl != 16).map(|(k, v)| (*k, *v)).collect();
    let own = witness[&(8, 1)];
    assert_eq!(twin_flags(&witness, 8, 1, |p| Ok(*p == own), |a, b| Ok(a == b)).unwrap(), [2]);
    // Emission is a program of its own: never a twin.
    assert!(!twins(0, 1).contains(&4));
}

#[test]
fn a_vertex_shader_feeds_a_pixel_shader_compiled_from_the_same_material_flags() {
    // Generation flag 1 is tested by the vertex entry point, 2 only by the
    // pixel shader. Runtime flag 0x10 (an alpha test) is tested by the vertex
    // shader only for generation flag 1, as a source that reads it inside
    // `#if` of that flag.
    let vertex = |gl, rt| {
        let mut p = perm("DemoZPassVS", gl, Some(rt), None);
        p.stage = Stage::Vertex;
        p
    };
    let shaders = [vertex(0, 0), vertex(1, 0), vertex(1, 0x10)];
    let flags = VertexFlags::new(shaders.iter());
    let (pixel_known, alpha) = (0x10, 0x10);
    let feeds = |p: &Permutation, gl, rt| flags.feeds(p, gl, rt, pixel_known);
    // A material with flag 2 and an alpha test: only the vertex shader with
    // no flag feeds it. It does not test the alpha test.
    assert!(feeds(&shaders[0], 0b10, alpha));
    assert!(!feeds(&shaders[1], 0b10, alpha));
    assert!(!feeds(&shaders[2], 0b10, alpha));
    // A material with flag 1: the vertex shader with its value of the alpha test.
    assert!(!feeds(&shaders[0], 0b01, alpha));
    assert!(!feeds(&shaders[1], 0b01, alpha));
    assert!(feeds(&shaders[2], 0b01, alpha));
    assert!(feeds(&shaders[1], 0b01, 0));
}

#[test]
fn a_runtime_flag_that_no_pixel_shader_of_the_entry_names_does_not_stop_the_only_vertex_shader() {
    // WOR-1112. Runtime flag 0x40 (an alpha blend) is named by a pixel shader
    // of another entry point of the family, and by no pixel shader of this
    // one. The cache has the vertex shader of these flags only with it set.
    let mut vertex = perm("DemoVS", 0b1, Some(0x40), None);
    vertex.stage = Stage::Vertex;
    let flags = VertexFlags::new(std::iter::once(&vertex));
    let (family_known, entry_known) = (0x40 | 0x01, 0x01);
    // Against the flags of the family the pixel shader (0x40 not set) has no vertex shader.
    assert!(!flags.feeds(&vertex, 0b1, 0, family_known));
    // `feeding` retries with the flags of the entry point: the one the game drew.
    assert!(flags.feeds(&vertex, 0b1, 0, entry_known));
}

#[test]
fn a_vertex_shader_feeds_a_material_with_a_flag_that_it_tests_only_under_another_flag() {
    // The vertex source tests flag 2 only inside `#if` of flag 1 (as the
    // Organic vertex shader tests its height blend only for displacement).
    // So no vertex shader has flag 2 without flag 1, and a material with
    // flags 2 and 4 has the vertex shader of flag 4 only.
    let vertex = |gl| {
        let mut p = perm("DemoZPassVS", gl, Some(0), None);
        p.stage = Stage::Vertex;
        p
    };
    let shaders = [vertex(0), vertex(0b100), vertex(0b011), vertex(0b111)];
    let flags = VertexFlags::new(shaders.iter());
    let feeds = |p: &Permutation, gl| flags.feeds(p, gl, 0, 0);
    assert!(feeds(&shaders[1], 0b110));
    assert!(!feeds(&shaders[0], 0b110));
    assert!(!feeds(&shaders[2], 0b110));
    // With flag 1 the vertex shader has flag 2 too.
    assert!(feeds(&shaders[3], 0b111));
    assert!(!feeds(&shaders[1], 0b111));
    assert!(feeds(&shaders[2], 0b011));
}

#[test]
fn only_a_pixel_shader_with_the_tessellation_flag_has_a_domain_shader() {
    // Runtime flag 0x10 is the tessellation: each domain shader has it, and
    // the pixel shaders of the family have it or not.
    let tessellation = 0x10;
    let domain = |gl| {
        let mut p = perm("DemoDS", gl, Some(tessellation), None);
        p.stage = Stage::Domain;
        p
    };
    let shaders = [domain(0), domain(0b1)];
    let flags = VertexFlags::new(shaders.iter());
    let pixel_known = tessellation;
    assert!(flags.feeds(&shaders[1], 0b1, tessellation, pixel_known));
    assert!(!flags.feeds(&shaders[1], 0b1, 0, pixel_known));
    assert!(!flags.feeds(&shaders[0], 0b1, tessellation, pixel_known));
}

#[test]
fn a_family_with_no_flag_file_and_no_flag_in_its_cache_has_the_empty_mask() {
    let flags = ["%DETAIL_MAPPING".to_owned(), "%VERTCOLORS".to_owned()];
    // No shader of the family has a generation flag: the source tests none,
    // so the flags of the material change nothing.
    assert_eq!(material_mask(None, 0, &flags, &BTreeMap::new(), "Demo"), Ok((0, Vec::new(), None)));
    // The cache has flags but the game has no flag file: the bits are not known.
    assert_eq!(material_mask(None, 0b10, &flags, &BTreeMap::new(), "Demo"), Err("no flag file for the family Demo".to_owned()));
    let file = starbreaker_shadercache::GenMask::parse("Property\n{\n  Name = %VERTCOLORS\n  Mask = 0x2\n}\n");
    assert_eq!(material_mask(Some(&file), 0b10, &flags, &BTreeMap::new(), "Demo"), Ok((0b10, vec!["%DETAIL_MAPPING".to_owned()], None)));
    // A flag that no cached shader has is not tested.
    assert_eq!(material_mask(Some(&file), 0b01, &flags, &BTreeMap::new(), "Demo"), Ok((0, vec!["%DETAIL_MAPPING".to_owned()], None)));
}

#[test]
fn a_flag_that_the_source_defines_with_no_bit_takes_the_bits_of_its_conditions() {
    // Synthetic flags, as ScopePBR: the source defines %DEFINED under
    // `#if !%GATE`, and the flag file has a bit for %GATE only.
    let file = starbreaker_shadercache::GenMask::parse(
        "Property\n{\n  Name = %GATE\n  Mask = 0x1\n}\nProperty\n{\n  Name = %OWN\n  Mask = 0x4\n}\n",
    );
    let carried = BTreeMap::from([
        ("DEFINED".to_owned(), BTreeSet::from(["GATE".to_owned()])),
        ("BARE".to_owned(), BTreeSet::new()),
        ("OWN".to_owned(), BTreeSet::from(["GATE".to_owned()])),
    ]);
    let flags = ["DEFINED".to_owned()];
    assert_eq!(material_mask(Some(&file), 0b101, &flags, &carried, "Demo"), Ok((0b1, Vec::new(), None)));
    // A definition outside any `#if` carries no bit (HardSurface); with no
    // unnamed tested bit it needs none (WOR-2439).
    let flags = ["BARE".to_owned()];
    assert_eq!(material_mask(Some(&file), 0b101, &flags, &carried, "Demo"), Ok((0, Vec::new(), None)));
    // A defined flag with its own bit keeps it (HairPBR %CARD_ID_MAP).
    let flags = ["OWN".to_owned()];
    assert_eq!(material_mask(Some(&file), 0b101, &flags, &carried, "Demo"), Ok((0b100, Vec::new(), None)));
}

#[test]
fn the_one_always_defined_flag_with_no_bit_takes_the_one_bit_that_the_file_does_not_name() {
    // Synthetic, as JumpPointTunnel (WOR-1135): the source defines %BARE
    // outside any `#if`, the flag file has no bit for it, and the cached
    // shaders test one bit (0b10) that no flag of the file has.
    let file = starbreaker_shadercache::GenMask::parse("Property\n{\n  Name = %GATE\n  Mask = 0x1\n}\n");
    let carried = BTreeMap::from([("BARE".to_owned(), BTreeSet::new())]);
    let flags = ["BARE".to_owned()];
    assert_eq!(material_mask(Some(&file), 0b11, &flags, &carried, "Demo"), Ok((0b10, Vec::new(), Some(("BARE".to_owned(), 0b10)))));
    // Two bits that the file does not name: which one is not known.
    assert_eq!(material_mask(Some(&file), 0b111, &flags, &carried, "Demo"), Ok((0, flags.to_vec(), None)));
    // Two such flags for one bit: not known either.
    let carried = BTreeMap::from([("BARE".to_owned(), BTreeSet::new()), ("ALSO".to_owned(), BTreeSet::new())]);
    let flags = ["BARE".to_owned(), "ALSO".to_owned()];
    assert_eq!(material_mask(Some(&file), 0b11, &flags, &carried, "Demo"), Ok((0, flags.to_vec(), None)));
}

#[test]
fn an_always_defined_flag_with_no_bit_and_no_unnamed_tested_bit_is_not_dropped() {
    // Synthetic, as LayerBlend_V2 (WOR-2439): the source has
    // `#ifndef %SELF` `#define %SELF`, so the only condition of %SELF is
    // %SELF itself. The flag is on in every shader of the family and the
    // shaders test no bit that the file does not name: it needs no bit.
    let file = starbreaker_shadercache::GenMask::parse("Property\n{\n  Name = %GATE\n  Mask = 0x1\n}\n");
    let carried = BTreeMap::from([
        ("SELF".to_owned(), BTreeSet::from(["SELF".to_owned()])),
        ("BARE".to_owned(), BTreeSet::new()),
    ]);
    for flag in ["%SELF", "BARE"] {
        let flags = [flag.to_owned()];
        assert_eq!(material_mask(Some(&file), 0b1, &flags, &carried, "Demo"), Ok((0, Vec::new(), None)), "{flag}");
    }
    // A self-guarded definition is always on too: with one unnamed tested
    // bit it takes that bit, as a definition outside any `#if`.
    let flags = ["%SELF".to_owned()];
    assert_eq!(material_mask(Some(&file), 0b11, &flags, &carried, "Demo"), Ok((0b10, Vec::new(), Some(("%SELF".to_owned(), 0b10)))));
    // A flag that the source does not define (a renamed flag of a new game
    // build) is still dropped, so the export log shows it.
    let flags = ["%RENAMED".to_owned()];
    assert_eq!(material_mask(Some(&file), 0b1, &flags, &carried, "Demo"), Ok((0, flags.to_vec(), None)));
}

#[test]
fn only_the_vertex_entry_of_the_pass_feeds_its_pixel_shader() {
    let vertex = |entry: &str| {
        let mut p = perm(entry, 0, Some(0), None);
        p.stage = Stage::Vertex;
        p
    };
    // The game pairs the entries in a technique: ZPassVS with ZPassPS. The
    // vertex shader of the forward pass has the same flags and can have the
    // same outputs.
    assert!(of_pass(&vertex("ZPassVS"), Some("ZPassVS")));
    assert!(!of_pass(&vertex("MonitorVS"), Some("ZPassVS")));
    // A table that names no vertex entry: each entry of the family.
    assert!(of_pass(&vertex("MonitorVS"), None));
}

// ---- textures ----------------------------------------------------------------

use starbreaker_shadergraph::binding::Table;
use starbreaker_shadergraph::reads::Channel;
use starbreaker_shadergraph::{Encoding, InputClass};

use super::textures::{DdsInfo, NoFormat, PALETTE_DECAL_TEXTURE, textures_no_slot, volume_atlas};

const TEXTURE_TABLE: &str = r#"{
  "family": "Demo", "gbuffer_entry": "DemoPS", "material_block": "MAT.", "stage_input_prefix": "in.",
  "view_prefixes": [], "layer_words": {}, "palette": {"entries_prefix": "PAL[", "words": {}},
  "instance_words": {}, "instance_floats": {}, "instance_textures": {},
  "layer_textures": {
    "Colour": {"slot": "TexSlot1"},
    "Normal": {"slot": "TexSlot2"},
    "Gloss": {"slot": "TexSlot2", "attached": true},
    "Mask": {"slot": "TexSlot8", "absent": {"channels": [1.0, 1.0, 1.0, 1.0], "assumed": "assumed: a test"}},
    "Sheen": {"slot": "TexSlot2", "attached": true, "absent": {"channels": [0.5, 0.5, 0.5, 0.5], "assumed": "assumed: a test"}},
    "Height": {"slot": "TexSlot3"}
  },
  "material_textures": {"MacroMap": {"slot": "TexSlot1"}},
  "engine_textures": {},
  "clamp_samplers": [],
  "lighting_models": {}
}"#;

fn slot(slot: &str, role: &str, source: &str, export: Option<&str>) -> serde_json::Value {
    serde_json::json!({"slot": slot, "role": role, "is_virtual": source.starts_with('$'),
                       "source_path": source, "export_path": export})
}

/// A normal map slot whose exported image has the gloss in its alpha.
fn normal_slot(with_gloss: bool) -> serde_json::Value {
    let mut s = slot("TexSlot2", "normal_gloss", "tex/paint_ddna.tif", Some("Data/tex/paint_ddna_TEX0.png"));
    if with_gloss {
        s["alpha_semantic"] = "smoothness".into();
    }
    s
}

fn record() -> serde_json::Value {
    record_with(normal_slot(true))
}

fn record_with(normal: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "texture_slots": [slot("TexSlot1", "base_color", "tex/macro.tif", Some("Data/tex/macro_TEX0.png"))],
        "layer_manifest": [{
            "name": "Base",
            "texture_slots": [
                slot("TexSlot1", "base_color", "tex/paint_diff.tif", Some("Data/tex/paint_diff_TEX0.png")),
                normal,
                slot("TexSlot3", "height", "$Virtual", None),
            ],
        }],
    })
}

fn info(path: &str) -> Result<DdsInfo, NoFormat> {
    Ok(DdsInfo { unorm: false, channels: 4, srgb: path.contains("diff"), signed: path.contains("ddna"), size: (path.len() as u32, 4), cube: false, pictures: 1, average: None })
}

#[test]
fn the_textures_of_a_material_come_from_the_slots_of_its_record() {
    let table = Table::parse(TEXTURE_TABLE).unwrap();
    let t = textures_no_slot(&table, &record(), &mut info);

    let colour = &t.inputs["Base_Colour"];
    assert_eq!((colour.class, colour.encoding), (InputClass::Texture, Encoding::Srgb));
    assert_eq!(colour.channels, [Channel::Color(0), Channel::Color(1), Channel::Color(2), Channel::Alpha]);
    assert_eq!(t.paths["Base_Colour"], "Data/tex/paint_diff_TEX0.png");

    // A normal map: two signed channels. The exported image has no fourth one for it.
    let normal = &t.inputs["Base_Normal"];
    assert_eq!(normal.encoding, Encoding::Signed);
    assert_eq!(normal.channels[..2], [Channel::Color(0), Channel::Color(1)]);
    // The gloss is the image attached to the normal map: the alpha of the same file.
    let gloss = &t.inputs["Base_Gloss"];
    assert_eq!((gloss.encoding, gloss.channels[0]), (Encoding::Linear, Channel::Alpha));
    assert_eq!(t.paths["Base_Gloss"], t.paths["Base_Normal"]);

    let macro_map = &t.inputs["MacroMap"];
    assert_eq!((macro_map.encoding, t.paths["MacroMap"].as_str()), (Encoding::Linear, "Data/tex/macro_TEX0.png"));

    // No file in the slot: the rule's value if it has one, else nothing.
    // An attached image that the file has is not a constant.
    assert!(t.inputs.contains_key("Base_Sheen"));
    assert_eq!(t.constants, BTreeMap::from([("Base_Mask".to_owned(), [1.0; 4])]));
    assert!(!t.inputs.contains_key("Base_Mask"));
    assert!(!t.inputs.contains_key("Base_Height") && !t.constants.contains_key("Base_Height"));

    // The size of an image is the size of level 0 of its source file, for
    // each image that has a file. A constant, a slot with no file and a
    // virtual slot have none.
    assert_eq!(t.sizes["Base_Colour"], ("tex/paint_diff.tif".len() as u32, 4));
    assert_eq!(t.sizes["MacroMap"], ("tex/macro.tif".len() as u32, 4));
    // A texture with no file and no assumed value has no size.
    assert!(!t.sizes.contains_key("Base_Height"));
}

/// The exported image of a file of one channel is grey, but the sampler of the
/// game gives 0 for green and blue: `UnpackHeightDistributionMap` reads the
/// range of a height from green (WOR-4758).
#[test]
fn a_file_of_one_or_two_channels_gives_zero_for_the_others() {
    let table = Table::parse(TEXTURE_TABLE).unwrap();
    let mut record = record();
    record["layer_manifest"][0]["texture_slots"][2] = slot("TexSlot3", "height", "tex/paint_displ.tif", Some("Data/tex/paint_displ_TEX0.png"));
    let channels = |count: u8| {
        let mut info = |path: &str| info(path).map(|i| DdsInfo { channels: if path.contains("displ") { count } else { i.channels }, ..i });
        textures_no_slot(&table, &record, &mut info).inputs["Base_Height"].channels.clone()
    };
    let (none, one) = (Channel::Constant(0.0), Channel::Constant(1.0));
    assert_eq!(channels(1), [Channel::Color(0), none.clone(), none.clone(), one.clone()]);
    assert_eq!(channels(2), [Channel::Color(0), Channel::Color(1), none, one]);
    assert_eq!(channels(4), [Channel::Color(0), Channel::Color(1), Channel::Color(2), Channel::Alpha]);
}

/// The header of a texture file: its DXGI format, or the bits and the masks
/// (red, green, blue, alpha) of an uncompressed file with no DXGI format.
fn header(dxgi: Option<u32>, bits: u32, masks: [u32; 4]) -> DdsInfo {
    let mut bytes = vec![0u8; 4 + 124 + 20];
    let mut word = |at: usize, value: u32| bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    word(0, u32::from_le_bytes(*b"DDS "));
    for (at, value) in [(4, 124), (12, 4), (16, 4), (28, 1), (76, 32), (88, bits)] {
        word(at, value);
    }
    for (index, mask) in masks.into_iter().enumerate() {
        word(92 + index * 4, mask);
    }
    if let Some(format) = dxgi {
        word(84, u32::from_le_bytes(*b"DX10"));
        word(128, format);
    }
    DdsInfo::of(&starbreaker_dds::DdsFile::headers_only(&bytes).unwrap())
}

/// The masks of the stencil colours 2 and 3 are the green and blue of
/// `StencilMap`: 0 in the game for an R8 file (WOR-4852).
#[test]
fn an_uncompressed_file_has_the_channels_of_its_format() {
    for (what, dxgi, bits, masks, channels) in [
        ("R8", Some(61), 0, [0; 4], 1),
        ("R8G8", Some(49), 0, [0; 4], 2),
        ("BC4", Some(80), 0, [0; 4], 1),
        ("BC5 signed", Some(84), 0, [0; 4], 2),
        ("R8G8B8A8", Some(28), 0, [0; 4], 4),
        ("R16 by masks", None, 16, [0xFFFF, 0, 0, 0], 1),
        ("R16G16 by masks", None, 32, [0xFFFF, 0xFFFF_0000, 0, 0], 2),
        ("RGB by masks", None, 24, [0xFF_0000, 0xFF00, 0xFF, 0], 4),
        // Only alpha: not a file of one colour channel.
        ("A8 by masks", None, 8, [0, 0, 0, 0xFF], 4),
    ] {
        assert_eq!(header(dxgi, bits, masks).channels, channels, "{what}");
    }
}

/// The exported image stores `(v + 1) / 2`. A detail map with signed values is
/// in a slot that is no normal slot, and the shader reads `v` (WOR-4852).
#[test]
fn a_signed_file_is_read_as_signed_in_each_slot() {
    let table = Table::parse(TEXTURE_TABLE).unwrap();
    for (role, channels) in [
        ("height", [Channel::Color(0), Channel::Color(1), Channel::Constant(0.0), Channel::Constant(1.0)]),
        ("normal_gloss", [Channel::Color(0), Channel::Color(1), Channel::Color(2), Channel::Alpha]),
    ] {
        let mut record = record();
        record["layer_manifest"][0]["texture_slots"][2] = slot("TexSlot3", role, "tex/gravel_ddn.tif", Some("Data/tex/gravel_ddn_TEX0.png"));
        let mut info = |path: &str| if path.contains("gravel") { Ok(header(Some(84), 0, [0; 4])) } else { info(path) };
        let t = textures_no_slot(&table, &record, &mut info);
        let detail = &t.inputs["Base_Height"];
        assert_eq!((detail.encoding, &detail.channels), (Encoding::Signed, &channels), "{role}");
    }
}

/// The encoding is that of the file, not of the slot: the sampler gives the
/// linear value of an sRGB image in a normal slot too (WOR-3984).
#[test]
fn a_normal_slot_reads_a_file_with_the_encoding_of_the_file() {
    let table = Table::parse(TEXTURE_TABLE).unwrap();
    for (source, encoding) in [
        ("tex/paint_ddna.tif", Encoding::Signed),
        ("tex/paint_diff.tif", Encoding::Srgb),
        ("tex/paint_spec.tif", Encoding::Linear),
    ] {
        let record = record_with(slot("TexSlot2", "normal_gloss", source, Some("Data/tex/paint_TEX0.png")));
        let t = textures_no_slot(&table, &record, &mut info);
        assert_eq!(t.inputs["Base_Normal"].encoding, encoding, "{source}");
    }
}

#[test]
fn hard_surface_animated_glow_reads_the_authored_texture_slots() {
    let table = starbreaker_shadergraph::binding::tables()
        .unwrap()
        .into_iter()
        .find(|table| table.family == "HardSurface")
        .unwrap();
    let record = serde_json::json!({
        "texture_slots": [
            slot("TexSlot15", "unknown", "tex/animation.tif", Some("Data/tex/animation.png")),
            slot("TexSlot16", "unknown", "tex/gradient.tif", Some("Data/tex/gradient.png")),
            slot("TexSlot17", "unknown", "tex/pulse.tif", Some("Data/tex/pulse.png")),
        ],
    });
    let textures = textures_no_slot(&table, &record, &mut info);
    assert_eq!(textures.paths.get("AnimGlowTexture").map(String::as_str), Some("Data/tex/animation.png"));
    assert_eq!(textures.paths.get("GlowLookupGradientTexture").map(String::as_str), Some("Data/tex/gradient.png"));
    assert_eq!(textures.paths.get("AnimGlowPulseTexture").map(String::as_str), Some("Data/tex/pulse.png"));
}

#[test]
fn a_slot_with_the_render_target_is_the_ui_image_of_the_object() {
    use super::textures::RENDER_TO_TEXTURE;
    let table = Table::parse(TEXTURE_TABLE).unwrap();
    let screen = serde_json::json!({"texture_slots": [slot("TexSlot1", "render_to_texture", "$RenderToTexture", None)]});
    // No format to read: the image is made at import, from the object's UI.
    let t = textures_no_slot(&table, &screen, &mut |_| Err(NoFormat::Refused(String::new())));
    let ui = &t.inputs["MacroMap"];
    assert_eq!((ui.class, ui.encoding), (InputClass::Texture, Encoding::Srgb));
    // The game's UI atlas is premultiplied, and the screen shaders multiply
    // by the alpha again (WOR-2174): the graph gives the linear colour times
    // the alpha of the straight image.
    let premultiplied = [Channel::Premultiplied(0), Channel::Premultiplied(1), Channel::Premultiplied(2), Channel::Alpha];
    assert_eq!(ui.channels, premultiplied);
    assert_eq!(t.paths["MacroMap"], RENDER_TO_TEXTURE);
    // A virtual slot with another source is still a slot with no file.
    let other = serde_json::json!({"texture_slots": [slot("TexSlot1", "base_color", "$Other", None)]});
    assert!(textures_no_slot(&table, &other, &mut info).inputs.is_empty());
}

#[test]
fn a_texture_whose_format_is_not_known_has_no_input() {
    let table = Table::parse(TEXTURE_TABLE).unwrap();
    let t = textures_no_slot(&table, &record(), &mut |_| Err(NoFormat::Refused(String::new())));
    assert!(t.inputs.is_empty() && t.paths.is_empty());
    // An attached image that the exported file does not have.
    let t = textures_no_slot(&table, &record_with(normal_slot(false)), &mut info);
    assert!(t.inputs.contains_key("Base_Normal") && !t.inputs.contains_key("Base_Gloss"));
    // It is as a slot with no file: the rule's value if it has one, else nothing.
    assert_eq!(t.constants.get("Base_Sheen"), Some(&[0.5; 4]));
    assert!(!t.constants.contains_key("Base_Gloss") && !t.inputs.contains_key("Base_Sheen"));
}

/// A texture with no input says why: missing data (a file that the game
/// data does not have) is not missing rules (an empty slot with no `absent`
/// value) (WOR-951).
#[test]
fn a_texture_with_no_input_has_the_reason() {
    let table = Table::parse(TEXTURE_TABLE).unwrap();
    let mut empty = record();
    empty["layer_manifest"][0]["texture_slots"].as_array_mut().unwrap().retain(|s| s["slot"] != "TexSlot3");
    let t = textures_no_slot(&table, &empty, &mut info);
    assert_eq!(t.missing["Base_Height"], "the slot is empty, and a layer texture has no engine slot");
    let t = textures_no_slot(&table, &record(), &mut info);
    assert_eq!(t.missing["Base_Height"], "the slot has the virtual input $Virtual");
    let t = textures_no_slot(&table, &record(), &mut |_| Err(NoFormat::NotInGameData));
    assert_eq!(t.missing["Base_Colour"], "tex/paint_diff.tif is not in the game data");
    let t = textures_no_slot(&table, &record_with(normal_slot(false)), &mut info);
    assert_eq!(t.missing["Base_Gloss"], "tex/paint_ddna.tif has no attached gloss image");
    let mut unexported = record();
    unexported["texture_slots"][0]["export_path"] = serde_json::Value::Null;
    let t = textures_no_slot(&table, &unexported, &mut info);
    assert_eq!(t.missing["MacroMap"], "the export has no image of tex/macro.tif");
    // A texture with an input or an assumed value has no reason.
    assert!(!t.missing.contains_key("Base_Colour") && !t.missing.contains_key("Base_Mask"));
}

#[test]
fn the_palette_decal_texture_is_an_input_that_the_palette_gives() {
    let table = Table::parse(&TEXTURE_TABLE.replace(
        r#""MacroMap": {"slot": "TexSlot1"}"#,
        r#""MacroMap": {"slot": "TexSlot1"}, "Stencil": {"slot": "TexSlot7", "absent": {"channels": [0.0, 0.0, 0.0, 0.0], "assumed": "assumed: a test"}}"#,
    ))
    .unwrap();
    let mut r = record();
    r["texture_slots"].as_array_mut().unwrap().push(slot("TexSlot7", "tint_palette_decal", "$TintPaletteDecal", None));
    let mut asked = Vec::new();
    let t = textures_no_slot(&table, &r, &mut |path| {
        asked.push(path.to_owned());
        info(path)
    });
    // The image is the decal texture of the object's palette: the material gets its path. Its file
    // is not known here, so it has no size, and it is not the table's value for a slot with no
    // file.
    let stencil = &t.inputs["Stencil"];
    assert_eq!((stencil.class, stencil.encoding), (InputClass::Texture, Encoding::Linear));
    assert_eq!(t.paths["Stencil"], PALETTE_DECAL_TEXTURE);
    assert!(!t.sizes.contains_key("Stencil") && !t.constants.contains_key("Stencil"));
    assert!(!asked.iter().any(|path| path.starts_with('$')));
}

#[test]
fn absent_channels_do_not_supply_engine_image_dimensions() {
    // The table proves channels only; source-backed dimensions remain absent.
    let table = Table::parse(TEXTURE_TABLE).unwrap();
    let t = textures_no_slot(&table, &record(), &mut info);
    assert_eq!(t.constants["Base_Mask"], [1.0; 4]);
    assert!(!t.sizes.contains_key("Base_Mask"));
    // An attached image with no file: the same.
    let t = textures_no_slot(&table, &record_with(normal_slot(false)), &mut info);
    assert_eq!(t.constants["Base_Sheen"], [0.5; 4]);
    assert!(!t.sizes.contains_key("Base_Sheen"));
}

#[test]
fn the_virtual_inputs_of_a_material_are_in_its_values() {
    let v = material_values(&hull(), &Defaults, true);
    assert!(v.virtual_inputs.is_empty());
    let text = HULL.replace("<MatLayers>", r#"<Textures><Texture Map="TexSlot7" File="$PaletteMark"/><Texture Map="TexSlot1" File="a/b_diff.tif"/></Textures><MatLayers>"#);
    let v = material_values(&mtl(&text).materials.remove(0), &Defaults, true);
    assert_eq!(v.virtual_inputs.iter().collect::<Vec<_>>(), ["$palettemark"]);
}

/// A synthetic volume file: 2 x 2 x 3, 24 bits, the colour masks of a
/// blue-green-red byte order.
fn volume_dds() -> Vec<u8> {
    let mut d = Vec::new();
    d.extend(b"DDS ");
    let mut header = [0u32; 31];
    header[0] = 124;
    (header[2], header[3], header[5]) = (2, 2, 3); // height, width, depth
    header[18] = 32; // pixel format: size
    header[19] = 0x40; // RGB
    header[21] = 24; // bits
    (header[22], header[23], header[24]) = (0x00FF_0000, 0x0000_FF00, 0x0000_00FF);
    for word in header {
        d.extend(word.to_le_bytes());
    }
    // Each pixel: blue = slice, green = row, red = column.
    for slice in 0..3u8 {
        for row in 0..2u8 {
            for column in 0..2u8 {
                d.extend([slice, row, column]);
            }
        }
    }
    d
}

#[test]
fn a_volume_texture_becomes_an_atlas_of_its_slices() {
    let atlas = volume_atlas(&volume_dds()).unwrap();
    assert_eq!((atlas.width, atlas.height, atlas.depth), (2, 2, 3));
    // 6 x 2 pixels, RGBA. Pixel (x, y) is column x % 2 of slice x / 2.
    assert_eq!(atlas.rgba.len(), 6 * 2 * 4);
    for y in 0..2usize {
        for x in 0..6usize {
            let p = &atlas.rgba[(y * 6 + x) * 4..][..4];
            assert_eq!(p, [(x % 2) as u8, y as u8, (x / 2) as u8, 255], "pixel {x},{y}");
        }
    }
    let mut flat = volume_dds();
    flat[4 + 5 * 4] = 1; // depth 1: not a volume
    assert!(volume_atlas(&flat).is_err());
    let mut compressed = volume_dds();
    compressed[4 + 19 * 4] = 0x04; // a compressed format
    assert!(volume_atlas(&compressed).is_err());
}

// ---- the material record, the index and the report --------------------------------

use starbreaker_shadergraph::PalettePart;
use starbreaker_shadergraph::variant::{Live, LiveClass, LiveValue};

use super::record::{GraphStats, Index, IndexEntry, Report, graph_files, input_values, request_hash};

fn live(name: &str, component: Option<u8>, class: LiveClass, value: Option<f32>) -> (String, LiveValue) {
    let live = Live { name: name.to_owned(), component, class, foldable: true, sqrt: false };
    (live.leaf(), LiveValue { live, value })
}

#[test]
fn the_values_of_a_material_are_by_input_name() {
    let palette = LiveClass::Palette { entry: 1, part: PalettePart::Gloss };
    let inputs = BTreeMap::from([
        live("Wear", None, LiveClass::Parameter, Some(0.0)),
        live("Base Col", Some(0), LiveClass::PackedField, Some(0.25)),
        // The graph does not read the second component: it is 0 in the record.
        live("Base Col", Some(2), LiveClass::PackedField, Some(0.75)),
        // A palette entry has no value in the record: the material reads it from the palette group.
        live("Palette Entry 1 Gloss", None, palette, None),
    ]);
    let values = input_values(&inputs);
    assert_eq!(values, serde_json::json!({"Wear": 0.0, "Base Col": [0.25, 0.0, 0.75]}));
}

#[test]
fn the_request_of_a_material_changes_with_what_the_graph_depends_on() {
    let record = serde_json::json!({"submaterial_name": "hull", "public_params": {"Wear": 0.5}});
    let base = request_hash(&record, "material", "context");
    assert_eq!(base, request_hash(&record.clone(), "material", "context"));
    let mut other = record.clone();
    other["public_params"]["Wear"] = 0.25.into();
    assert_ne!(base, request_hash(&other, "material", "context"));
    assert_ne!(base, request_hash(&record, "other material", "context"));
    assert_ne!(base, request_hash(&record, "material", "other context"));
}

/// A ZIP file that stores `files` with no compression (and a CRC of 0: the
/// archive reader does not check it).
pub(crate) fn stored_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let (mut out, mut central) = (Vec::new(), Vec::new());
    for (name, data) in files {
        let (crc, offset, size) = (0u32, out.len() as u32, data.len() as u32);
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]); // version, flags, stored, time and date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]); // versions, flags, stored, time and date
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(name.len() as u16).to_le_bytes());
        central.extend_from_slice(&[0; 12]); // extra, comment, disk, attributes
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let (cd_offset, cd_size, count) = (out.len() as u32, central.len() as u32, files.len() as u16);
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0; 4]); // disks
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

/// A game archive whose shader cache files hold `pak` (not a shader cache:
/// an open of it fails), and an empty export root. Both in a new directory.
pub(super) fn game_and_root(tag: &str, pak: &[u8]) -> (starbreaker_p4k::MappedP4k, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("sb-shader-graph-{tag}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(dir.join("root").join(super::GRAPH_DIR)).unwrap();
    let files = [(r"Engine\ShaderCache_Vulkan.pak", pak), (r"Engine\ShaderCache_EXT.pak", pak)];
    std::fs::write(dir.join("Data.p4k"), stored_zip(&files)).unwrap();
    let p4k = starbreaker_p4k::MappedP4k::open(dir.join("Data.p4k")).expect("the synthetic archive opens");
    (p4k, dir)
}

#[test]
fn the_index_key_changes_with_the_shader_cache_files_of_the_game() {
    let (old, old_dir) = game_and_root("key-old", b"one build");
    let (new, new_dir) = game_and_root("key-new", b"another build");
    let old_graphs = super::ShaderGraphs::for_export(&old, None, 0).unwrap();
    let again = super::ShaderGraphs::for_export(&old, None, 0).unwrap();
    let new_graphs = super::ShaderGraphs::for_export(&new, None, 0).unwrap();
    assert_eq!(old_graphs.contexts, again.contexts);
    for (old, new) in old_graphs.contexts.iter().zip(&new_graphs.contexts) {
        assert_ne!(old, new);
    }
    std::fs::remove_dir_all(old_dir).ok();
    std::fs::remove_dir_all(new_dir).ok();
}

#[test]
fn the_binding_table_of_a_family_is_found_without_case() {
    // The engine looks up a material's shader by name without case: a
    // material file names `HologramCIG` as `Hologramcig` (WOR-1124).
    let (p4k, dir) = game_and_root("table-case", b"not a shader cache");
    let graphs = super::ShaderGraphs::for_export(&p4k, None, 0).unwrap();
    let table = graphs.shared.table(&crate::mtl::SubMaterial { shader: "Hologramcig".into(), ..hull() }).unwrap();
    assert_eq!(graphs.shared.tables[table].family, "HologramCIG");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn an_export_whose_materials_are_all_in_the_index_does_not_open_the_shader_cache() {
    let (p4k, dir) = game_and_root("index", b"not a shader cache");
    let root = dir.join("root");
    let mut graphs = super::ShaderGraphs::for_export(&p4k, Some(&root), 0).unwrap();
    let known = hull();
    let mut unknown = hull();
    unknown.public_params[0].value = "0.5".into();
    let record = serde_json::json!({"submaterial_name": "hull"});
    // An earlier export to the same root made the graph of `known`.
    let table = graphs.shared.table(&known).unwrap();
    let request = request_hash(&record, &format!("{known:?}"), &graphs.contexts[table]);
    let graph = serde_json::json!({"variant_key": "abc", "values": {}, "textures": {}});
    let entry = IndexEntry::Graph { graph: graph.clone(), assumed: vec![], no_flat: None, missing_runtime: vec![], reduced_generation_key: None };
    graphs.index.entries.insert(request, entry);
    std::fs::write(root.join(super::GRAPH_DIR).join("abc.json"), "{}").unwrap();
    let sidecar = |sub: &crate::mtl::SubMaterial| {
        let mut materials = mtl(HULL);
        materials.materials = vec![sub.clone()];
        (serde_json::json!({"submaterials": [record.clone()]}), materials)
    };
    let mut files = crate::decomposed::OutputFiles::new();

    let (mut value, materials) = sidecar(&known);
    graphs.annotate_sidecar(&mut files, &p4k, "known.json", &mut value, &materials);
    assert_eq!(value["submaterials"][0][super::SIDECAR_FIELD], graph);
    assert!(graphs.shared.source.get().is_none(), "the shader cache was opened");

    // An index entry whose graph file is not in the root is not used.
    let mut later = super::ShaderGraphs::for_export(&p4k, Some(&root), 0).unwrap();
    later.index = super::record::Index { entries: graphs.index.entries.clone() };
    std::fs::remove_file(root.join(super::GRAPH_DIR).join("abc.json")).unwrap();
    let mut later_files = crate::decomposed::OutputFiles::new();
    let (mut later_value, _) = sidecar(&known);
    later.annotate_sidecar(&mut later_files, &p4k, "known.json", &mut later_value, &materials);
    assert!(later_value["submaterials"][0].get(super::SIDECAR_FIELD).is_none());
    assert!(later.shared.source.get().is_some(), "the shader cache was not opened");

    // A material that is not in the index needs the shader cache. Its open
    // fails here: the material has no graph, and the index does not keep
    // that, because it is not a result of the material.
    let (mut value, materials) = sidecar(&unknown);
    let entries = graphs.index.entries.len();
    graphs.annotate_sidecar(&mut files, &p4k, "unknown.json", &mut value, &materials);
    assert!(value["submaterials"][0].get(super::SIDECAR_FIELD).is_none());
    assert!(graphs.shared.source.get().is_some_and(|source| source.is_err()));
    assert_eq!(graphs.index.entries.len(), entries);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn staged_packages_share_the_live_shader_graph_index() {
    use crate::decomposed::OutputFiles;
    use std::fs;

    let (p4k, dir) = game_and_root("staged-index", b"not a shader cache");
    let root = dir.join("root");
    let stage = dir.join("stage");
    fs::create_dir(&stage).unwrap();
    let opts = crate::ExportOptions {
        stream_output_root: Some(stage),
        decomposed_output_root: Some(root.clone()),
        ..Default::default()
    };
    let index_relative = format!("{}/{}", super::GRAPH_DIR, super::INDEX_FILE);
    let export_package = |package: &str, sub: &crate::mtl::SubMaterial| {
        let mut graphs = super::ShaderGraphs::for_decomposed_export(&p4k, &opts).unwrap();
        let table = graphs.shared.table(sub).unwrap();
        let record = serde_json::json!({"submaterial_name": "hull"});
        let request = request_hash(&record, &format!("{sub:?}"), &graphs.contexts[table]);
        let graph = serde_json::json!({"variant_key": package, "values": {}, "textures": {}});
        let mut material = mtl(HULL);
        material.materials = vec![sub.clone()];
        let mut output = OutputFiles::with_stream_root(opts.stream_output_root.clone());
        let graph_relative = format!("{}/{package}.json", super::GRAPH_DIR);
        let was_indexed = graphs.index.entries.contains_key(&request);
        if !was_indexed {
            // Supply a graph as the translator would, without a live shader cache.
            output.insert_canonical(graph_relative.clone(), b"{}".to_vec());
            graphs.index.entries.insert(request, IndexEntry::Graph {
                graph: graph.clone(),
                assumed: vec![],
                no_flat: None,
                missing_runtime: vec![],
                reduced_generation_key: None,
            });
        }
        let mut value = serde_json::json!({"submaterials": [record]});
        graphs.annotate_sidecar(
            &mut output, &p4k, &format!("Packages/{package}/material.json"), &mut value, &material,
        );
        assert_eq!(value["submaterials"][0][super::SIDECAR_FIELD], graph);
        assert!(graphs.shared.source.get().is_none());

        let before = fs::read(root.join(&index_relative)).ok();
        graphs.finish(&mut output, format!("Packages/{package}/report.json"));
        assert_eq!(before, fs::read(root.join(&index_relative)).ok());
        let index = output.get(&index_relative).unwrap();
        let graph_bytes = output.get(&graph_relative);
        assert_eq!(graph_bytes.is_none(), was_indexed);
        if let Some(bytes) = graph_bytes {
            fs::write(root.join(&graph_relative), bytes).unwrap();
        }
        fs::write(root.join(&index_relative), &index).unwrap();
        (was_indexed, Index::parse(&index).entries.len())
    };

    let first = hull();
    let mut second = hull();
    second.public_params[0].value = "0.5".into();
    assert_eq!(export_package("first", &first), (false, 1));
    assert_eq!(export_package("second", &second), (false, 2));
    assert_eq!(export_package("first", &first), (true, 2));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_index_keeps_the_result_of_each_request() {
    let mut index = Index::default();
    let graph = serde_json::json!({"variant_key": "abc", "values": {"Wear": 0.0}, "textures": {}});
    let entry = IndexEntry::Graph { graph, assumed: vec!["Wear_Detail".into()], no_flat: None, missing_runtime: vec!["BLEND_WITH_TERRAIN_COLOR".into()], reduced_generation_key: None };
    let graph = serde_json::json!({"variant_key": "abd", "values": {}, "textures": {}});
    let no_flat = IndexEntry::Graph { graph, assumed: vec![], no_flat: Some("texture without a file: X".into()), missing_runtime: vec![], reduced_generation_key: None };
    index.entries.insert("request 3".into(), no_flat.clone());
    index.entries.insert("request 1".into(), entry.clone());
    index.entries.insert("request 2".into(), IndexEntry::Refused { reason: "texture without a file: X".into() });
    let text = serde_json::to_string(&index.to_json()).unwrap();
    let back = Index::parse(text.as_bytes());
    assert_eq!(back.entries["request 1"], entry);
    assert_eq!(back.entries["request 3"], no_flat);
    assert_eq!(back.entries["request 2"], IndexEntry::Refused { reason: "texture without a file: X".into() });
    // A file of another version, or one that is not an index, is an empty index.
    assert!(Index::parse(br#"{"version": 1, "entries": {"a": {"reason": "b"}}}"#).entries.is_empty());
    assert!(Index::parse(br#"{"version": 99, "entries": {"a": {"reason": "b"}}}"#).entries.is_empty());
    assert!(Index::parse(b"not json").entries.is_empty());
}

/// WOR-2429: a refusal is no file that a later export can check. A refusal
/// that another exporter build wrote (an index of an older build, or with no
/// exporter) is translated again: a later fix can give the material a graph
/// with no version change. A graph of that index is kept.
#[test]
fn the_index_drops_a_refusal_of_another_exporter_build() {
    let graph = serde_json::json!({"variant_key": "abc", "values": {}, "textures": {}});
    let kept = IndexEntry::Graph { graph: graph.clone(), assumed: vec![], no_flat: None, missing_runtime: vec![], reduced_generation_key: None };
    let no_flat = IndexEntry::Graph { graph, assumed: vec![], no_flat: Some("why".into()), missing_runtime: vec![], reduced_generation_key: None };
    let entries = serde_json::json!({
        "graph": kept,
        "no flat": no_flat,
        "refused": {"reason": "texture without a file: X"},
    });
    for exporter in [None, Some("an older build")] {
        let mut file = serde_json::json!({"version": 4, "entries": entries});
        if let Some(exporter) = exporter {
            file["exporter"] = exporter.into();
        }
        let index = Index::parse(&serde_json::to_vec(&file).unwrap());
        assert_eq!(index.entries.get("graph"), Some(&kept), "{exporter:?}");
        assert!(!index.entries.contains_key("refused"), "{exporter:?}");
        assert!(!index.entries.contains_key("no flat"), "{exporter:?}");
    }
    // The index of this build keeps all its entries.
    let mut file = serde_json::json!({"version": 4, "entries": entries});
    file["exporter"] = crate::export_stamp::SOURCE_SHA256.into();
    let index = Index::parse(&serde_json::to_vec(&file).unwrap());
    assert_eq!(index.entries.len(), 3);
    assert_eq!(Index::parse(&serde_json::to_vec(&index.to_json()).unwrap()), index);
}

#[test]
fn the_report_counts_each_family_and_lists_each_reason() {
    let mut report = Report::default();
    let assumed = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
    report.translated("HardSurface", "key 1", false, &[]);
    report.translated("HardSurface", "key 1", true, &assumed(&["Wear_Detail"]));
    report.translated("HardSurface", "key 2", false, &assumed(&["Wear_Detail", "Primary_Blend"]));
    report.refused("HardSurface", "hull.mtl: Glow", "texture without a file: X", false);
    report.refused("Illum", "hull.mtl: Trim", "no binding table for the family Illum", false);
    report.refused("Illum", "hull.mtl: Decal", "no binding table for the family Illum", true);
    let stats = |tidy_nodes: usize, before_encode: [bool; 3]| GraphStats {
        class: super::record::GraphClass::CompiledTranslation,
        scalar_nodes: 300,
        tidy_nodes,
        regions: 4,
        texture_reads: 3,
        volume_textures: 1,
        inputs: 9,
        before_encode: Some(before_encode),
        compared: 40,
        set_aside: 2,
        worst_error: 2.5e-4,
    };
    report.graph("HardSurface", "key 1", stats(120, [true, true, false]));
    report.graph("HardSurface", "key 2", stats(180, [true, false, false]));
    report.stencil_only("ScopePBR", "scope.mtl: Mask", false);
    report.missing_layer_file("HardSurface", "hull.mtl: Paint", "layers/Gone.mtl");
    let json = report.to_json();
    assert_eq!(json["version"], 10);
    // A material that only marks the stencil buffer is counted, not refused.
    let scope = &json["families"]["ScopePBR"];
    assert_eq!(scope["stencil_only"], serde_json::json!(["scope.mtl: Mask"]));
    assert_eq!((scope["materials"].as_u64(), scope["not_translated"].as_object().map(|o| o.len())), (Some(1), Some(0)));
    assert_eq!(json["graphs_translated"], 2);
    // Each graph file that this export wrote, with its size and its proof.
    let graph = &json["families"]["HardSurface"]["graphs"]["key 2"];
    assert_eq!((graph["scalar_nodes"].as_u64(), graph["tidy_nodes"].as_u64()), (Some(300), Some(180)));
    assert_eq!(graph["before_encode"], serde_json::json!([true, false, false]));
    assert_eq!((graph["compared"].as_u64(), graph["set_aside"].as_u64()), (Some(40), Some(2)));
    assert_eq!(json["families"]["Illum"]["graphs"], serde_json::json!({}));
    let hard = &json["families"]["HardSurface"];
    assert_eq!((hard["materials"].as_u64(), hard["translated"].as_u64()), (Some(4), Some(3)));
    assert_eq!((hard["variants"].as_u64(), hard["from_cache"].as_u64()), (Some(2), Some(1)));
    assert_eq!(hard["not_translated"]["texture without a file: X"], serde_json::json!(["hull.mtl: Glow"]));
    // Materials whose graph uses an assumed value of the binding table.
    assert_eq!(hard["assumed_values"], serde_json::json!({"materials": 2, "textures": {"Primary_Blend": 1, "Wear_Detail": 2}}));
    let illum = &json["families"]["Illum"];
    assert_eq!((illum["materials"].as_u64(), illum["translated"].as_u64()), (Some(2), Some(0)));
    assert_eq!(illum["from_cache"].as_u64(), Some(1));
    assert_eq!(
        illum["not_translated"]["no binding table for the family Illum"],
        serde_json::json!(["hull.mtl: Trim", "hull.mtl: Decal"])
    );
    // A graph for a layer file that is not there still names the authored path.
    assert_eq!(hard["missing_layer_files"], serde_json::json!({"layers/Gone.mtl": ["hull.mtl: Paint"]}));
    let lines = report.summary();
    assert!(lines.iter().any(|l| l.contains("1 materials name the layer file layers/Gone.mtl")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("HardSurface") && l.contains("3 of 4")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("HardSurface") && l.contains("2 materials") && l.contains("assumed")), "{lines:?}");
    assert_eq!(json["families"]["Illum"]["assumed_values"]["materials"], 0);
    let proof = lines.iter().find(|l| l.contains("equal to their scalar graph")).expect("a line for the new graphs");
    assert!(proof.contains("2 new graphs") && proof.contains("tidy 180") && proof.contains("albedo 2, normal 1, reflectance 0"), "{proof}");
}

#[test]
fn a_material_with_one_parameter_set_keeps_all_its_other_values() {
    let hull = hull();
    let before = material_values(&hull, &Defaults, true);
    // A parameter that the material file has.
    let flat = material_values(&with_parameter(&hull, "WearBlendBase", 0.0), &Defaults, true);
    assert_eq!(flat.params["WearBlendBase"], [0.0]);
    // A parameter that only the shader has a default for.
    let other = material_values(&with_parameter(&hull, "MacroTiling", 0.0), &Defaults, true);
    assert_eq!(other.params["MacroTiling"], [0.0]);
    assert_eq!(other.params["WearBlendBase"], before.params["WearBlendBase"]);
    for (name, value) in &before.params {
        if name != "WearBlendBase" {
            assert_eq!(&flat.params[name], value, "{name}");
        }
    }
    assert_eq!(flat.layers.keys().collect::<Vec<_>>(), before.layers.keys().collect::<Vec<_>>());
}

#[test]
fn the_files_of_a_record_are_those_of_its_graph_and_of_its_graph_without_parallax() {
    let plain = serde_json::json!({"variant_key": "abc", "values": {}, "textures": {"A": "Data/a.png"}});
    assert_eq!(graph_files(&plain), (vec!["abc"], vec!["Data/a.png"]));
    let both = serde_json::json!({
        "variant_key": "abc", "values": {}, "textures": {"A": "Data/a.png", "Height": "Data/h.png"},
        "without_parallax": {"variant_key": "def", "values": {}, "textures": {"A": "Data/a.png"}},
    });
    assert_eq!(graph_files(&both), (vec!["abc", "def"], vec!["Data/a.png", "Data/h.png", "Data/a.png"]));
    // The palette decal texture is not a file of the export root.
    let palette = serde_json::json!({"variant_key": "abc", "values": {}, "textures": {"A": "Data/a.png", "S": "$TintPaletteDecal"}});
    assert_eq!(graph_files(&palette), (vec!["abc"], vec!["Data/a.png"]));
}

#[test]
fn the_report_counts_the_materials_that_have_a_graph_without_parallax() {
    let mut report = Report::default();
    report.translated("HardSurface", "key 1", false, &[]);
    report.without_parallax("HardSurface", "key 3", Ok(()));
    report.translated("HardSurface", "key 2", false, &[]);
    report.without_parallax("HardSurface", "hull.mtl: Tile", Err("texture without a file: X"));
    let json = report.to_json();
    let hard = &json["families"]["HardSurface"];
    assert_eq!(hard["without_parallax"]["materials"].as_u64(), Some(1));
    assert_eq!(hard["without_parallax"]["variants"].as_u64(), Some(1));
    assert_eq!(hard["without_parallax"]["not_translated"]["texture without a file: X"], serde_json::json!(["hull.mtl: Tile"]));
    // The variants of the family are those of the graphs with parallax.
    assert_eq!(hard["variants"].as_u64(), Some(2));
    let lines = report.summary();
    assert!(lines.iter().any(|l| l.contains("1 materials") && l.contains("without parallax")), "{lines:?}");
}

#[test]
fn the_report_lists_the_materials_whose_shader_lacks_a_wanted_runtime_flag() {
    let mut report = Report::default();
    let flags = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
    report.translated("HardSurface", "key 1", false, &[]);
    report.runtime_flags_missing("HardSurface", "hull.mtl: Glow", &flags(&["%_RT_GLOW"]));
    report.translated("HardSurface", "key 2", false, &[]);
    report.runtime_flags_missing("HardSurface", "hull.mtl: Grill", &flags(&["%_RT_GLOW", "%_RT_CUT"]));
    report.translated("HardSurface", "key 3", false, &[]);
    report.runtime_flags_missing("HardSurface", "hull.mtl: Paint", &[]);
    let json = report.to_json();
    let missing = &json["families"]["HardSurface"]["runtime_flags_missing"];
    assert_eq!(missing["%_RT_GLOW"], serde_json::json!(["hull.mtl: Glow", "hull.mtl: Grill"]));
    assert_eq!(missing["%_RT_CUT"], serde_json::json!(["hull.mtl: Grill"]));
    assert_eq!(missing.as_object().map(|m| m.len()), Some(2));
    let lines = report.summary();
    assert!(lines.iter().any(|l| l.contains("%_RT_GLOW") && l.contains("2 materials")), "{lines:?}");
    // A family with no such material has an empty table and no line.
    let mut none = Report::default();
    none.translated("HardSurface", "key 1", false, &[]);
    assert_eq!(none.to_json()["families"]["HardSurface"]["runtime_flags_missing"], serde_json::json!({}));
    assert!(!none.summary().iter().any(|l| l.contains("runtime flag")));
}

use starbreaker_shadergraph::graph::{Graph, Kind, ScalarOp, TexMode, TexRead};
use starbreaker_shadergraph::variant::Variant;

/// A `DisplayScreen` G-buffer variant: the three targets are 0, and the
/// emission is the UI image (`$RenderToTexture` in the emissive slot) times
/// the input `Emission Strength` with the value `glow`.
fn screen_variant(glow: f32) -> Variant {
    let mut graph = Graph::new();
    let (u, v) = (graph.leaf(Kind::F, "in.var.TEXCOORD0.x"), graph.leaf(Kind::F, "in.var.TEXCOORD0.y"));
    let read = TexRead { image: "emissiveTexture".into(), sampler: "wrap".into(), mode: TexMode::Auto, coords: 2 };
    let tex = graph.tex(read, &[u, v], None);
    let (strength_leaf, strength) = live("Emission Strength", None, LiveClass::Parameter, Some(glow));
    let strength_node = graph.leaf(Kind::F, &strength_leaf);
    let emission: Vec<_> = (0..3)
        .map(|c| {
            let channel = graph.tex_channel(tex, c);
            graph.op(ScalarOp::Mul, &[channel, strength_node])
        })
        .collect();
    let (zero, no) = (graph.float(0.0), graph.boolean(false));
    let mut roots = vec![zero; 12];
    roots.extend(emission);
    roots.push(no);
    Variant {
        graph,
        roots,
        live: BTreeMap::from([(strength_leaf, strength)]),
        structural: BTreeMap::new(),
        folded: BTreeMap::new(),
        constant_textures: BTreeMap::new(),
        constant_channels: BTreeMap::new(),
    }
}

#[test]
fn a_screen_with_an_emissive_image_and_zero_glow_requires_runtime_data() {
    let tables = starbreaker_shadergraph::binding::tables().unwrap();
    let screen = tables.iter().find(|t| t.family == "DisplayScreen").unwrap();
    let material = mtl(r#"<Material Shader="DisplayScreen"><Textures><Texture Map="TexSlot9" File="$RenderToTexture"/></Textures></Material>"#);
    let sub = &material.materials[0];
    let flags = vec!["%EMISSIVE_MAP".to_string()];
    // Glow 0: the graph shows no UI image. The slot is the render target of
    // each object, so the graph stays for an object that no UI draws into, and
    // the reason is kept for an object with a UI (WOR-2761).
    let refused = super::screen_emission(screen, &screen_variant(0.0), sub, &flags).unwrap().unwrap();
    assert_eq!(super::missing_data::MissingCause::of(&refused), Some(super::missing_data::MissingCause::RuntimeValue));
    assert!(refused.contains("no emission"), "{refused}");
    // An image file is the same for all objects: the material is refused.
    let file = mtl(r#"<Material Shader="DisplayScreen"><Textures><Texture Map="TexSlot9" File="textures/screen.tif"/></Textures></Material>"#);
    super::screen_emission(screen, &screen_variant(0.0), &file.materials[0], &flags).unwrap_err();
    // With a glow the graph shows the image.
    assert_eq!(super::screen_emission(screen, &screen_variant(0.5), sub, &flags).unwrap(), None);
    // A family with no such rule keeps each graph.
    let hull = tables.iter().find(|t| t.family == "HardSurface").unwrap();
    assert_eq!(super::screen_emission(hull, &screen_variant(0.0), sub, &flags).unwrap(), None);
}

/// The survey record has the slots of each layer as well, so that the
/// survey binds the layer textures as the export does.
#[test]
fn a_survey_record_has_the_texture_slots_of_each_layer() {
    use crate::mtl::TextureSlotBinding;
    let binding = |slot: &str, path: &str| TextureSlotBinding { slot: slot.into(), path: path.into(), is_virtual: false };
    let own = [binding("TexSlot1", "tex/macro.tif")];
    let layer = [binding("TexSlot1", "tex/paint_diff.tif"), binding("TexSlot3", "tex/paint_displ.tif")];
    let record = super::survey_record(&own, &[("Base", &layer[..])]);

    let table = Table::parse(TEXTURE_TABLE).unwrap();
    let t = textures_no_slot(&table, &record, &mut info);
    assert_eq!(t.paths["MacroMap"], "tex/macro.tif");
    assert_eq!(t.paths["Base_Colour"], "tex/paint_diff.tif");
    assert_eq!(t.paths["Base_Height"], "tex/paint_displ.tif");
}

/// A lit material with no forward blend is refused: the G-buffer path would
/// read three G-buffer targets and drop the light (Elrond, WOR-813).
#[test]
fn a_lit_material_without_a_forward_blend_is_refused() {
    let tables = starbreaker_shadergraph::binding::tables().unwrap();
    let ui = tables.iter().find(|t| t.family == "UIMesh").unwrap();
    let rule = ui.lit.as_ref().expect("UIMesh has a lit rule");
    let refused = super::translate_spirv(&[], None, Some((rule, &super::MeshBinding::new())), &Default::default()).err().unwrap();
    assert!(refused.contains("without a forward blend"), "{refused}");
}

use starbreaker_shadergraph::binding::TableBinding;

/// The `LayerBlend_V2` values of a material with only the layers `names`.
/// Each layer has its own tint, so its words differ from the others.
fn layer_blend_values(names: &[&str]) -> starbreaker_shadergraph::binding::MaterialValues {
    let layers = names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let tint = 0.1 * (i + 1) as f32;
            let sources = BTreeMap::from([
                ("layer.PaletteTint".to_owned(), vec![i as f32]),
                ("layer.TintColor".to_owned(), vec![tint, tint, tint]),
                ("material.Diffuse".to_owned(), vec![1.0, 1.0, 1.0]),
                ("param.DetailDiffuse".to_owned(), vec![0.5]),
                ("param.TintMode".to_owned(), vec![0.0]),
            ]);
            (name.to_string(), starbreaker_shadergraph::binding::LayerValues { sources, has_material: false })
        })
        .collect();
    starbreaker_shadergraph::binding::MaterialValues { layers, ..Default::default() }
}

fn layer_blend_table() -> Table {
    let tables = starbreaker_shadergraph::binding::tables().unwrap();
    tables.into_iter().find(|t| t.family == "LayerBlend_V2").unwrap()
}

const BLOCK: &str = "CustomMaterialData.g_layerBlendData[*].";

/// A layer entry with `Path=""` has no layer material: the material does not
/// have that layer (WOR-923).
#[test]
fn a_layer_with_an_empty_path_is_not_a_layer_of_the_material() {
    let file = mtl(r#"<Material Name="hat" Shader="LayerBlend_V2">
  <MatLayers>
    <Layer Name="BaseLayer1" Path="" TintColor="1,0,0"/>
    <Layer Name="BaseLayer4" Path="layers/paint_a.mtl"/>
  </MatLayers>
</Material>"#);
    let names: Vec<&str> = file.materials[0].layers.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["BaseLayer4"]);
}

/// The 8 words of a `LayerBlend_V2` layer, in the order of the shader's
/// `LayerDefinition`.
const LAYER_WORDS: [&str; 8] = [
    "DiffRGB_DetailDiff",
    "SpecRGB_DetailBump",
    "Tiling_DetailTiling",
    "Gloss_SSS_Falloff_ShadingModel",
    "WearDiffRGB_DetailGloss",
    "WearSpecRGB_WearGloss",
    "HeightScaleBias",
    "Padding_TintIdx",
];

/// A missing base layer is the engine's default layer (WOR-1421, read from
/// the game executable): white diffuse, no specular, no gloss, palette tint
/// 0. It keeps the weight that the blend map gives it and its own images (the
/// empty-slot images). The words are those the engine's packer gives.
#[test]
fn a_missing_base_layer_is_the_engines_default_layer() {
    use starbreaker_shadergraph::graph::Kind;
    use starbreaker_shadergraph::variant::Binding;
    let table = layer_blend_table();
    let values = layer_blend_values(&["BaseLayer3", "BaseLayer4", "WearLayer3", "WearLayer4"]);
    let b = TableBinding::new(&table, &values);
    let word = |k: usize, w: &str| b.value(Kind::I, &format!("{BLOCK}layerDefinition[{k}].{w}"));
    // The words of 0x14060cca0 for the empty entry over the default parameters.
    let expected: [u32; 8] = [
        0xFFFF_FF80,                                   // diffuse 1 (sqrt 1), detail diffuse 0.5
        0x0000_0080,                                   // specular 0, detail bump 0.5
        (0x3C00 << 16) | 0x3C00,                       // tiling 1, detail tiling 1 (halves)
        0x0000_FF00,                                   // gloss 0, SSS 0, falloff 1, shading model 0
        0xFFFF_FF80,                                   // wear diffuse 1, detail gloss 0.5
        0,                                             // wear specular 0, wear gloss 0
        0x3C00 << 16,                                  // height scale 1, height bias 0
        0,                                             // palette tint 0
    ];
    for k in [0, 1] {
        for (w, e) in LAYER_WORDS.iter().zip(expected) {
            assert_eq!(word(k, w), Some(e), "layer {k} {w}");
        }
    }
    assert_ne!(word(2, "DiffRGB_DetailDiff"), word(0, "DiffRGB_DetailDiff"));
    // The engine does not change the blend map for a missing layer.
    for c in 0..3 {
        assert_eq!(b.constant_channel("BlendMap", c), None);
    }
    // A default layer reads its own images.
    assert_eq!(b.value(Kind::I, &format!("{BLOCK}baseTexIDs.x")), Some(0));
    assert_eq!(b.value(Kind::I, &format!("{BLOCK}baseTexIDs.y")), Some(0x0101_0101));
    assert_eq!(b.value(Kind::I, &format!("{BLOCK}baseTexIDs.z")), Some(2 * 0x0101_0101));
    // A missing wear layer is the packed base layer of its index.
    assert_eq!(b.value(Kind::I, &format!("{BLOCK}wearTexIDs.x")), Some(0));
    assert_eq!(word(4, "Padding_TintIdx"), word(0, "Padding_TintIdx"));
    let copied = b.copied_layers();
    assert_eq!(copied["BaseLayer1"], "BaseLayer1");
    assert_eq!(copied["WearLayer2"], "BaseLayer2");
    assert!(!copied.contains_key("BaseLayer4"));
}

/// A material with no layer (the Hyun quantum drive `SubMtl19`, WOR-1403) or
/// only a wear layer has a value for every word: the default layers and the
/// wear layers that copy them (WOR-1421).
#[test]
fn a_material_without_base_layers_has_every_layer_word() {
    use starbreaker_shadergraph::graph::Kind;
    use starbreaker_shadergraph::variant::Binding;
    let table = layer_blend_table();
    for names in [&[][..], &["WearLayer1"][..]] {
        let values = layer_blend_values(names);
        let b = TableBinding::new(&table, &values);
        // The test values of a layer that is there have only some sources.
        for k in (0..8).filter(|&k| !names.contains(&table.layer_names[k].as_str())) {
            for w in LAYER_WORDS {
                assert!(b.value(Kind::I, &format!("{BLOCK}layerDefinition[{k}].{w}")).is_some(), "{names:?} layer {k} {w}");
            }
        }
        // The wear layer that the material has keeps its own words.
        if !names.is_empty() {
            let word = |k: usize| b.value(Kind::I, &format!("{BLOCK}layerDefinition[{k}].DiffRGB_DetailDiff"));
            assert_ne!(word(4), word(0));
        }
    }
}

/// A default layer has the images of a layer with empty slots: the engine
/// finds no texture and reads index 0, as for an empty slot (WOR-1421). A
/// missing wear layer reads the images of its base layer, so it gets none.
#[test]
fn a_default_layer_has_the_images_of_empty_slots() {
    use super::textures::{EmptySlot, material_textures};
    let table = layer_blend_table();
    let record = serde_json::json!({"layer_manifest": [{"name": "WearLayer1", "texture_slots": []}]});
    let mut slot = |_: &str| EmptySlot::Unknown("no engine slot".to_owned());
    let t = material_textures(&table, &record, &mut |_| unreachable!("no slot has a file"), &mut slot);
    for (suffix, rule) in &table.layer_textures {
        let absent = rule.absent.as_ref().unwrap().channels;
        for layer in ["BaseLayer1", "BaseLayer2", "BaseLayer3", "BaseLayer4", "WearLayer1"] {
            assert_eq!(t.constants[&format!("{layer}_{suffix}")], absent, "{layer}_{suffix}");
        }
        assert!(!t.constants.contains_key(&format!("WearLayer2_{suffix}")));
    }
}

/// The report names each missing layer that the graph reads by an assumed
/// rule. The engine's rule for a missing layer is not an assumption, so the
/// `LayerBlend_V2` table names none (WOR-1421; before, WOR-923).
#[test]
fn the_report_names_no_missing_layer_that_the_engine_fills() {
    let table = layer_blend_table();
    let values = layer_blend_values(&["BaseLayer3", "BaseLayer4"]);
    let mut variant = screen_variant(1.0);
    variant.structural.insert(format!("{BLOCK}baseTexIDs.x"), 0);
    variant.structural.insert(format!("{BLOCK}layerDefinition[6].Padding_TintIdx[0:2]"), 0);
    let read = super::missing_layers_read(&table, &values, &variant);
    assert!(read.is_empty(), "{read:?}");
}

/// A `HardSurface` layer that the material does not have gets 8 zero words:
/// the engine zeroes the slot and packs it only for a layer of the material
/// (WOR-2705, read from the game executable). The rule is the engine's, so
/// the report names no such layer.
#[test]
fn a_missing_hard_surface_layer_has_zero_words() {
    use starbreaker_shadergraph::graph::Kind;
    use starbreaker_shadergraph::variant::Binding;
    let tables = starbreaker_shadergraph::binding::tables().unwrap();
    let table = tables.into_iter().find(|t| t.family == "HardSurface").unwrap();
    let values = layer_blend_values(&["Primary"]);
    let b = TableBinding::new(&table, &values);
    for layer in ["Wear", "Secondary"] {
        for w in LAYER_WORDS {
            assert_eq!(b.value(Kind::I, &format!("PER_MATERIAL.{layer}.{w}")), Some(0), "{layer} {w}");
        }
    }
    assert_ne!(b.value(Kind::I, "PER_MATERIAL.Primary.DiffRGB_DetailDiff"), Some(0));
    let mut variant = screen_variant(1.0);
    variant.structural.insert("PER_MATERIAL.Wear.Padding_TintIdx[0:2]".to_owned(), 0);
    let read = super::missing_layers_read(&table, &values, &variant);
    assert!(read.is_empty(), "{read:?}");
}

/// A material whose missing layer makes a texture channel a constant has
/// another variant key than one where the channel is read.
#[test]
fn a_constant_channel_changes_the_variant_key() {
    let read = screen_variant(1.0);
    let mut constant = screen_variant(1.0);
    constant.constant_channels.insert("BlendMap.0".to_owned(), 0);
    assert_ne!(read.key("spirv"), constant.key("spirv"));
}

/// The `missing_layers` rule of a table names layers of the table and has
/// a note that starts with "assumed" or "engine". A rule that copies no
/// layer needs the table's `default_layer`, whose note starts with "engine".
#[test]
fn a_missing_layer_rule_is_checked() {
    let rule = |layer: &str, copy: &str, note: &str, default: &str| {
        format!(
            r#"{{"family": "F", "gbuffer_entry": "PS", "material_block": "M.", "stage_input_prefix": "in.", "view_prefixes": [],
            "layer_array": "layers", "layer_names": ["A", "B"], {default}
            "missing_layers": {{"{layer}": {{"copy": [{copy}], "why": "{note}"}}}}}}"#
        )
    };
    let default = |note: &str| format!(r#""default_layer": {{"sources": {{"layer.TintColor": [1.0]}}, "engine": "{note}"}},"#);
    Table::parse(&rule("A", r#""B""#, "assumed: B", "")).unwrap();
    Table::parse(&rule("A", r#""B""#, "engine: B", "")).unwrap();
    assert!(Table::parse(&rule("A", r#""C""#, "assumed: C", "")).is_err());
    assert!(Table::parse(&rule("A", r#""B""#, "B", "")).is_err());
    Table::parse(&rule("A", "", "engine: default", &default("engine: here"))).unwrap();
    assert!(Table::parse(&rule("A", "", "engine: default", "")).is_err());
    assert!(Table::parse(&rule("A", "", "engine: default", &default("here"))).is_err());
}

/// Standard, clear coat and cloth models mix as the largest of them; any
/// other two types do not mix (WOR-932, WOR-934).
#[test]
fn lighting_types_of_a_per_pixel_model_mix_as_cloth_then_clear_coat() {
    use starbreaker_shadergraph::LightingType::{ClearCoat, Cloth, Glass, Skin, Standard};
    let mix = super::mixed_lighting_type;
    assert_eq!(mix(&[Standard, Standard]), Some(Standard));
    assert_eq!(mix(&[Skin, Skin]), Some(Skin));
    assert_eq!(mix(&[Standard, ClearCoat]), Some(ClearCoat));
    assert_eq!(mix(&[Standard, Cloth]), Some(Cloth));
    assert_eq!(mix(&[Standard, Standard, Cloth, ClearCoat]), Some(Cloth));
    assert_eq!(mix(&[Standard, Skin]), None);
    assert_eq!(mix(&[ClearCoat, Glass]), None);
    assert_eq!(mix(&[]), None);
}

/// The texture rules of the `.ext` file: `DependencySet` adds the flag when
/// the material has the texture, `DependencyReset` removes it when the
/// material does not. The slot of a texture is that of the binding table, by
/// the texture of the source that names it. A rule whose texture is in no
/// slot, or in two slots, changes nothing.
#[test]
fn the_texture_rules_of_the_flag_file_set_and_clear_flags() {
    use starbreaker_shadercache::Dependency;
    let rule = |flag: &str, texture: &str, set: bool| Dependency { flag: flag.into(), texture: texture.into(), set };
    let rules = [
        rule("NORMAL_MAP", "Normal", true),
        rule("POM", "Normal", false),
        rule("BLEND_MAP", "Opacity", true),
        rule("GLOW", "Custom5", false),
        rule("TWO", "Twice", false),
    ];
    let textures: BTreeMap<String, String> = [
        ("normalMapTexture", "Normal"),
        ("BlendMapTexture", "Opacity"),
        ("AnimGlowPulse", "Custom5"),
        ("A", "Twice"),
        ("B", "Twice"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect();
    let slot = |name: &str| match name {
        "normalMapTexture" => Some("TexSlot2".to_owned()),
        "BlendMapTexture" => Some("TexSlot12".to_owned()),
        "A" => Some("TexSlot5".to_owned()),
        "B" => Some("TexSlot6".to_owned()),
        _ => None,
    };
    let flags = |list: &[&str]| list.iter().map(|f| f.to_string()).collect::<Vec<_>>();
    // No normal map: POM is cleared. A blend map: BLEND_MAP is set. GLOW's
    // texture has no slot in the table and TWO's has two: both stay.
    let with = |slots: &'static [&str]| move |s: &str| slots.contains(&s);
    assert_eq!(
        engine_flags(flags(&["POM", "GLOW", "TWO"]), &rules, &textures, slot, with(&["TexSlot12"])),
        flags(&["GLOW", "TWO", "BLEND_MAP"])
    );
    // A normal map: NORMAL_MAP is set and POM stays.
    assert_eq!(engine_flags(flags(&["POM"]), &rules, &textures, slot, with(&["TexSlot2"])), flags(&["POM", "NORMAL_MAP"]));
}

#[test]
fn engine_images_have_one_data_root_and_keep_engine_paths() {
    assert_eq!(super::engine_output_path("Data/Textures/synthetic.dds", false), "Data/Textures/synthetic.png");
    assert_eq!(super::engine_output_path("data\\Textures\\synthetic.dds", true), "Data/Textures/synthetic_atlas.png");
    assert_eq!(super::engine_output_path("Engine/Textures/synthetic.dds", false), "Data/Engine/Textures/synthetic.png");
}

#[test]
fn an_image_with_an_input_but_no_size_is_not_an_absent_slot() {
    let table = Table::parse(include_str!("../../../starbreaker-shadergraph/data/Cloth.json")).unwrap();
    // A virtual input is bound but has no static image size.
    let record = serde_json::json!({"texture_slots": [{"slot": "TexSlot1", "source_path": "$RenderToTexture"}]});
    let textures = super::textures::textures_no_slot(&table, &record, &mut |_| unreachable!());
    assert!(textures.inputs.contains_key("diffuseMap"));
    let reason = super::with_size_reason("input without a value: size(diffuseMap).x".into(), &textures);
    assert!(reason.contains("has an input but no image size"), "{reason}");
    let empty = super::MaterialTextures::default();
    assert!(super::with_size_reason("input without a value: size(diffuseMap).x".into(), &empty).contains("no slot"));
}

#[test]
fn a_failed_material_load_keeps_the_path_and_parse_reason() {
    let (p4k, dir) = game_and_root("material-reason", b"not a material");
    let missing = crate::pipeline::load_mtl_with_reason(&p4k, "Data/missing.mtl").err().unwrap();
    assert!(missing.contains("Data/missing.mtl") && missing.contains("not in the game data"));
    let path = r"Engine\ShaderCache_Vulkan.pak";
    let malformed = crate::pipeline::load_mtl_with_reason(&p4k, path).err().unwrap();
    assert!(malformed.starts_with(path) && malformed.len() > path.len() + 2);
    assert!(crate::pipeline::try_load_mtl(&p4k, path).is_none());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_always_discarding_forward_shader_needs_no_colour_target() {
    use starbreaker_shadergraph::binding::Blend;
    // Synthetic SPIR-V: Shader capability, Fragment main with OriginUpperLeft,
    // void function containing one label and OpKill. No output variables.
    let words = [
        0x07230203u32, 0x00010000, 0, 5, 0,
        0x00020011, 1, 0x0003000e, 0, 1,
        0x0005000f, 4, 3, 0x6e69616d, 0, 0x00030010, 3, 7,
        0x00020013, 1, 0x00030021, 2, 1,
        0x00050036, 1, 3, 0, 2, 0x000200f8, 4, 0x000100fc, 0x00010038,
    ];
    let spirv: Vec<u8> = words.into_iter().flat_map(u32::to_le_bytes).collect();
    for blend in [Blend::Alpha, Blend::DualSource] {
        let translated = super::translate_spirv(&spirv, Some(blend), None, &Default::default()).unwrap();
        let (discard, colour) = translated.roots.split_last().unwrap();
        assert_eq!(translated.graph.const_bits(*discard), Some(1));
        assert_eq!(colour.len(), if blend == Blend::DualSource { 8 } else { 4 });
        assert!(colour.iter().all(|&n| translated.graph.const_bits(n) == Some(0.0f32.to_bits())));
    }
}

#[test]
fn a_family_whose_source_does_not_decode_names_the_decode_error() {
    // WOR-1462: the family bin is of a shader cache version that the decoder
    // does not know (WOR-1455). The refusal of each parameter that the
    // material file does not author must name that, not only the input.
    let why = "shader bin cache version 0x00c84d0c is not supported";
    let decode = |_: &str| Err(why.to_owned());
    let error = super::select::family_defaults("HairPBR", &decode, &BTreeSet::new()).unwrap_err();
    assert_eq!(error, format!("the HairPBR shader source does not decode: {why}"));
    let input = "not supported: input without a value: PER_MATERIAL.TattooMirror";
    assert_eq!(super::with_source_reason(input.into(), Some(error.clone())), format!("{input} ({error})"));
    let texture = "texture without a file: diffuseMap (the slot is empty)";
    assert_eq!(super::with_source_reason(texture.into(), Some(error.clone())), format!("{texture} ({error})"));
    // Another refusal, and any refusal of a family whose source walks, keep their reason.
    let other = "the lighting model is not a constant";
    assert_eq!(super::with_source_reason(other.into(), Some(error)), other);
    assert_eq!(super::with_source_reason(input.into(), None), input);
}

/// The selected pass has zero emission with a resolved empty binding.
#[test]
fn display_screen_authored_empty_emissive_slot_keeps_translation() {
    let tables = starbreaker_shadergraph::binding::tables().unwrap();
    let screen = tables.iter().find(|t| t.family == "DisplayScreen").unwrap();
    let mut variant = screen_variant(0.5);
    let zero = variant.graph.float(0.0);
    variant.roots[12..15].fill(zero);
    let material = mtl(r#"<Material Shader="DisplayScreen" Glow="0.5"/>"#);
    let sub = &material.materials[0];
    assert_eq!(super::screen_emission(screen, &variant, sub, &[]).unwrap(), None);
    assert!(super::screen_emission(screen, &variant, sub, &["%EMISSIVE_MAP".into()]).is_err());
}

/// Replays the authored blank controls from the live archive when supplied.
#[test]
fn display_screen_live_blank_controls_keep_the_translated_surface() {
    use starbreaker_p4k::MappedP4k;
    let Some(path) = std::env::var_os("STARBREAKER_TEST_P4K") else { return };
    let p4k = MappedP4k::open(path).unwrap();
    let file = super::load_material_file(&p4k, "Materials/vehicles/manufacturer/ORIG/orig_int_master_01.mtl").unwrap();
    let sub = &file.materials[41];
    assert_eq!(sub.name, "screen_blank");
    assert_eq!(sub.glow, 0.07);
    let mut graphs = super::ShaderGraphs::open(&p4k, None).unwrap();
    let table = graphs.shared.table(sub).unwrap();
    let prepared = graphs.prepare(table, sub).unwrap();
    assert_eq!(prepared.selected.colour.entry, "DisplayScreenZPassPS");
    let graph = graphs.material_graph(&p4k, sub).unwrap();
    assert!(graph["variant_key"].is_string());
    assert!(graph["textures"].get("emissiveTexture").is_none());
}

/// The mining head's render target screen has no authored Glow: its graph
/// stays, and the missing glow applies to an object with a UI only (WOR-2761).
#[test]
fn display_screen_live_render_target_with_no_glow_keeps_the_graph_for_an_object_with_no_ui() {
    use starbreaker_p4k::MappedP4k;
    let Some(path) = std::env::var_os("STARBREAKER_TEST_P4K") else { return };
    let p4k = MappedP4k::open(path).unwrap();
    let file = super::load_material_file(&p4k, "Objects/Spaceships/Weapons/THCN/thcn_min_hed_s1_1.mtl").unwrap();
    let sub = &file.materials[6];
    assert_eq!((sub.name.as_str(), sub.glow), ("screen", 0.0));
    let graph = super::ShaderGraphs::open(&p4k, None).unwrap().material_graph(&p4k, sub).unwrap();
    assert!(graph["variant_key"].is_string());
    assert_eq!(graph[super::missing_data::UI_SIDECAR_FIELD]["cause"], "runtime_value");
}
