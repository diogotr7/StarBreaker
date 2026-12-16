//! The transparent forward pass of `Illum` on the user's own game data.
//!
//! The engine draws an `Illum` material with an opacity below 1 in its
//! transparent pass (`IlluminationPS`), not in the G-buffer. With an alpha
//! test that pass clips twice: `diffuseMap.a - AlphaTest` in
//! `GetMaterialAttribs`, then `diffuseMap.a * opacity * MatDifColor.a -
//! AlphaTest` in `frag_basic`. So `Opacity < AlphaTest` clips every pixel;
//! at equality a diffuse alpha of 1 can survive (`clip` keeps zero).
//! The console screen `uee_lawless_prop_computerconsole_small_02_on`
//! has two such layers (`SubMtl7` 0.2, `SubMtl8` 0.07, both `AlphaTest` 1)
//! and one with no alpha test that blends at its opacity (`Screen Effects`, 0.5).
//!
//! The pixel-stage tests in `src/shader_graph/illum_transparent_tests.rs`
//! check clipping for all 131 rows with arbitrary pixel inputs. This export
//! test also checks the UV bindings: a diffuse matrix that moves with time
//! reads the graph's `time` input (WOR-1111), and a jitter (a random offset)
//! gives the named refusal, even when the pixel shader clips at the current
//! opacity.
//!
//! Each exported graph is evaluated with the material's own values, random
//! texture reads and mesh values. Gated on `Data.p4k`, found as the CLI finds it
//! (`starbreaker_common::discover::find_p4k`). Skips when absent.

use std::collections::BTreeMap;

use starbreaker_3d::mtl::SubMaterial;
use starbreaker_3d::shader_graph::{ShaderGraphs, load_material_file, texture_matrix};
use starbreaker_shadergraph::graph::Op;
use starbreaker_shadergraph::time::TIME;
use starbreaker_shadergraph::variant::Variant;

#[path = "common/illum_inputs.rs"]
mod illum_inputs;
use illum_inputs::{CONSOLE, alpha_and_discard, p4k};

/// The authored `TexSlot1` modes with one of `values`, independently of the
/// matrix producer. `ETexModRotateType` 2/3 are constant/oscillated rotation;
/// `ETexModMoveType` 2 to 6 are constant, jitter, pan, stretch and stretch
/// repeat movement (IShader.h, `texmod.rs`).
fn diffuse_mode(sub: &SubMaterial, names: &[&str], values: &[&str]) -> bool {
    sub.authored_textures.iter().filter(|t| t.slot == "TexSlot1")
        .flat_map(|t| &t.child_blocks).filter(|b| b.tag == "TexMod")
        .flat_map(|b| &b.attributes).any(|a| names.contains(&a.name.as_str()) && values.contains(&a.value.as_str()))
}

/// The diffuse matrix moves with time (or by a random offset).
fn animated_diffuse(sub: &SubMaterial) -> bool {
    diffuse_mode(sub, &["TexMod_RotateType"], &["2", "3"])
        || diffuse_mode(sub, &["TexMod_UOscillatorType", "TexMod_VOscillatorType"], &["2", "3", "4", "5", "6"])
}

/// The diffuse matrix moves by a random offset (movement mode 3, jitter).
fn jitter_diffuse(sub: &SubMaterial) -> bool {
    diffuse_mode(sub, &["TexMod_UOscillatorType", "TexMod_VOscillatorType"], &["3"])
}

/// A refused UV is not a graph. Check the named refusal and its authored
/// cause; arbitrary errors or missing static matrices do not pass this test.
fn assert_jitter_refusal(sub: &SubMaterial, reason: &str) {
    assert!(jitter_diffuse(sub), "{}: unexpected refusal: {reason}", sub.name);
    let texture = sub.authored_textures.iter().find(|t| t.slot == "TexSlot1");
    let why = texture_matrix(texture).expect_err("animated diffuse matrix became static");
    assert!(why.starts_with("the texture matrix of TexSlot1 moves by a random offset: "), "{}: {why}", sub.name);
    assert_eq!(reason, format!("the vertex stage binds the pixel input in.var.TEXCOORD0.x for PER_MATERIAL.MatDiffuseTCMatrix[3].w: {why}"));
}

/// True if the graph reads the `time` input (a UV that moves with time).
fn reads_time(variant: &Variant) -> bool {
    variant.graph.live(&variant.roots).into_iter().any(|n| matches!(&variant.graph.node(n).op, Op::Leaf(name) if name == TIME))
}

