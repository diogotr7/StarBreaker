//! Recover where a new game build's shader keyword grammar moved its ids
//! (`grammar/README.md`, "Adding a new game build").
//!
//! For each shader bin whose source CRC and token count are the same in both
//! builds, each keyword id of the old build (decoded with its shipped grammar)
//! is paired with the id at the same position in the new build. The report
//! gives conflicts (one old id seen as two new ids), the keyword ids that each
//! offset starts at (an insertion lies between the last id of one offset and
//! the first of the next), and every use of a new id near a cut with its
//! context, to compare with the old source. Last, every bin of the new build
//! goes through `hlsl::decode`; a refusal names the bin.
//!
//! ```text
//! cargo run -p starbreaker-shadercache --example grammar_align -- <old Data.p4k> <new Data.p4k>
//! ```

use std::collections::{BTreeMap, BTreeSet};

use starbreaker_shadercache::{ShaderBin, ShaderPak, cfxb, grammar, hlsl};

fn bin(pak: &ShaderPak, stem: &str) -> Option<ShaderBin> {
    cfxb::parse(&pak.read_shader_bin(stem).ok()?).ok()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let usage = "usage: grammar_align <old Data.p4k> <new Data.p4k>";
    let old = ShaderPak::open_in_p4k(args.next().expect(usage))?;
    let new = ShaderPak::open_in_p4k(args.next().expect(usage))?;
    let stems: Vec<String> = new.shader_bins().map(str::to_owned).collect();

    let (mut same, mut changed, mut versions) = (0, 0, BTreeSet::new());
    let mut pairs: BTreeMap<u32, BTreeMap<u32, usize>> = BTreeMap::new();
    let mut old_grammar = None;
    for stem in &stems {
        let (Some(a), Some(b)) = (bin(&old, stem), bin(&new, stem)) else { continue };
        versions.insert((a.version, b.version));
        let g = grammar::for_cache_version(a.version)?;
        old_grammar = Some(g);
        if a.source_crc != b.source_crc || a.tokens.len() != b.tokens.len() {
            changed += 1;
            continue;
        }
        same += 1;
        for (&x, &y) in a.tokens.iter().zip(&b.tokens) {
            if x != 0 && g.get(x).is_some() && !a.table.contains_key(&x) {
                *pairs.entry(x).or_default().entry(y).or_default() += 1;
            }
        }
    }
    let g = old_grammar.ok_or("no bin in both builds")?;
    println!("cache versions (old, new): {versions:x?}; same source {same}, changed {changed}");
    println!("keyword ids paired: {} of {}", pairs.len(), g.len());
    for (x, ys) in pairs.iter().filter(|(_, ys)| ys.len() > 1) {
        println!("  CONFLICT old {x} {:?} -> {ys:?}", g.get(*x));
    }

    let mut cuts = Vec::new();
    let mut last: Option<(u32, i64)> = None;
    for (&x, ys) in &pairs {
        let offset = i64::from(*ys.keys().next().expect("one pair")) - i64::from(x);
        if last.is_none_or(|(_, o)| o != offset) {
            let after = last.map(|(px, _)| format!(" (last at the previous offset: old {px} {:?})", g.get(px)));
            println!("  offset {offset:+} from old {x} {:?}{}", g.get(x), after.unwrap_or_default());
            cuts.push((x, offset));
        }
        last = Some((x, offset));
    }

    // Uses of new ids near each cut (from the previous offset's mapping of the
    // cut's start to the cut's own new id), to compare with the old source.
    let near: Vec<std::ops::RangeInclusive<i64>> = cuts
        .windows(2)
        .map(|w| (i64::from(w[1].0) - 8 + w[0].1)..=(i64::from(w[1].0) + w[1].1))
        .collect();
    for stem in &stems {
        let Some(b) = bin(&new, stem) else { continue };
        // Keywords print with the new build's grammar when one ships.
        let ng = grammar::for_cache_version(b.version).ok();
        for (i, &t) in b.tokens.iter().enumerate() {
            if b.table.contains_key(&t) || !near.iter().any(|r| r.contains(&i64::from(t))) {
                continue;
            }
            let window = &b.tokens[i.saturating_sub(6)..(i + 3).min(b.tokens.len())];
            let text: Vec<String> = window
                .iter()
                .map(|&u| match b.table.get(&u) {
                    Some(name) => name.clone(),
                    None if u == t => format!("[[{u} {}]]", ng.and_then(|n| n.get(u)).unwrap_or("?")),
                    None => ng.and_then(|n| n.get(u)).map_or(format!("<{u}>"), str::to_owned),
                })
                .collect();
            println!("  use {t} in {stem}: {}", text.join(" "));
        }
    }

    let (mut decoded, mut refused) = (0, 0);
    for stem in &stems {
        let Some(b) = bin(&new, stem) else { continue };
        match hlsl::decode(&b) {
            Ok(_) => decoded += 1,
            Err(e) => {
                refused += 1;
                println!("  refused {stem}: {e}");
            }
        }
    }
    println!("new build: {decoded} bins decode, {refused} refused");
    Ok(())
}
