//! Replay indexed material refusals against an explicit archive.
//! Emits current full-export results, authored slot modifiers, and live integer
//! dependencies. Input is a JSON array with `path`, `index`, optional `cause`;
//! archived census rows may use `material file` instead of `path`.
//! `--resources <names>` instead prints descriptor lines for named resources;
//! those lines are game content and must stay outside version control.

use starbreaker_3d::shader_graph::{ShaderGraphs, load_material_file, texture_matrix};
use starbreaker_p4k::MappedP4k;
use starbreaker_shadergraph::graph::{Graph, NodeId, Op, ScalarOp};
use std::collections::{BTreeMap, BTreeSet};

fn expression(g: &Graph, n: NodeId, depth: usize) -> String {
    let node = g.node(n);
    match &node.op {
        Op::Const(bits) => {
            return match node.kind {
                starbreaker_shadergraph::graph::Kind::F => f32::from_bits(*bits).to_string(),
                _ => format!("{}i", *bits as i32),
            };
        }
        Op::Leaf(name) => return name.clone(),
        _ => {}
    }
    if depth == 0 {
        return format!("n{n}");
    }
    format!(
        "{:?}({})",
        node.op,
        node.args
            .iter()
            .map(|&a| expression(g, a, depth - 1))
            .collect::<Vec<_>>()
            .join(",")
    )
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.len() == 3 && args[1] == "--resources" {
        let pak = starbreaker_shadercache::ShaderPak::open_in_p4k(&args[0])?;
        let names: Vec<_> = args[2].split(',').collect();
        for stem in pak.shader_bins() {
            let bin = starbreaker_shadercache::cfxb::parse(&pak.read_shader_bin(stem)?)?;
            let text = starbreaker_shadercache::hlsl::decode(&bin)?;
            for (index, line) in text.lines().enumerate() {
                if names.iter().any(|name| line.contains(name)) {
                    println!(
                        "{}",
                        serde_json::json!({"bin":stem,"line":index+1,"text":line})
                    );
                }
            }
        }
        return Ok(());
    }
    if args.len() != 2 {
        return Err(
            "usage: shader_input_audit <Data.p4k> <rows.json> | --resources <names>".into(),
        );
    }
    let p4k = MappedP4k::open(&args[0])?;
    let mut graphs = ShaderGraphs::open(&p4k, None)?;
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&std::fs::read(&args[1])?)?;
    let mut files = BTreeMap::<String, Vec<&serde_json::Value>>::new();
    for row in &rows {
        let path = row
            .get("path")
            .or_else(|| row.get("material file"))
            .and_then(|v| v.as_str())
            .ok_or("row has no path")?;
        files.entry(path.to_owned()).or_default().push(row);
    }
    for (path, rows) in files {
        let mtl = load_material_file(&p4k, &path).ok_or_else(|| format!("cannot load {path}"))?;
        for row in rows {
            let index = row["index"]
                .as_u64()
                .map(|x| x as usize)
                .or_else(|| row["index"].as_str()?.parse().ok())
                .ok_or("row has no index")?;
            let sub = mtl
                .materials
                .get(index)
                .ok_or("index outside material file")?;
            let result = graphs.material_graph(&p4k, sub);
            let mut out = serde_json::json!({"path":path,"index":index,"family":sub.shader,
                "previous":row.get("cause"),"refused":result.as_ref().err(),
                "variant_key":result.as_ref().ok().and_then(|r|r.get("variant_key")),
                "record":ShaderGraphs::survey_submaterial_record(sub,&path,index)});
            let modifiers: Vec<_> = sub.authored_textures.iter().map(|tex| serde_json::json!({
                "slot":tex.slot,"blocks":format!("{:?}",tex.child_blocks),"matrix":texture_matrix(Some(tex))
            })).collect();
            out["modifiers"] = serde_json::json!(modifiers);
            if row["cause"]
                .as_str()
                .is_some_and(|s| s.contains("integer_range"))
            {
                let mut formats = BTreeMap::new();
                for tex in sub.texture_slots.iter().filter(|t| !t.is_virtual) {
                    let dds = tex
                        .path
                        .strip_suffix(".tif")
                        .map_or_else(|| tex.path.clone(), |p| format!("{p}.dds"));
                    let key = format!(
                        "Data\\{}",
                        dds.trim_start_matches("Data/").replace('/', "\\")
                    );
                    let entry = p4k
                        .entry_case_insensitive(&key)
                        .ok_or_else(|| format!("no file: {key}"))?;
                    let bytes = p4k.read(entry)?;
                    let header = starbreaker_dds::DdsFile::headers_only(&bytes)?;
                    let format = starbreaker_dds::resolve_format(
                        &header.header.pixel_format,
                        header.dxt10_header.as_ref(),
                    );
                    formats.insert(tex.slot.clone(), format!("{format:?}"));
                }
                out["texture_formats"] = serde_json::json!(formats);
                let sizes = graphs.material_texture_sizes(&p4k, sub);
                let v = graphs.variant(sub, true, BTreeMap::new(), sizes)?;
                let g = &v.variant.graph;
                let products: BTreeSet<_> = g
                    .live(&v.variant.roots)
                    .into_iter()
                    .filter(|&n| g.node(n).op == Op::Scalar(ScalarOp::IMul))
                    .map(|n| expression(g, n, 14))
                    .collect();
                out["integer_products"] = serde_json::json!(products);
            }
            println!("{out}");
        }
    }
    Ok(())
}
