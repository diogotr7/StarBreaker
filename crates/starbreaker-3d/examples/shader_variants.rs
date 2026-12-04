//! Survey of the shader graph variants of one material file, on the user's
//! own game data. Nothing is written to disk.
//!
//! ```text
//! cargo run -p starbreaker-3d --example shader_variants -- <Data.p4k> <material file in the p4k> \
//!     [--list] [--bindings] [--graphs]
//! ```
//!
//! For each submaterial: the variant key, or the reason why it has none.
//! Then the totals: keys, reasons, and the inputs, textures and scalar
//! operations of the variants. `--list` prints the inputs of each material.
//!
//! ```text
//! cargo run -p starbreaker-3d --example shader_variants -- <Data.p4k> --families <F1,F2,...>
//! ```
//!
//! `--families` reads each material file of the p4k and gives, for each
//! named family, how many of its submaterials have a variant, and the
//! reasons of the others (with three examples each). A third argument, a
//! text file with one material file path on each line, reads only those
//! files. Each file that has a named family is printed to stderr as
//! `file <family> <path>`, and each submaterial with no surface as
//! `fail <family> <path> <submaterial>\t<reason>`. A family with forward passes (`GlassPBR`, `Monitor`) goes
//! the whole export path (the graph file is made and checked, not written).
//!
//! `--bindings` prints only what the vertex shaders say the pixel inputs of
//! each compiled pixel shader are, as JSON: the SHA-256 of the SPIR-V (hex)
//! to the leaf name of each input to its source.
//!
//! `--graphs` makes the graph of each submaterial as the export does (with
//! the material's own texture slots), and prints its variant key or the
//! reason why it has none.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;

use starbreaker_3d::shader_graph::{ShaderGraphs, load_material_file};
use starbreaker_p4k::MappedP4k;
use starbreaker_shadergraph::binding::Table;
use starbreaker_shadergraph::tidy::surface::{Targets, lighting_models, standard};
use starbreaker_shadergraph::graph::Op;

fn main() -> Result<(), Box<dyn Error>> {
    let usage = "usage: shader_variants <Data.p4k> <material file> [--list] [--bindings] [--graphs]";
    let mut args = std::env::args().skip(1);
    let p4k_path = args.next().ok_or(usage)?;
    let mtl_path = args.next().ok_or(usage)?;
    if mtl_path == "--families" {
        let families: Vec<String> = args.next().ok_or(usage)?.split(',').map(str::to_owned).collect();
        let list = args.next();
        return family_census(&p4k_path, &families, list.as_deref());
    }
    let (mut list, mut bindings, mut graphs_only) = (false, false, false);
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--bindings" => bindings = true,
            "--list" => list = true,
            "--graphs" => graphs_only = true,
            _ => return Err(usage.into()),
        }
    }
    let p4k = MappedP4k::open(&p4k_path)?;
    let mtl = load_material_file(&p4k, &mtl_path).ok_or("the material file does not load")?;
    let mut graphs = ShaderGraphs::open(&p4k, None)?;
    if bindings {
        let mut out = serde_json::Map::new();
        for sub in &mtl.materials {
            match graphs.material_mesh_binding(sub) {
                Ok((hash, binding)) => {
                    let leaves = binding.iter().map(|(leaf, source)| (leaf.clone(), source.to_json()));
                    out.insert(hash, serde_json::Value::Object(leaves.collect()));
                }
                Err(why) => eprintln!("{}: {why}", sub.name),
            }
        }
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(());
    }

    if graphs_only {
        for (index, sub) in mtl.materials.iter().enumerate() {
            match graphs.material_graph(&p4k, sub) {
                Ok(graph) => println!("{index:3} {:32} graph {}", sub.name, graph["variant_key"]),
                Err(why) => println!("{index:3} {:32} refused: {why}", sub.name),
            }
        }
        return Ok(());
    }

    let mut keys: BTreeMap<String, usize> = BTreeMap::new();
    let mut reasons: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut census: BTreeMap<String, usize> = BTreeMap::new();
    for (index, sub) in mtl.materials.iter().enumerate() {
        let sizes = graphs.material_texture_sizes(&p4k, sub);
        let v = match graphs.variant(sub, true, BTreeMap::new(), sizes) {
            Ok(v) => v,
            Err(why) => {
                reasons.entry(why).or_default().push(format!("{index} {}", sub.name));
                continue;
            }
        };
        let key = v.variant.key(&v.spirv_hash);
        *keys.entry(key.clone()).or_default() += 1;
        let g = &v.variant.graph;
        let live = g.live(&v.variant.roots);
        let mut seen = BTreeSet::new();
        for &n in &live {
            let node = g.node(n);
            seen.insert(match &node.op {
                Op::Leaf(name) => format!("leaf {name}"),
                Op::Tex(read) => format!("texture {} ({} coordinates, {})", read.image, read.coords, read.sampler),
                Op::Scalar(op) => format!("op {op:?}"),
                Op::Deriv(_) => "derivative".to_owned(),
                Op::Select => "op Select".to_owned(),
                Op::Field { leaf, .. } => format!("field {leaf}"),
                Op::Const(_) | Op::TexChannel(_) => continue,
            });
        }
        if list {
            println!("{index:3} {:32} {key} {} nodes", sub.name, live.len());
            for (name, value) in &v.variant.structural {
                println!("      structural {name} = {value}");
            }
            for name in v.variant.folded.keys() {
                println!("      zero       {name}");
            }
            for (leaf, l) in &v.variant.live {
                println!("      live       {leaf} = {:?}", l.value);
            }
        }
        for s in seen {
            *census.entry(s).or_default() += 1;
        }
    }
    let translated: usize = keys.values().sum();
    println!("{translated} of {} submaterials have a variant, {} keys", mtl.materials.len(), keys.len());
    for (why, names) in &reasons {
        println!("  no variant, {}: {why}", names.len());
        if list {
            println!("      {}", names.join(", "));
        }
    }
    println!("in how many variants each thing is:");
    for (what, n) in &census {
        println!("  {n:4} {what}");
    }
    Ok(())
}

