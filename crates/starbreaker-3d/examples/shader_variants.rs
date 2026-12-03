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
//! `--bindings` prints only what the vertex shaders say the pixel inputs of
//! each compiled pixel shader are, as JSON: the SHA-256 of the SPIR-V (hex)
//! to the leaf name of each input to its source.
//!
//! `--graphs` makes the graph of each submaterial as the export does (with
//! the material's own texture slots), and prints its variant key or the
//! reason why it has none.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::path::Path;

use starbreaker_3d::shader_graph::{ShaderGraphs, load_material_file};
use starbreaker_p4k::MappedP4k;
use starbreaker_shadergraph::binding::MeshSource;
use starbreaker_shadergraph::graph::Op;

fn main() -> Result<(), Box<dyn Error>> {
    let usage = "usage: shader_variants <Data.p4k> <material file> [--list] [--bindings] [--graphs]";
    let mut args = std::env::args().skip(1);
    let p4k_path = args.next().ok_or(usage)?;
    let mtl_path = args.next().ok_or(usage)?;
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
    let mut graphs = ShaderGraphs::open(Path::new(&p4k_path), None)?;
    if bindings {
        let mut out = serde_json::Map::new();
        for sub in &mtl.materials {
            match graphs.material_mesh_binding(sub) {
                Ok((hash, binding)) => {
                    let leaves = binding.iter().map(|(leaf, source)| {
                        let source = match source {
                            MeshSource::Attribute { attribute, component } => {
                                serde_json::json!({"attribute": attribute, "component": component})
                            }
                            MeshSource::Constant(v) => serde_json::json!({"constant": v}),
                            MeshSource::Instance(name) => serde_json::json!({"instance": name}),
                            MeshSource::ViewDistance => serde_json::json!({"view": "distance"}),
                        };
                        (leaf.clone(), source)
                    });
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
