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
//! test also requires static UV bindings. Animated UVs must give the named
//! matrix refusal, even when the pixel shader clips at the current opacity.
//!
//! Each exported graph is evaluated with the material's own values, random
//! texture reads and mesh values. Gated on `Data.p4k`, found as the CLI finds it
//! (`starbreaker_common::discover::find_p4k`). Skips when absent.

use std::collections::BTreeMap;

use starbreaker_3d::mtl::SubMaterial;
use starbreaker_3d::shader_graph::{ShaderGraphs, load_material_file, texture_matrix};
use starbreaker_p4k::MappedP4k;
use starbreaker_shadergraph::difftest::RandomInputs;
use starbreaker_shadergraph::graph::{Inputs, Kind, TexRead};
use starbreaker_shadergraph::variant::Variant;

const CONSOLE: &str =
    "Data/Objects/buildingsets/human/lowtech/charlie/int/prop/textures/uee_lawless_prop_computerconsole_small_02_on.mtl";

/// The material's own value for each live leaf; random values in 0..1 for
/// the mesh and the view (a vertex colour is a unorm value); texture reads
/// in 0..1, with the alpha `alpha` if given.
struct Material<'a> {
    variant: &'a Variant,
    random: RandomInputs,
    alpha: Option<f32>,
    seed: u32,
}

impl Inputs for Material<'_> {
    fn leaf(&mut self, kind: Kind, name: &str) -> u32 {
        match self.variant.live.get(name).and_then(|v| v.value) {
            Some(value) => value.to_bits(),
            None if kind == Kind::F => (f32::from_bits(self.random.leaf(kind, name) >> 9 | 0x3f80_0000) - 1.0).to_bits(),
            None => self.random.leaf(kind, name),
        }
    }

    fn texture(&mut self, read: &TexRead, coords: &[f32], extra: Option<f32>) -> [f32; 4] {
        let raw = self.random.texture(read, coords, extra);
        self.seed = self.seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let unit = |x: f32, k: u32| (x.abs() + (self.seed >> k) as f32 / 65536.0).fract();
        [unit(raw[0], 8), unit(raw[1], 10), unit(raw[2], 12), self.alpha.unwrap_or_else(|| unit(raw[3], 14))]
    }
}

/// The alpha and the discard of the variant (its last two roots) at `seed`.
fn alpha_and_discard(variant: &Variant, seed: u64, alpha: Option<f32>) -> (f32, bool) {
    let [.., a, d] = variant.roots[..] else { panic!("a forward pass has an alpha and a discard root") };
    let mut inputs = Material { variant, random: RandomInputs { seed }, alpha, seed: seed as u32 };
    let v = variant.graph.evaluate(&[a, d], &mut inputs);
    (f32::from_bits(v[0]), v[1] != 0)
}

/// Classify the fixture from the authored modes, independently of the matrix
/// producer. Modes 2/3 are continuous/oscillating rotation and scrolling/jitter
/// movement in the engine. These need frame time (see the fixture notes).
fn animated_diffuse(sub: &SubMaterial) -> bool {
    sub.authored_textures.iter().filter(|t| t.slot == "TexSlot1")
        .flat_map(|t| &t.child_blocks).filter(|b| b.tag == "TexMod")
        .flat_map(|b| &b.attributes).any(|a| {
            matches!(a.name.as_str(), "TexMod_RotateType" | "TexMod_UOscillatorType" | "TexMod_VOscillatorType")
                && matches!(a.value.as_str(), "2" | "3")
        })
}

/// A refused UV is not a graph. Check the named refusal and its authored
/// cause; arbitrary errors or missing static matrices do not pass this test.
fn assert_animated_refusal(sub: &SubMaterial, reason: &str) {
    assert!(animated_diffuse(sub), "{}: unexpected refusal: {reason}", sub.name);
    let texture = sub.authored_textures.iter().find(|t| t.slot == "TexSlot1");
    assert!(texture_matrix(texture).is_none(), "{}: animated diffuse matrix became static", sub.name);
    assert_eq!(reason, "the vertex stage binds the pixel input in.var.TEXCOORD0.x for PER_MATERIAL.MatDiffuseTCMatrix[3].w, but its material attribute has no value");
}

fn p4k() -> Option<MappedP4k> {
    let Ok(found) = starbreaker_common::discover::find_p4k() else {
        eprintln!("skipping: no Data.p4k installed");
        return None;
    };
    Some(MappedP4k::open(found.path).expect("open p4k"))
}

/// Each `Illum` submaterial that is not a decal and has `Opacity < 1` and
/// `Opacity <= AlphaTest` (the fixture, extracted from the LIVE data of
/// 4 Dec 2026: see its notes) either exports with static UVs or refuses its
/// animated diffuse matrix. Each exported graph discards each pixel where the
/// diffuse alpha is below 1. With `Opacity < AlphaTest` it discards each
/// pixel. With `Opacity == AlphaTest` and a diffuse alpha of 1 the game keeps
/// the pixel (`clip` keeps 0), so that case is not checked. The test also
/// checks that each row still fits the rule in the data at hand. `None`: the
/// file has one material with no name.
#[test]
fn illum_opacity_fixture_exports_static_uvs_and_refuses_animated_uvs() {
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
        match graphs.variant(sub, false, BTreeMap::new(), sizes) {
            Err(e) => {
                assert_animated_refusal(sub, &e);
                refused += 1;
            },
            Ok(v) => {
                assert!(!animated_diffuse(sub), "{file} {name}: animated UV exported without a binding");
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
    assert_eq!((exported, refused), (82, 49), "fixture UV classes changed; see its provenance notes");
    assert!(wrong.is_empty(), "{} of {} rows:\n{}", wrong.len(), rows.len(), wrong.join("\n"));
}

#[test]
fn console_layers_refuse_animated_uvs_with_or_without_alpha_test() {
    let Some(p4k) = p4k() else { return };
    let mtl = load_material_file(&p4k, CONSOLE).expect("the console material loads");
    let mut graphs = ShaderGraphs::open(&p4k, None).expect("the shader cache opens");
    let mut variant = |name: &str| {
        let sub = mtl.materials.iter().find(|s| s.name == name).unwrap_or_else(|| panic!("{name} is in the file"));
        assert_eq!(sub.shader, "Illum", "{name}");
        let sizes = graphs.material_texture_sizes(&p4k, sub);
        (sub, graphs.variant(sub, false, BTreeMap::new(), sizes))
    };
    for name in ["SubMtl7", "SubMtl8", "Screen Effects"] {
        let (sub, result) = variant(name);
        let reason = result.err().unwrap_or_else(|| panic!("{name}: animated UV exported"));
        assert_animated_refusal(sub, &reason);
    }
    let (sub, _) = variant("Screen Effects");
    assert_eq!(sub.alpha_test, 0.0, "the no-alpha-test case remains covered");
}