/// The lighting type and the surface decode of a variant, as the export
/// checks them before it writes a graph. A blended decal is not checked.
fn surface_check(tables: &[Table], v: starbreaker_3d::shader_graph::MaterialVariant) -> Result<String, String> {
    let table = tables.iter().find(|t| t.family == v.family).ok_or("no table")?;
    let mut graph = v.variant.graph;
    let targets = Targets::from_roots(&v.variant.roots).map_err(|e| e.to_string())?;
    let models = lighting_models(&graph, targets.normal[3]).ok_or("the lighting model is not a constant")?;
    let mut types = Vec::new();
    for model in &models {
        let lighting = table.lighting_models.get(&model.to_string());
        types.push(*lighting.ok_or_else(|| format!("lighting model {model} has no lighting type"))?);
    }
    types.dedup();
    let [lighting_type] = types[..] else {
        return Err(format!("the lighting models {models:?} have more than one lighting type"));
    };
    let (surface, _) = standard(&mut graph, &targets).map_err(|e| e.to_string())?;
    let emission = if surface.emission.is_some() { " with emission" } else { "" };
    Ok(format!("{lighting_type:?}{emission}"))
}

/// Translated share of each family over all material files of the p4k.
fn family_census(p4k_path: &str, families: &[String], list: Option<&str>) -> Result<(), Box<dyn Error>> {
    let p4k = MappedP4k::open(p4k_path)?;
    let mut graphs = ShaderGraphs::open(&p4k, None)?;
    let paths: Vec<String> = match list {
        Some(list) => std::fs::read_to_string(list)?.lines().filter(|l| !l.is_empty()).map(str::to_owned).collect(),
        None => p4k
            .entries()
            .iter()
            .filter(|e| e.name.to_ascii_lowercase().ends_with(".mtl"))
            .map(|e| e.name.trim_start_matches("Data\\").replace('\\', "/"))
            .collect(),
    };
    let tables = starbreaker_shadergraph::binding::tables()?;
    // family -> (submaterials, translated, reason -> examples, lighting type -> count)
    #[allow(clippy::type_complexity)]
    let mut out: BTreeMap<&str, (usize, usize, BTreeMap<String, Vec<String>>, BTreeMap<String, usize>)> = BTreeMap::new();
    for path in &paths {
        let Some(mtl) = load_material_file(&p4k, path) else { continue };
        let mut found = BTreeSet::new();
        for sub in &mtl.materials {
            let Some(family) = families.iter().find(|f| f.eq_ignore_ascii_case(&sub.shader)) else { continue };
            if found.insert(family.as_str()) {
                eprintln!("file {family} {path}");
            }
            let entry = out.entry(family.as_str()).or_default();
            entry.0 += 1;
            let sizes = graphs.material_texture_sizes(&p4k, sub);
            // A forward pass has its surface only on the export path (for a lit
            // pass: cut, values, surface); `surface_check` reads G-buffer targets.
            // A family with a lit rule can have both (`UIMesh` lights only a
            // material with `%SCENE_LIGHTING`).
            // Each family then goes the export path, which also binds the
            // texture slots: a share without it counts graphs that the export refuses.
            let forward = tables.iter().find(|t| t.family == sub.shader && !t.forward.is_empty());
            let result = if let Some(table) = forward {
                let flags = sub.decoded_string_gen_mask().tokens;
                Ok(if table.lit.as_ref().is_some_and(|rule| rule.lights(&flags)) { "Glass" } else { "Unlit" }.to_owned())
            } else {
                graphs.variant(sub, true, BTreeMap::new(), sizes).and_then(|v| surface_check(&tables, v))
            };
            let result = result.and_then(|lighting| graphs.material_graph(&p4k, sub).map(|_| lighting));
            match result {
                Ok(lighting) => {
                    entry.1 += 1;
                    *entry.3.entry(lighting).or_default() += 1;
                }
                Err(why) => {
                    eprintln!("fail {family} {path} {}\t{why}", sub.name);
                    entry.2.entry(why).or_default().push(format!("{path} {}", sub.name))
                }
            }
        }
    }
    for family in families {
        let Some((total, translated, reasons, lighting)) = out.get(family.as_str()) else {
            println!("{family}: no submaterial");
            continue;
        };
        println!("{family}: {translated} of {total} submaterials have a surface, lighting types {lighting:?}");
        let mut reasons: Vec<_> = reasons.iter().collect();
        reasons.sort_by_key(|(_, names)| std::cmp::Reverse(names.len()));
        for (why, names) in reasons {
            println!("  {:5} {why}", names.len());
            for name in names.iter().take(3) {
                println!("          {name}");
            }
        }
    }
    Ok(())
}
