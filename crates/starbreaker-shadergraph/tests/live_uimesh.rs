//! Validator of the `UIMesh` lit smoothness against the user's own game data
//! (AGENTS.md: a value from game data needs a check against live data).
//!
//! `data/UIMesh.json` gives the smoothness of the default surface layer
//! (`lit.roles.constants.smoothness`) because the value folds into the light
//! code. In each lit `UIMesh` pixel shader the translator folds it to the GGX
//! alpha squared, `(1 - smoothness)^4`. This test translates each lit shader
//! with the table's light rule and checks that constant against the table.
//!
//! Gated on `Data.p4k`: set `SC_DATA_P4K` to its path. Skips when absent.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use starbreaker_shadercache::{ShaderPak, Stage};
use starbreaker_shadergraph::binding::tables;
use starbreaker_shadergraph::graph::Op;
use starbreaker_shadergraph::light::LightRule;
use starbreaker_shadergraph::module::{Const, Type};
use starbreaker_shadergraph::{Module, translate_lit};

/// The resource of the tiled light loop: a shader that reads it has the GGX code.
const LIGHT_LOOP: &str = "TileLightIndices";

/// The float constants that the shader itself has (not folded).
fn literals(module: &Module) -> BTreeSet<u32> {
    (0..module.bound)
        .filter_map(|id| match module.constant(id)? {
            (ty, Const::Bits(bits)) if matches!(module.ty(*ty), Ok(Type::Float { width: 32 })) => Some(*bits),
            _ => None,
        })
        .collect()
}

#[test]
fn the_uimesh_lit_smoothness_is_the_ggx_constant_of_the_game() {
    let Some(path) = std::env::var_os("SC_DATA_P4K").map(PathBuf::from).filter(|p| p.exists()) else {
        eprintln!("SC_DATA_P4K is not set or does not exist, skipping");
        return;
    };
    let tables = tables().unwrap();
    let table = tables.iter().find(|t| t.family == "UIMesh").unwrap();
    let rule = table.lit.as_ref().expect("UIMesh has a lit rule");
    let light = LightRule { sources: rule.light.clone() };
    let smoothness = rule.roles.constants.smoothness.as_ref().expect("UIMesh has a constant smoothness").value;
    let entries: BTreeSet<&str> = table.forward.iter().map(|p| p.entry.as_str()).collect();
    // The table value has 4 decimals.
    let tolerance = 0.5e-4;
    let smoothness_of = |alpha2: f32| 1.0 - alpha2.powf(0.25);
    // The GGX alpha squared of each smoothness from 0.80 to 0.95.
    let window = 0.05f32.powi(4)..=0.20f32.powi(4);

    let pak = ShaderPak::open_in_p4k(&path).unwrap();
    let mut seen = BTreeSet::new();
    let mut lit = 0usize;
    let mut found = BTreeMap::<(u32, bool), usize>::new();
    let mut missing = 0usize;
    for perm in pak.family("UIMesh").filter(|p| p.stage == Stage::Pixel && entries.contains(p.entry.as_str())) {
        let spirv = pak.read_spirv(perm).unwrap();
        if !seen.insert(spirv.clone()) {
            continue;
        }
        let module = Module::parse(&spirv).unwrap();
        if !module.vars.keys().any(|&id| module.var_name(id) == LIGHT_LOOP) {
            continue;
        }
        lit += 1;
        let t = translate_lit(&module, &light).unwrap_or_else(|e| panic!("{}: {e}", perm.entry));
        // The folded constants in the window. The GGX code is in the light
        // loop, which the outputs read only through opaque light leaves, so
        // each node of the graph counts. A constant that the shader itself has
        // is a literal of other code, not the fold.
        let literals = literals(&module);
        let folded: Vec<f32> = (0..t.graph.len() as u32)
            .filter_map(|n| match t.graph.node(n).op {
                Op::Const(bits) if !literals.contains(&bits) && window.contains(&f32::from_bits(bits)) => Some(bits),
                _ => None,
            })
            .collect::<BTreeSet<u32>>()
            .into_iter()
            .map(f32::from_bits)
            .collect();
        let Some(&alpha2) = folded.iter().find(|&&c| (smoothness_of(c) - smoothness).abs() <= tolerance) else {
            missing += 1;
            continue;
        };
        for &c in &folded {
            // No other smoothness: each other folded constant is the alpha
            // squared times a literal of the shader (the game has 0.75).
            let scaled = c == alpha2
                || literals.iter().any(|&k| ((alpha2 * f32::from_bits(k)) / c - 1.0).abs() <= 1e-5);
            *found.entry((c.to_bits(), scaled)).or_default() += 1;
        }
    }
    let found: Vec<(f32, bool, usize)> = found.into_iter().map(|((b, scaled), n)| (f32::from_bits(b), scaled, n)).collect();
    eprintln!("{lit} lit UIMesh pixel shaders; folded constants (value, alpha^2 times a literal, shaders): {found:?}");
    assert!(lit > 0, "no lit UIMesh pixel shader in {}", path.display());
    assert_eq!(missing, 0, "{missing} of {lit} lit shaders have no GGX alpha^2 for smoothness {smoothness}");
    for (c, scaled, n) in &found {
        assert!(scaled, "{n} lit shaders fold the constant {c} (smoothness {}), not {smoothness}", smoothness_of(*c));
    }
}
