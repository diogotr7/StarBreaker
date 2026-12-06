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
//! The example has no vertex binding: a `mesh:<attribute>` pattern fits
//! nothing here, so name the interpolator (`in.var.TEXCOORD4`) in the file.
//! `--neutral <file>` (lines `name=value`) sets the leaves whose name starts
//! with `name` to `value` before `tidy::lit::surface`, in place of the
//! values of a material.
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
    let mut neutral: Vec<(String, f32)> = Vec::new();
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
            "--neutral" => {
                let text = std::fs::read_to_string(it.next().ok_or("--neutral needs a file")?)?;
                for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
                    let (name, value) = line.split_once('=').ok_or("a neutral line is name=value")?;
                    neutral.push((name.trim().to_owned(), value.trim().parse()?));
                }
            }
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
                    let outcome = match target(&t, "SV_TARGET0") {
                        Some(colour) => {
                            let opacity = target(&t, "SV_TARGET1");
                            let witness = t.witness.clone();
                            match lit::cut(&mut t.graph, &rule, &witness, &BTreeMap::new(), roles, colour) {
                                Ok(c) => {
                                    let mut roots = c.roots();
                                    roots.extend(opacity.iter().flatten());
                                    let (mut g, fixed) = substitute(&t.graph, &roots, &neutral);
                                    let n = c.roots().len();
                                    let c = c.with_roots(&fixed[..n])?;
                                    let opacity = opacity.map(|_| [fixed[n], fixed[n + 1], fixed[n + 2]]);
                                    match lit::surface(&mut g, &c, &roles.behind, opacity) {
                                        Ok(_) => "fits".to_owned(),
                                        Err(e) => e,
                                    }
                                }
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
        print_cut(t, &rule, roles.as_ref(), &neutral)?;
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

fn print_cut(mut t: starbreaker_shadergraph::Translation, rule: &LightRule, roles: Option<&lit::Roles>, neutral: &[(String, f32)]) -> Result<(), Box<dyn Error>> {
    let colour = target(&t, "SV_TARGET0").ok_or("no RGB colour target for the cut dump")?;
    let lit = cut::lit_mask(&t.graph, rule);
    let parts = cut::split(&mut t.graph, &lit, &colour);
    for (c, part) in parts.iter().enumerate() {
        println!("== colour {c}: {} terms; rest <- {}", part.terms.len(), short(&t.graph, part.rest));
        for (&term, &coef) in &part.terms {
            let op = &t.graph.node(term).op;
            println!("   term n{term} {op:?}\n      lit <- {}\n      coef <- {}", short(&t.graph, term), short(&t.graph, coef));
            if roles.is_some() {
                println!("      term = {}\n      coef = {}", expr(&t.graph, term, 4), expr(&t.graph, coef, 6));
            }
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
            for b in lit::role(&t.graph, &t.witness, &BTreeMap::new(), &boundary, rules, &[]).unwrap_or_default() {
                let full: Vec<String> = cut::sources(&t.graph, &t.witness, b).into_iter().filter(|s| !s.starts_with("ForwardShadows")).collect();
                println!("   n{b} {:?} <- {}\n      = {}", t.graph.node(b).op, full.join(" "), expr(&t.graph, b, 4));
            }
        }
        let witness = t.witness.clone();
        match lit::cut(&mut t.graph, rule, &witness, &BTreeMap::new(), roles, [colour[0], colour[1], colour[2]]) {
            Ok(c) => {
                let g = &t.graph;
                println!("== cut: normal {:?}", c.normal.map(|n| expr(g, n, 2)));
                println!("   smoothness = {}", expr(g, c.smoothness, 4));
                println!("   reflectance = {:?}", c.reflectance.map(|n| expr(g, n, 3)));
                println!("   terms: diffuse {:?}, specular {:?}", c.diffuse.each_ref().map(Vec::len), c.specular.each_ref().map(Vec::len));
            }
            Err(e) => {
                println!("== cut: {e}");
                let lit = cut::lit_mask(&t.graph, rule);
                let b = cut::boundary(&t.graph, &lit, &t.witness, &colour);
                let base = lit::role(&t.graph, &t.witness, &BTreeMap::new(), &b, &roles.smoothness, &[]).unwrap_or_default();
                if let Some(s) = lit::scalar_role(&t.graph, &BTreeMap::new(), &roles.smoothness, &base) {
                    println!("   smoothness n{s} = {}", expr(&t.graph, s, 5));
                }
                for &x in &base {
                    println!("   base n{x} = {}", expr(&t.graph, x, 7));
                }
            }
        }
        println!("== boundary values with MatSpecColor.x");
        for &b in &boundary {
            let src = cut::sources(&t.graph, &t.witness, b);
            if src.iter().any(|s| s.ends_with("MatSpecColor.x")) {
                println!("   n{b} = {}", expr(&t.graph, b, 4));
            }
        }
        let (mut g, rest) = substitute(&t.graph, &[parts[0].rest], neutral);
        let behind = cut::lit_mask(&g, &LightRule { sources: roles.behind.clone() });
        let back = cut::split(&mut g, &behind, &rest).remove(0);
        println!("== behind, colour 0: {} terms", back.terms.len());
        for (&term, &coef) in &back.terms {
            println!("   term n{term} = {}\n      coef <- {}\n      coef = {}", expr(&g, term, 5), short(&g, coef), expr(&g, coef, 4));
        }
        return Ok(());
    }
    println!("== boundary");
    for b in boundary {
        println!("   n{b} {:?} <- {}", t.graph.node(b).op, short(&t.graph, b));
    }
    Ok(())
}

/// The RGB values of a named render target, shared by role checks and dumps.
fn target(t: &starbreaker_shadergraph::Translation, semantic: &str) -> Option<[u32; 3]> {
    t.outputs
        .iter()
        .find(|(name, _)| name.rsplit('.').next().is_some_and(|name| name.eq_ignore_ascii_case(semantic)))
        .and_then(|(_, v)| match v.as_slice() {
            &[r, g, b, ..] => Some([r, g, b]),
            _ => None,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hair_target_case_keeps_the_colour_roots() {
        let mut graph = starbreaker_shadergraph::graph::Graph::new();
        // Synthetic roots; this reproduces Hair's authored semantic spelling.
        let rgb = [graph.float(0.125), graph.float(0.25), graph.float(0.375)];
        let alpha = graph.float(1.0);
        let discard = graph.boolean(false);
        let t = starbreaker_shadergraph::Translation {
            graph,
            outputs: BTreeMap::from([("out.var.SV_Target0".into(), vec![rgb[0], rgb[1], rgb[2], alpha])]),
            discard,
            stats: Default::default(),
            witness: BTreeMap::new(),
        };
        assert_eq!(target(&t, "SV_TARGET0"), Some(rgb));
        assert_eq!(target(&t, "SV_TARGET1"), None);
        let mut t = t;
        t.outputs = BTreeMap::from([("out.var.NOT_SV_TARGET0".into(), vec![rgb[0]; 4])]);
        assert_eq!(target(&t, "SV_TARGET0"), None);
        t.outputs = BTreeMap::from([("out.var.SV_Target0".into(), vec![rgb[0]; 2])]);
        assert_eq!(target(&t, "SV_TARGET0"), None);
        assert!(print_cut(t, &LightRule::default(), None, &[]).is_err());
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

/// `roots` of `g` in a new graph, with each float leaf that `values` names
/// (by a prefix that ends at `.`, `[` or the end) a constant.
fn substitute(
    g: &starbreaker_shadergraph::graph::Graph,
    roots: &[u32],
    values: &[(String, f32)],
) -> (starbreaker_shadergraph::graph::Graph, Vec<u32>) {
    use starbreaker_shadergraph::graph::Graph;
    let fixed = |name: &str| {
        values.iter().find_map(|(p, v)| {
            name.strip_prefix(p.as_str()).filter(|r| r.is_empty() || r.starts_with(['.', '['])).map(|_| *v)
        })
    };
    let mut out = Graph::new();
    let mut map = std::collections::HashMap::new();
    for n in g.live(roots) {
        let node = g.node(n);
        let a: Vec<u32> = node.args.iter().map(|x| map[x]).collect();
        let new = match &node.op {
            Op::Const(bits) => out.constant(node.kind, *bits),
            Op::Leaf(name) => match fixed(name) {
                Some(v) => out.float(v),
                None => out.leaf(node.kind, name),
            },
            Op::Field { leaf, shift, width } => out.bit_field(leaf, *shift, *width),
            Op::Tex(read) => {
                let (coords, extra) = a.split_at(read.coords as usize);
                out.tex(read.clone(), coords, extra.first().copied())
            }
            Op::TexChannel(c) => out.tex_channel(a[0], *c),
            Op::Select => out.select(a[0], a[1], a[2]),
            Op::Deriv(d) => out.deriv(*d, a[0]),
            Op::Scalar(op) => out.op(*op, &a),
        };
        map.insert(n, new);
    }
    let r = roots.iter().map(|x| map[x]).collect();
    (out, r)
}
