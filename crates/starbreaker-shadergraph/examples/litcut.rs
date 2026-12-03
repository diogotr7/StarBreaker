//! The lit cut on the user's own game data: a sample of the distinct pixel
//! shaders of one entry point, translated with a light rule.
//!
//! ```text
//! cargo run -p starbreaker-shadergraph --example litcut -- <Data.p4k> <family> <entry> <sample> \
//!     [--sources <file with one light source per line>] [--vars]
//! ```
//!
//! For each shader: translated or not, with the reason; for the translated
//! ones, the number of live nodes and of live light leaves. `--vars` prints
//! the names of the resources of the sampled shaders (to write the rule).
//! Nothing is written to disk.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;

use starbreaker_shadercache::{ShaderPak, Stage};
use starbreaker_shadergraph::graph::Op;
use starbreaker_shadergraph::light::{LIGHT_PREFIX, LightRule};
use starbreaker_shadergraph::{Module, translate_lit};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [p4k, family, entry, sample, rest @ ..] = &args[..] else {
        return Err("usage: litcut <Data.p4k> <family> <entry> <sample> [--sources <file>] [--vars]".into());
    };
    let sample: usize = sample.parse()?;
    let mut rule = LightRule::default();
    let mut vars = false;
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--sources" => {
                let text = std::fs::read_to_string(it.next().ok_or("--sources needs a file")?)?;
                rule.sources = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from).collect();
            }
            "--vars" => vars = true,
            other => return Err(format!("unknown argument {other}").into()),
        }
    }
    let pak = ShaderPak::open_in_p4k(p4k)?;
    let perms: Vec<_> = pak.family(family).filter(|p| p.stage == Stage::Pixel && p.entry == *entry).collect();
    let step = (perms.len() / sample.max(1)).max(1);
    let mut seen = BTreeSet::new();
    let (mut names, mut reasons) = (BTreeSet::new(), BTreeMap::<String, usize>::new());
    let mut done = Vec::new();
    for perm in perms.iter().step_by(step) {
        let spirv = pak.read_spirv(perm)?;
        if !seen.insert(spirv.clone()) {
            continue;
        }
        let module = Module::parse(&spirv)?;
        if vars {
            names.extend(module.vars.keys().map(|&id| module.var_name(id)));
        }
        match translate_lit(&module, &rule) {
            Ok(t) => {
                let live = t.graph.live(&t.roots());
                let light = live
                    .iter()
                    .filter(|&&n| matches!(&t.graph.node(n).op, Op::Leaf(s) if s.starts_with(LIGHT_PREFIX)))
                    .count();
                done.push((live.len(), light));
            }
            Err(e) => *reasons.entry(e.to_string()).or_default() += 1,
        }
    }
    println!("{family} {entry}: {} permutations, {} distinct sampled, {} translated", perms.len(), seen.len(), done.len());
    for (why, n) in &reasons {
        println!("  refused x{n}: {why}");
    }
    if let (Some(min), Some(max)) = (done.iter().min(), done.iter().max()) {
        println!("  live nodes, light leaves: smallest {min:?}, largest {max:?}");
    }
    for name in names {
        println!("  var {name}");
    }
    Ok(())
}