/// Each `Illum` submaterial that is not a decal and has `Opacity < 1` and
/// `Opacity <= AlphaTest` (the fixture, extracted from the LIVE data of
/// 4 Dec 2026: see its notes) exports, its UV reading the `time` input when
/// its diffuse matrix moves, or refuses a jitter (a random UV offset, WOR-1111).
/// Each exported graph discards each pixel where the
/// diffuse alpha is below 1. With `Opacity < AlphaTest` it discards each
/// pixel. With `Opacity == AlphaTest` and a diffuse alpha of 1 the game keeps
/// the pixel (`clip` keeps 0), so that case is not checked. The test also
/// checks that each row still fits the rule in the data at hand. `None`: the
/// file has one material with no name.
#[test]
fn illum_opacity_fixture_exports_moving_uvs_and_refuses_random_uv_offsets() {
    let Some(p4k) = p4k() else { return };
    let fixture = include_str!("fixtures/illum_opacity_at_most_alpha_test.tsv");
    let mut graphs = ShaderGraphs::open(&p4k, None).expect("the shader cache opens");
    let mut wrong = Vec::new();
    let (mut exported, mut refused) = (0, 0);
    let rows: Vec<&str> = fixture.lines().filter(|l| !l.starts_with('#')).collect();
    for row in &rows {
        let [file, name, ..] = row.split('\t').collect::<Vec<_>>()[..] else { panic!("bad row {row}") };
        let Some(mtl) = load_material_file(&p4k, file) else {
            wrong.push(format!("{file}: does not load"));
            continue;
        };
        let one = (name == "None" && mtl.materials.len() == 1).then(|| &mtl.materials[0]);
        let Some(sub) = one.or_else(|| mtl.materials.iter().find(|s| s.name == name)) else {
            wrong.push(format!("{file} {name}: no such submaterial"));
            continue;
        };
        if sub.shader != "Illum" || !(sub.opacity < 1.0 && sub.opacity <= sub.alpha_test) {
            wrong.push(format!("{file} {name}: no longer Illum with Opacity < 1 and Opacity <= AlphaTest"));
            continue;
        }
        let sizes = graphs.material_texture_sizes(&p4k, sub);
        match graphs.variant(sub, false, BTreeMap::new(), sizes, BTreeMap::new()) {
            Err(e) => {
                assert_jitter_refusal(sub, &e);
                refused += 1;
            },
            Ok(v) => {
                assert!(!jitter_diffuse(sub), "{file} {name}: a random UV offset exported");
                assert_eq!(reads_time(&v.variant), animated_diffuse(sub), "{file} {name}: the UV reads the time only if it moves");
                exported += 1;
                let alphas: &[Option<f32>] = if sub.opacity < sub.alpha_test { &[None, Some(1.0)] } else { &[None] };
                let drawn = (0..16).find(|&seed| alphas.iter().any(|&a| !alpha_and_discard(&v.variant, seed, a).1));
                if let Some(seed) = drawn {
                    wrong.push(format!("{file} {name}: a pixel is drawn at seed {seed}"));
                }
            }
        }
    }
    assert_eq!(rows.len(), 131);
    assert_eq!((exported, refused), (127, 4), "fixture UV classes changed; see its provenance notes");
    assert!(wrong.is_empty(), "{} of {} rows:\n{}", wrong.len(), rows.len(), wrong.join("\n"));
}

#[test]
fn console_layers_with_animated_uvs_read_the_time_with_or_without_alpha_test() {
    let Some(p4k) = p4k() else { return };
    let mtl = load_material_file(&p4k, CONSOLE).expect("the console material loads");
    let mut graphs = ShaderGraphs::open(&p4k, None).expect("the shader cache opens");
    let mut variant = |name: &str| {
        let sub = mtl.materials.iter().find(|s| s.name == name).unwrap_or_else(|| panic!("{name} is in the file"));
        assert_eq!(sub.shader, "Illum", "{name}");
        let sizes = graphs.material_texture_sizes(&p4k, sub);
        (sub, graphs.variant(sub, false, BTreeMap::new(), sizes, BTreeMap::new()))
    };
    for name in ["SubMtl7", "SubMtl8", "Screen Effects"] {
        let (sub, result) = variant(name);
        let v = result.unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(animated_diffuse(sub) && !jitter_diffuse(sub), "{name}: the fixture layer scrolls or rotates");
        assert!(reads_time(&v.variant), "{name}: the moving UV reads the time");
    }
    let (sub, _) = variant("Screen Effects");
    assert_eq!(sub.alpha_test, 0.0, "the no-alpha-test case remains covered");
}
