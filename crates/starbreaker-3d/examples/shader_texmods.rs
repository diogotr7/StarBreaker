//! Survey authored texture modifiers in table-family materials of a P4K.
//! Reports complete attribute/value counts, per-family and per-slot modifier
//! counts, and source paths for investigation. Takes an explicit P4K path.

use std::collections::{BTreeMap, BTreeSet};
use starbreaker_3d::shader_graph::{load_material_file, texture_matrix};
use starbreaker_p4k::MappedP4k;
use starbreaker_shadergraph::binding::tables;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args().nth(1).ok_or("usage: shader_texmods <Data.p4k>")?;
    let p4k = MappedP4k::open(&path)?;
    let families: BTreeSet<_> = tables()?.into_iter().map(|t| t.family.to_ascii_lowercase()).collect();
    let mut totals: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut slots: BTreeMap<String, usize> = BTreeMap::new();
    let mut attributes: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
    let mut unreadable = 0;
    let identity = texture_matrix(None).expect("identity");
    let mut classified: BTreeMap<String, BTreeMap<String, BTreeSet<(String, usize)>>> = BTreeMap::new();
    for entry in p4k.entries().iter().filter(|e| e.name.to_ascii_lowercase().ends_with(".mtl")) {
        let path = entry.name.trim_start_matches("Data\\").replace('\\', "/");
        let Some(mtl) = load_material_file(&p4k, &path) else { unreadable += 1; continue };
        for (index, sub) in mtl.materials.iter().enumerate() {
            if !families.contains(&sub.shader.to_ascii_lowercase()) { continue }
            let family = sub.shader.to_ascii_lowercase();
            let total = totals.entry(family.clone()).or_default();
            total.0 += 1;
            let mut modified = false;
            for tex in &sub.authored_textures {
                for block in tex.child_blocks.iter().filter(|b| b.tag == "TexMod") {
                    modified = true;
                    *slots.entry(format!("{} {}", sub.shader, tex.slot)).or_default() += 1;
                    for attr in &block.attributes {
                        *attributes.entry(attr.name.clone()).or_default().entry(attr.value.clone()).or_default() += 1;
                    }
                    let class = match texture_matrix(Some(tex)) {
                        Some(matrix) if matrix == identity => "identity",
                        Some(_) => "static_nonidentity",
                        None => "no_static_value",
                    };
                    let counts = classified.entry(family.clone()).or_default();
                    counts.entry(class.into()).or_default().insert((path.clone(), index));
                    counts.entry(format!("{}:{class}", tex.slot)).or_default().insert((path.clone(), index));
                    println!("{}", serde_json::json!({"path":path,"index":index,"submaterial":sub.name,"family":family,"slot":tex.slot,"class":class,"attributes":block.attributes.iter().map(|a| (&a.name,&a.value)).collect::<BTreeMap<_,_>>()}));
                }
            }
            total.1 += usize::from(modified);
        }
    }
    let classified: BTreeMap<_, BTreeMap<_, _>> = classified.into_iter().map(|(family, counts)| {
        (family, counts.into_iter().map(|(class, entries)| (class, entries.len())).collect())
    }).collect();
    eprintln!("{}", serde_json::to_string_pretty(&serde_json::json!({"families":totals,"slots":slots,"attributes":attributes,"unreadable_files":unreadable,"classification":classified}))?);
    Ok(())
}
