//! Lab tool for WOR-1068 (never a production route): writes one material's
//! old-`Hair` two-lobe prototype graph (`ShaderGraphOptions::hair_prototype`),
//! its material sidecar record and the textures that the graph reads into a
//! decomposed-style export root, for a Blender lab scene.
//!
//! ```text
//! cargo run -p starbreaker-3d --example hair_prototype_lab -- <Data.p4k> <material file> <submaterial> <export root>
//! ```
//!
//! Writes, below `<export root>`:
//! - the graph files and engine textures that the export writes for the
//!   submaterial (`Data/ShaderGraphs/<variant_key>.json`, `Data/Engine/...`);
//! - `<material file without .mtl>.materials.json`: the export's record of
//!   each submaterial (`ShaderGraphs::survey_submaterial_record`), and the
//!   `shader_graph` record on the named one only;
//! - one PNG for each texture of that `shader_graph` record. The survey
//!   record names the source file of each texture; this tool writes it as the
//!   export's generic PNG (`ShaderGraphs::survey_texture_png`)
//!   and points the record at that file.
//!
//! Difference from a real export: the survey record has no slot roles, so a
//! normal/gloss slot is read as a generic image (its encoding from the file
//! format, no attached gloss alpha), as in `shader_variants --inventory`.
//!
//! The game data stays on the user's machine: nothing written here goes in
//! the repository.

use std::error::Error;
use std::path::Path;

use starbreaker_3d::shader_graph::{ShaderGraphOptions, ShaderGraphs, load_material_file};
use starbreaker_p4k::MappedP4k;

fn write(root: &Path, relative: &str, bytes: &[u8]) -> Result<(), Box<dyn Error>> {
    let target = root.join(relative);
    std::fs::create_dir_all(target.parent().ok_or("no parent")?)?;
    std::fs::write(target, bytes)?;
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let usage = "usage: hair_prototype_lab <Data.p4k> <material file> <submaterial> <export root>";
    let mut args = std::env::args().skip(1);
    let p4k_path = args.next().ok_or(usage)?;
    let mtl_path = args.next().ok_or(usage)?;
    let name = args.next().ok_or(usage)?;
    let root = std::path::PathBuf::from(args.next().ok_or(usage)?);

    let p4k = MappedP4k::open(&p4k_path)?;
    let mtl = load_material_file(&p4k, &mtl_path).ok_or("the material file does not load")?;
    let options = ShaderGraphOptions { hair_prototype: true };
    let mut graphs = ShaderGraphs::open_with(&p4k, &options, None)?;

    let mut records = Vec::new();
    for (index, sub) in mtl.materials.iter().enumerate() {
        let mut record = ShaderGraphs::survey_submaterial_record(sub, &mtl_path, index);
        if sub.name == name {
            let (mut graph, files, provenance) = graphs.material_graph_inventory(&p4k, sub)?;
            for (path, bytes) in &files {
                write(&root, path, bytes)?;
            }
            let mut written = Vec::new();
            if let Some(textures) = graph.get_mut("textures").and_then(|t| t.as_object_mut()) {
                for (input, path) in textures.iter_mut() {
                    let source = path.as_str().ok_or("a texture path is not text")?.to_owned();
                    // Engine textures are files of the export already.
                    if files.iter().any(|(p, _)| *p == source) {
                        continue;
                    }
                    let (png_path, bytes) =
                        ShaderGraphs::survey_texture_png(&p4k, &source, 0).ok_or_else(|| format!("{input}: no image of {source}"))?;
                    write(&root, &png_path, &bytes)?;
                    written.push(serde_json::json!({"input": input, "source": source, "png": png_path}));
                    *path = png_path.into();
                }
            }
            eprintln!("{}", serde_json::to_string_pretty(&serde_json::json!({
                "variant_key": graph["variant_key"], "files": files.iter().map(|(p, _)| p).collect::<Vec<_>>(),
                "textures": written, "provenance": provenance,
            }))?);
            record["shader_graph"] = graph;
        }
        records.push(record);
    }
    let stem = mtl_path.strip_suffix(".mtl").unwrap_or(&mtl_path);
    let sidecar = format!("{stem}.materials.json");
    let value = serde_json::json!({ "source_material_path": mtl_path, "submaterials": records });
    write(&root, &sidecar, serde_json::to_string_pretty(&value)?.as_bytes())?;
    println!("{sidecar}");
    Ok(())
}
