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
//! These tests specialize the pixel shader alone. Pixel stage inputs stay
//! arbitrary; no vertex coordinate binding or static matrix is claimed. This
//! keeps clipping coverage for animated UVs that the export must refuse.
//! Exportability is checked separately in `tests/illum_transparent.rs`.
//!
//! Each graph is evaluated with the material's own values and random texture
//! reads and mesh values. Gated on `Data.p4k`, found as the CLI finds it
//! (`starbreaker_common::discover::find_p4k`). Skips when absent.

use super::{ShaderGraphs, load_material_file};
use crate::mtl::SubMaterial;
use starbreaker_shadergraph::binding::TableBinding;
use starbreaker_shadergraph::variant::{Variant, specialize};

#[path = "../../tests/common/illum_inputs.rs"]
mod illum_inputs;
use illum_inputs::{CONSOLE, alpha_and_discard, p4k};

/// Specialize only the pixel stage, with arbitrary pixel inputs. This is a
/// clipping test, not an exported graph: it does not bind the vertex stage or
/// suppress a vertex refusal. No TexMod or material value is changed.
fn pixel_variant(
    graphs: &mut ShaderGraphs,
    sub: &SubMaterial,
    sizes: std::collections::BTreeMap<String, (u32, u32)>,
) -> Result<Variant, String> {
    let table = graphs.shared.table(&sub.shader)?;
    let prepared = graphs.prepare(table, sub)?;
    let source = graphs.shared.opened()?;
    let translated = prepared.translated.as_ref().as_ref().map_err(String::clone)?;
    let mut values = graphs.shared.values(source, table, sub, false);
    values.texture_sizes = sizes;
    let binding = TableBinding::new(&graphs.shared.tables[table], &values);
    specialize(&translated.graph, &translated.roots, &binding).map_err(|e| e.to_string())
}


/// Each `Illum` submaterial that is not a decal and has `Opacity < 1` and
/// `Opacity <= AlphaTest` (the fixture, extracted from the LIVE data of
/// 4 Dec 2026: see its notes) has a graph that discards each pixel where the
/// diffuse alpha is below 1. With `Opacity < AlphaTest` it discards each
/// pixel. With `Opacity == AlphaTest` and a diffuse alpha of 1 the game keeps
/// the pixel (`clip` keeps 0), so that case is not checked. The test also
/// checks that each row still fits the rule in the data at hand. `None`: the
/// file has one material with no name.
#[test]
fn each_illum_pixel_shader_whose_opacity_is_at_most_its_alpha_test_draws_nothing() {
    let Some(p4k) = p4k() else { return };
    let fixture = include_str!("../../tests/fixtures/illum_opacity_at_most_alpha_test.tsv");
    let mut graphs = ShaderGraphs::open(&p4k, None).expect("the shader cache opens");
    let mut wrong = Vec::new();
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
        match pixel_variant(&mut graphs, sub, sizes) {
            Err(e) => wrong.push(format!("{file} {name}: no graph: {e}")),
            Ok(v) => {
                let alphas: &[Option<f32>] = if sub.opacity < sub.alpha_test { &[None, Some(1.0)] } else { &[None] };
                let drawn = (0..16).find(|&seed| alphas.iter().any(|&a| !alpha_and_discard(&v, seed, a).1));
                if let Some(seed) = drawn {
                    wrong.push(format!("{file} {name}: a pixel is drawn at seed {seed}"));
                }
            }
        }
    }
    assert_eq!(rows.len(), 131);
    assert!(wrong.is_empty(), "{} of {} rows:\n{}", wrong.len(), rows.len(), wrong.join("\n"));
}

#[test]
fn an_illum_pixel_shader_layer_whose_opacity_is_at_most_its_alpha_test_draws_nothing() {
    let Some(p4k) = p4k() else { return };
    let mtl = load_material_file(&p4k, CONSOLE).expect("the console material loads");
    let mut graphs = ShaderGraphs::open(&p4k, None).expect("the shader cache opens");
    let mut variant = |name: &str| {
        let sub = mtl.materials.iter().find(|s| s.name == name).unwrap_or_else(|| panic!("{name} is in the file"));
        assert_eq!(sub.shader, "Illum", "{name}");
        let sizes = graphs.material_texture_sizes(&p4k, sub);
        pixel_variant(&mut graphs, sub, sizes).unwrap_or_else(|e| panic!("{name}: {e}"))
    };
    for name in ["SubMtl7", "SubMtl8"] {
        let mut v = variant(name);
        for seed in 0..64 {
            // Also with a full diffuse alpha, which passes the first clip.
            for alpha in [None, Some(1.0)] {
                assert!(alpha_and_discard(&v, seed, alpha).1, "{name}: a pixel is drawn at seed {seed}, alpha {alpha:?}");
            }
        }
        // These are synthetic edits of the live inputs, not material data.
        // A currently clipped graph cannot discard the UV binding obligation:
        // the same graph can draw after the live controls change.
        v.live.get_mut("live:MatDifColor W").expect("opacity remains live").value = Some(1.0);
        v.live.get_mut("live:_TintOverWrite_Opacity_fAlphaRef_GlowFactor.z")
            .expect("alpha test remains live").value = Some(0.0);
        assert!(!alpha_and_discard(&v, 0, Some(1.0)).1, "{name}: live edits can expose the texture");
    }
    // No alpha test: the layer blends at its opacity times the diffuse alpha.
    let v = variant("Screen Effects");
    let opacity = mtl.materials.iter().find(|s| s.name == "Screen Effects").unwrap().opacity;
    for seed in 0..64 {
        assert_eq!(alpha_and_discard(&v, seed, Some(1.0)), (opacity, false), "Screen Effects at seed {seed}");
    }
}
