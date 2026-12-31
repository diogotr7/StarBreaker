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
//! named family, how many of its submaterials have a graph, and the
//! reasons of the others (with three examples each). A third argument, a
//! text file with one material file path on each line, reads only those
//! files. Each file that has a named family is printed to stderr as
//! `file <family> <path>`, each submaterial with no surface as
//! `fail <family> <path> <submaterial>\t<reason>`, and each submaterial that
//! gets the shared missing-data graph as
//! `shared <family> <path> <submaterial>\t<cause>\t<reason>`, and each
//! submaterial that only marks the stencil buffer (exported invisible,
//! `stencil_only`) as `stencil <family> <path> <submaterial>\t<reason>`
//! (both counted apart from refusals). Each submaterial goes the
//! whole export path (the graph file is made and checked, not written), and
//! only its result counts. `CENSUS_SHARD=k/n` (environment) reads only every
//! n-th file from the k-th, so that n processes can run one census.
//! `*` in the family list: also each shader that the list does not name, as a
//! family of its own (a game patch can bring a shader with no binding table).
//! `CENSUS_SPIRV_DIR` (environment): the compiled shaders of each refused
//! submaterial go there as `<SHA-256>.spv`, and its `fail` line ends with
//! `\t<file>,...` (nothing if the refusal is that it selects no shader). They
//! are game content: never commit them.
//!
//! ```text
//! cargo run -p starbreaker-3d --example shader_variants -- <Data.p4k> --inventory <out dir>
//! ```
//!
//! `--inventory` goes the export path for each submaterial of each material
//! file of the p4k, of every shader (also those with no binding table), and
//! writes one JSON line for each to `<out dir>/rows-<k>.jsonl`: the file,
//! the submaterial, the shader, its flags (`string_gen_mask`), the export's
//! submaterial record (with the texture slots of the material file in place
//! of the images), and the `shader_graph` record or the reason why it has
//! none. A third argument, a material file list, reads only those files
//! (as for `--families`). The
//! graph files go to `<out dir>/export/`, as in an export, so that they can be read as those of an
//! export. `CENSUS_SHARD=k/n` as for `--families`. Inventory rows also retain the exporter's
//! assumption and missing-runtime metadata under `provenance`; neither is an acceptance or parity
//! claim.
//!
//! `CENSUS_COVER` (environment): a material file whose first submaterial is
//! the cover of each submaterial of the census or the inventory, as a caller names it
//! (`SubMaterial::cover`). Only a family with a `cover` rule uses it.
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
use std::sync::Arc;

