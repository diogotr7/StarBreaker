//! Census of coincident duplicate triangles in IVO meshes (WOR-2278).
//!
//! ```text
//! cargo run -p starbreaker-3d --example skin_duplicate_census -- <Data.p4k> [path prefix]
//! ```
//!
//! Reads every `.skinm` / `.cgfm` under the prefix (default
//! `Data\Objects\Characters\`) as stored (`SkinMesh::read_raw`), applies
//! `SkinMesh::drop_coincident_triangles`, and prints one line per file that
//! had copies, then the totals.

use std::error::Error;

use starbreaker_3d::ivo::skin::SkinMesh;
use starbreaker_chunks::ChunkFile;
use starbreaker_chunks::known_types::ivo::IVO_SKIN2;
use starbreaker_p4k::MappedP4k;

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let p4k_path = args.next().ok_or("usage: skin_duplicate_census <Data.p4k> [path prefix]")?;
    let prefix = args.next().unwrap_or_else(|| r"Data\Objects\Characters\".to_owned()).to_lowercase();
    let p4k = MappedP4k::open(&p4k_path)?;
    let (mut files, mut hit_files, mut triangles, mut dropped) = (0usize, 0usize, 0usize, 0usize);
    for entry in p4k.entries() {
        let name = entry.name.to_lowercase();
        if !name.starts_with(&prefix) || !(name.ends_with(".skinm") || name.ends_with(".cgfm")) {
            continue;
        }
        let Ok(bytes) = p4k.read(entry) else { continue };
        let Ok(ChunkFile::Ivo(ivo)) = ChunkFile::from_bytes(&bytes) else { continue };
        let Some(chunk) = ivo.chunks().iter().find(|c| c.chunk_type == IVO_SKIN2) else { continue };
        let Ok(mut skin) = SkinMesh::read_raw(ivo.chunk_data(chunk)) else { continue };
        files += 1;
        triangles += skin.streams.indices.len() / 3;
        let n = skin.drop_coincident_triangles();
        if n > 0 {
            hit_files += 1;
            dropped += n;
            println!("{n:>6} {}", entry.name);
            if std::env::var_os("CENSUS_SUBMESHES").is_some() {
                // Per submesh: material id and copies (one submesh at a time).
                let raw = SkinMesh::read_raw(ivo.chunk_data(chunk))?;
                for (i, d) in raw.submeshes.iter().enumerate() {
                    let mut one = SkinMesh::read_raw(ivo.chunk_data(chunk))?;
                    one.submeshes = vec![d.clone()];
                    let k = one.drop_coincident_triangles();
                    if k > 0 {
                        println!("         submesh {i} mat {} tris {} copies {k}", d.mat_id, d.num_indices / 3);
                    }
                }
            }
        }
    }
    println!("files {files}, with copies {hit_files}, triangles {triangles}, copies dropped {dropped}");
    Ok(())
}
