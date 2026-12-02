//! scratch
use std::collections::BTreeMap;
use starbreaker_shadergraph::{Module, translate};
use starbreaker_shadergraph::graph::Op;
fn main() {
    let mut leaves: BTreeMap<String, usize> = BTreeMap::new();
    let mut n = 0; let mut bad: BTreeMap<String, usize> = BTreeMap::new();
    for path in std::env::args().skip(1) {
        let bytes = std::fs::read(&path).unwrap();
        let t = match Module::parse(&bytes).and_then(|m| translate(&m)) { Ok(t) => t, Err(e) => { *bad.entry(e.to_string()).or_default() += 1; continue } };
        n += 1;
        let mut seen = std::collections::BTreeSet::new();
        for id in t.graph.live(&t.roots()) {
            let node = t.graph.node(id);
            let s = match &node.op {
                Op::Leaf(name) => format!("leaf {:?} {name}", node.kind),
                Op::Field { leaf, shift, width } => format!("field {leaf} [{shift}:{width}]"),
                Op::Tex(r) => format!("tex {} / {} {:?} coords {}", r.image, r.sampler, r.mode, r.coords),
                Op::Deriv(d) => format!("deriv {d:?}"),
                _ => continue,
            };
            seen.insert(s);
        }
        for s in seen { *leaves.entry(s).or_default() += 1; }
        if std::env::var("OUTS").is_ok() { println!("{path}: {:?}", t.outputs.iter().map(|(k, v)| (k.clone(), v.len())).collect::<Vec<_>>()); }
    }
    println!("{n} translated; not: {bad:?}");
    for (k, v) in leaves { println!("{v:5} {k}"); }
}