use starbreaker_3d::mtl::SubMaterial;
use starbreaker_3d::shader_graph::missing_data::MissingCause;
use starbreaker_3d::shader_graph::stencil::is_stencil_only;
use starbreaker_3d::shader_graph::{ShaderGraphs, load_material_file};
use starbreaker_p4k::MappedP4k;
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
    if mtl_path == "--inventory" {
        let out = args.next().ok_or(usage)?;
        return inventory(&p4k_path, std::path::Path::new(&out), args.next().as_deref());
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
        let averages = graphs.layer_texture_averages(&p4k, sub);
        let v = match graphs.variant(sub, true, BTreeMap::new(), sizes, averages) {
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

/// The material files of the p4k, or of `CENSUS_SHARD=k/n`'s share of them.
fn census_paths(p4k: &MappedP4k, list: Option<&str>) -> Result<Vec<String>, Box<dyn Error>> {
    let paths: Vec<String> = match list {
        Some(list) => std::fs::read_to_string(list)?.lines().filter(|l| !l.is_empty()).map(str::to_owned).collect(),
        None => p4k
            .entries()
            .iter()
            .filter(|e| e.name.to_ascii_lowercase().ends_with(".mtl"))
            .map(|e| e.name.trim_start_matches("Data\\").replace('\\', "/"))
            .collect(),
    };
    // `CENSUS_SHARD=k/n` keeps every n-th file from the k-th, so that n
    // processes can share one census (each process is single-threaded).
    Ok(match std::env::var("CENSUS_SHARD").ok().and_then(|s| {
        let (k, n) = s.split_once('/')?;
        Some((k.parse::<usize>().ok()?, n.parse::<usize>().ok()?))
    }) {
        Some((k, n)) => paths.into_iter().enumerate().filter(|(i, _)| i % n == k).map(|(_, p)| p).collect(),
        None => paths,
    })
}

/// The cover of `CENSUS_COVER`: see the module doc.
fn census_cover(p4k: &MappedP4k) -> Result<Option<Arc<SubMaterial>>, Box<dyn Error>> {
    let Ok(path) = std::env::var("CENSUS_COVER") else { return Ok(None) };
    let file = load_material_file(p4k, &path).ok_or("the file of CENSUS_COVER does not load")?;
    Ok(Some(Arc::new(file.materials.into_iter().next().ok_or("the file of CENSUS_COVER has no material")?)))
}

/// One JSON line for each submaterial of each material file: see the module doc.
fn inventory(p4k_path: &str, out: &std::path::Path, list: Option<&str>) -> Result<(), Box<dyn Error>> {
    use std::io::Write;
    let p4k = MappedP4k::open(p4k_path)?;
    let mut graphs = ShaderGraphs::open(&p4k, None)?;
    let shard = std::env::var("CENSUS_SHARD").unwrap_or_else(|_| "0/1".to_owned());
    let export = out.join("export");
    std::fs::create_dir_all(&export)?;
    let rows_path = out.join(format!("rows-{}.jsonl", shard.split('/').next().unwrap_or("0")));
    let mut rows = std::io::BufWriter::new(std::fs::File::create(rows_path)?);
    let cover = census_cover(&p4k)?;
    for path in census_paths(&p4k, list)? {
        let Some(mut mtl) = load_material_file(&p4k, &path) else {
            writeln!(rows, "{}", serde_json::json!({ "path": path, "unreadable": true }))?;
            continue;
        };
        mtl.materials.iter_mut().for_each(|sub| sub.cover = cover.clone());
        for (index, sub) in mtl.materials.iter().enumerate() {
            let mut row = serde_json::json!({
                "path": path,
                "index": index,
                "submaterial": sub.name,
                "shader": sub.shader,
                "flags": sub.string_gen_mask,
                "record": ShaderGraphs::survey_submaterial_record(sub, &path, index),
            });
            match graphs.material_graph_inventory(&p4k, sub) {
                Ok((record, files, provenance)) => {
                    row["shader_graph"] = record;
                    row["provenance"] = provenance;
                    for (name, bytes) in files.into_iter().filter(|(name, _)| name.ends_with(".json")) {
                        let target = export.join(&name);
                        if !target.exists() {
                            std::fs::create_dir_all(target.parent().ok_or("no parent")?)?;
                            std::fs::write(target, bytes)?;
                        }
                    }
                }
                Err(why) => row["refused"] = why.into(),
            }
            writeln!(rows, "{row}")?;
        }
    }
    Ok(())
}

/// Translated share of each family over all material files of the p4k.
fn family_census(p4k_path: &str, families: &[String], list: Option<&str>) -> Result<(), Box<dyn Error>> {
    let p4k = MappedP4k::open(p4k_path)?;
    let mut graphs = ShaderGraphs::open(&p4k, None)?;
    let paths = census_paths(&p4k, list)?;
    let cover = census_cover(&p4k)?;
    let every = families.iter().any(|f| f == "*");
    let spirv_dir = std::env::var_os("CENSUS_SPIRV_DIR").map(std::path::PathBuf::from);
    // family -> (submaterials, translated, reason -> examples, missing-data cause -> count, stencil only)
    type Counts = (usize, usize, BTreeMap<String, Vec<String>>, BTreeMap<&'static str, usize>, usize);
    let mut out: BTreeMap<String, Counts> = BTreeMap::new();
    for path in &paths {
        let Some(mut mtl) = load_material_file(&p4k, path) else { continue };
        mtl.materials.iter_mut().for_each(|sub| sub.cover = cover.clone());
        let mut found = BTreeSet::new();
        for sub in &mtl.materials {
            // The engine looks up a shader by name without case, so a shader that
            // the list does not name counts under its lower-case name.
            let family = match families.iter().find(|f| f.eq_ignore_ascii_case(&sub.shader)) {
                Some(family) => family.clone(),
                None if every => sub.shader.to_ascii_lowercase(),
                None => continue,
            };
            if found.insert(family.clone()) {
                eprintln!("file {family} {path}");
            }
            let entry = out.entry(family.clone()).or_default();
            entry.0 += 1;
            // The export path alone decides: it binds the texture slots, checks
            // the surface and proves the tidy graph. A census check of its own
            // would refuse what the export keeps (blended decals write no
            // lighting model) or keep what it refuses.
            let why = match graphs.material_graph(&p4k, sub) {
                Ok(_) => {
                    entry.1 += 1;
                    continue;
                }
                Err(why) => why,
            };
            if is_stencil_only(&why) {
                eprintln!("stencil {family} {path} {}\t{why}", sub.name);
                entry.4 += 1;
                continue;
            }
            match MissingCause::of(&why) {
                Some(cause) => {
                    eprintln!("shared {family} {path} {}\t{}\t{why}", sub.name, cause.id());
                    *entry.3.entry(cause.id()).or_default() += 1;
                }
                None => {
                    let mut kept = Vec::new();
                    if let Some(dir) = &spirv_dir {
                        for (hash, spirv) in graphs.material_spirv(&p4k, sub).unwrap_or_default() {
                            let name = format!("{hash}.spv");
                            if !dir.join(&name).exists() {
                                std::fs::write(dir.join(&name), spirv)?;
                            }
                            kept.push(name);
                        }
                    }
                    eprintln!("fail {family} {path} {}\t{why}\t{}", sub.name, kept.join(","));
                    entry.2.entry(why).or_default().push(format!("{path} {}", sub.name))
                }
            }
        }
    }
    let unnamed: Vec<String> = out.keys().filter(|f| !families.contains(f)).cloned().collect();
    for family in families.iter().filter(|f| *f != "*").chain(&unnamed) {
        let Some((total, translated, reasons, shared, stencil)) = out.get(family) else {
            println!("{family}: no submaterial");
            continue;
        };
        let refused: usize = reasons.values().map(Vec::len).sum();
        let shared_rows: usize = shared.values().sum();
        println!(
            "{family}: {translated} of {total} submaterials have a graph, {shared_rows} use the shared missing-data graph, \
             {stencil} only mark the stencil buffer, {refused} refused"
        );
        for (cause, n) in shared {
            println!("  {n:5} shared missing-data graph: {cause}");
        }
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
