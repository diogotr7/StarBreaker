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
//! `--dump` prints the linear split of the colour and the boundary of the
//! smallest translated shader (`cut.rs`); `--need <name>` (more than once)
//! takes the smallest one whose outputs read a source with `name` in its name.
//! `--roles <file>` runs the role and class rules of `tidy::lit` (a JSON
//! `Roles`) on each translated shader and counts the reasons it refuses.
//! Nothing is written to disk.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;

use starbreaker_shadercache::{ShaderPak, Stage};
use starbreaker_shadergraph::cut;
use starbreaker_shadergraph::graph::Op;
use starbreaker_shadergraph::tidy::lit;
use starbreaker_shadergraph::light::{LIGHT_PREFIX, LightRule};
use starbreaker_shadergraph::{Module, translate_lit};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [p4k, family, entry, sample, rest @ ..] = &args[..] else {
        return Err("usage: litcut <Data.p4k> <family> <entry> <sample> [--sources <file>] [--vars]".into());
    };
    let sample: usize = sample.parse()?;
    let mut rule = LightRule::default();
    let (mut vars, mut dump) = (false, false);
    let mut need: Vec<String> = Vec::new();
    let mut fail: Option<String> = None;
    let mut roles: Option<lit::Roles> = None;
    let mut fits = BTreeMap::<String, usize>::new();
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--sources" => {
                let text = std::fs::read_to_string(it.next().ok_or("--sources needs a file")?)?;
                rule.sources = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from).collect();
            }
            "--vars" => vars = true,
            "--roles" => roles = Some(serde_json::from_str(&std::fs::read_to_string(it.next().ok_or("--roles needs a file")?)?)?),
            "--dump" => dump = true,
            "--fail" => fail = Some(it.next().ok_or("--fail needs a text")?.clone()),
            "--need" => need.push(it.next().ok_or("--need needs a source name")?.clone()),
            other => return Err(format!("unknown argument {other}").into()),
        }
    }
    let pak = ShaderPak::open_in_p4k(p4k)?;
    let perms: Vec<_> = pak.family(family).filter(|p| p.stage == Stage::Pixel && p.entry == *entry).collect();
    let step = (perms.len() / sample.max(1)).max(1);
    let mut seen = BTreeSet::new();
    let (mut names, mut reasons) = (BTreeSet::new(), BTreeMap::<String, usize>::new());
    let mut done = Vec::new();
    let mut smallest: Option<(usize, starbreaker_shadergraph::Translation)> = None;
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
            Ok(mut t) => {
                if let Some(roles) = &roles {
                    let target = |t: &starbreaker_shadergraph::Translation, k: &str| {
                        t.outputs.iter().find(|(n, _)| n.ends_with(k)).map(|(_, v)| [v[0], v[1], v[2]])
                    };
                    let outcome = match target(&t, "SV_TARGET0") {
                        Some(colour) => {
                            let opacity = target(&t, "SV_TARGET1");
                            let witness = t.witness.clone();
                            match lit::lit(&mut t.graph, &rule, &witness, roles, colour, opacity) {
                                Ok(_) => "fits".to_owned(),
                                Err(e) => e,
                            }
                        }
                        None => "no colour target".to_owned(),
                    };
                    let wanted = fail.as_ref().is_none_or(|f| outcome.contains(f.as_str()));
                    *fits.entry(outcome).or_default() += 1;
                    if !wanted {
                        continue;
                    }
                }
                let live = t.graph.live(&t.roots());
                let light = live
                    .iter()
                    .filter(|&&n| matches!(&t.graph.node(n).op, Op::Leaf(s) if s.starts_with(LIGHT_PREFIX)))
                    .count();
                done.push((live.len(), light));
                let has = |name: &String| {
                    t.roots().iter().any(|&r| cut::sources(&t.graph, &t.witness, r).iter().any(|s| s.contains(name.as_str())))
                };
                if light > 0 && need.iter().all(has) && smallest.as_ref().is_none_or(|(n, _)| live.len() < *n) {
                    smallest = Some((live.len(), t));
                }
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
    for (outcome, n) in &fits {
        println!("  roles x{n}: {outcome}");
    }
    for name in names {
        println!("  var {name}");
    }
    if let Some((_, t)) = smallest.filter(|_| dump) {
        print_cut(t, &rule, roles.as_ref());
    }
    Ok(())
}

