//! Validator of the `UIMesh` lit smoothness against the user's own game data
//! (AGENTS.md: a value from game data needs a check against live data).
//!
//! `data/UIMesh.json` gives the smoothness of the default surface layer
//! (`lit.roles.constants.smoothness`) because the value folds into the light
//! code. Each lit `UIMesh` pixel shader holds it as the GGX alpha squared,
//! `(1 - smoothness)^4`. This test reads that constant from each lit shader
//! and checks it against the table.
//!
//! Gated on `Data.p4k`: set `SC_DATA_P4K` to its path. Skips when absent.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use starbreaker_shadercache::{ShaderPak, Stage};
use starbreaker_shadergraph::Module;
use starbreaker_shadergraph::binding::tables;
use starbreaker_shadergraph::module::{Const, Type};

/// The resource of the tiled light loop: a shader that reads it has the GGX code.
const LIGHT_LOOP: &str = "TileLightIndices";

/// The float constants of `module`.
fn floats(module: &Module) -> impl Iterator<Item = f32> + '_ {
    (0..module.bound).filter_map(|id| match module.constant(id)? {
        (ty, Const::Bits(bits)) if matches!(module.ty(*ty), Ok(Type::Float { width: 32 })) => Some(f32::from_bits(*bits)),
        _ => None,
    })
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
    let smoothness = rule.roles.constants.smoothness.as_ref().expect("UIMesh has a constant smoothness").value;
    let entries: BTreeSet<&str> = table.forward.iter().map(|p| p.entry.as_str()).collect();
    // The table value has 4 decimals.
    let tolerance = 0.5e-4;
    let alpha2 = (1.0 - smoothness).powi(4);

    let pak = ShaderPak::open_in_p4k(&path).unwrap();
    let mut seen = BTreeSet::new();
    let (mut lit, mut found) = (0usize, BTreeMap::<u32, usize>::new());
    let mut missing = Vec::new();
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
        // The GGX alpha squared of a smoothness near the table value: the
        // window holds the alpha squared of each smoothness from 0.80 to 0.95.
        let near: Vec<f32> = floats(&module).filter(|&c| (0.05f32.powi(4)..=0.20f32.powi(4)).contains(&c)).collect();
        for &c in &near {
            *found.entry(c.to_bits()).or_default() += 1;
        }
        if !near.iter().any(|&c| (1.0 - c.powf(0.25) - smoothness).abs() <= tolerance) {
            missing.push(perm.entry.clone());
        }
    }
    let found: Vec<(f32, usize)> = found.into_iter().map(|(b, n)| (f32::from_bits(b), n)).collect();
    eprintln!("{lit} lit UIMesh pixel shaders; expected alpha^2 {alpha2}; constants in the window: {found:?}");
    assert!(lit > 0, "no lit UIMesh pixel shader in {}", path.display());
    assert!(missing.is_empty(), "{} of {lit} lit shaders have no GGX constant for smoothness {smoothness}", missing.len());
    // No other smoothness: each constant in the window is the table's one.
    for (c, n) in &found {
        let s = 1.0 - c.powf(0.25);
        assert!((s - smoothness).abs() <= tolerance, "{n} lit shaders have the constant {c} (smoothness {s}), not {smoothness}");
    }
}