/// The sources of `n`, short: the leaf names without their components.
fn short(g: &starbreaker_shadergraph::graph::Graph, n: u32) -> String {
    let names: BTreeSet<String> = cut::sources(g, &Default::default(), n)
        .into_iter()
        .map(|s| {
            // Two name parts are enough to read: `ForwardShadowsDataCB.X.SunData[3]...` has 100 members.
            let s = s.trim_end_matches(|c: char| c == 'x' || c == 'y' || c == 'z' || c == 'w').trim_end_matches('.');
            let mut parts = s.splitn(3, '.');
            let head: Vec<&str> = parts.by_ref().take(2).collect();
            head.join(".").split('[').next().unwrap_or_default().to_owned()
        })
        .collect();
    names.into_iter().collect::<Vec<_>>().join(" ")
}

fn print_cut(mut t: starbreaker_shadergraph::Translation, rule: &LightRule, roles: Option<&lit::Roles>) {
    let colour: Vec<u32> = t.outputs.iter().find(|(k, _)| k.ends_with("SV_TARGET0")).map(|(_, v)| v[..3].to_vec()).unwrap_or_default();
    let lit = cut::lit_mask(&t.graph, rule);
    let parts = cut::split(&mut t.graph, &lit, &colour);
    for (c, part) in parts.iter().enumerate() {
        println!("== colour {c}: {} terms; rest <- {}", part.terms.len(), short(&t.graph, part.rest));
        for (&term, &coef) in &part.terms {
            let op = &t.graph.node(term).op;
            println!("   term n{term} {op:?}\n      lit <- {}\n      coef <- {}", short(&t.graph, term), short(&t.graph, coef));
            for &a in &t.graph.node(term).args {
                let bits = t.graph.const_bits(a).map(|b| f32::from_bits(b).to_string()).unwrap_or_default();
                println!("      arg n{a} {:?} {bits}", t.graph.node(a).op);
            }
        }
    }
    let boundary = cut::boundary(&t.graph, &lit, &t.witness, &colour);
    if let Some(roles) = roles {
        for (name, rules) in [("normal", &roles.normal), ("smoothness", &roles.smoothness), ("reflectance", &roles.reflectance)] {
            println!("== role {name}");
            for b in lit::role(&t.graph, &t.witness, &boundary, rules).unwrap_or_default() {
                let full: Vec<String> = cut::sources(&t.graph, &t.witness, b).into_iter().filter(|s| !s.starts_with("ForwardShadows")).collect();
                println!("   n{b} {:?} <- {}\n      = {}", t.graph.node(b).op, full.join(" "), expr(&t.graph, b, 4));
            }
        }
        return;
    }
    println!("== boundary");
    for b in boundary {
        println!("   n{b} {:?} <- {}", t.graph.node(b).op, short(&t.graph, b));
    }
}

/// The expression of `n`, `depth` levels deep.
fn expr(g: &starbreaker_shadergraph::graph::Graph, n: u32, depth: usize) -> String {
    let node = g.node(n);
    match &node.op {
        Op::Const(b) => return format!("{}", f32::from_bits(*b)),
        Op::Leaf(name) => return name.clone(),
        _ => {}
    }
    if depth == 0 {
        return format!("n{n}");
    }
    let args: Vec<String> = node.args.iter().map(|&a| expr(g, a, depth - 1)).collect();
    format!("{:?}({})", node.op, args.join(", "))
}
