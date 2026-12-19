//! Census of coincident duplicate triangles in IVO meshes (WOR-2278, WOR-2305).
//!
//! ```text
//! cargo run -p starbreaker-3d --example skin_duplicate_census -- <Data.p4k> [path prefix]
//! ```
//!
//! Loads every `.skinm` / `.cgfm` under the prefix (default
//! `Data\Objects\Characters\`) with its metadata file and `.mtl`, counts the
//! coincident copies (`starbreaker_3d::mesh_dedup`) on opaque materials
//! (dropped by the export) and on blended ones (kept), and prints one line
//! per file with copies, then the totals. `CENSUS_SUBMESHES=1` adds one line
//! per submesh with copies: material, shader, gen mask and whether it blends.
//! `colour split` counts the opaque copies that only their vertex colour
//! keeps apart (dropped if colour left the key).

use std::error::Error;
use std::time::{Duration, Instant};

use starbreaker_3d::mesh_dedup::{drop_coincident_triangles, drop_opaque_coincident_triangles};
use starbreaker_p4k::MappedP4k;

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let p4k_path = args.next().ok_or("usage: skin_duplicate_census <Data.p4k> [path prefix]")?;
    let prefix = args.next().unwrap_or_else(|| r"Data\Objects\Characters\".to_owned()).to_lowercase();
    let per_submesh = std::env::var_os("CENSUS_SUBMESHES").is_some();
    let p4k = MappedP4k::open(&p4k_path)?;
    let mut all_drop_time = Duration::ZERO;
    let (mut files, mut hit_files, mut triangles, mut opaque_total, mut blended_total, mut split_total) = (0, 0, 0, 0, 0, 0);
    for entry in p4k.entries() {
        let name = entry.name.to_lowercase();
        if !name.starts_with(&prefix) || !(name.ends_with(".skinm") || name.ends_with(".cgfm")) {
            continue;
        }
        let geom_path = &entry.name[..entry.name.len() - 1];
        let Ok(bytes) = p4k.read(entry) else { continue };
        let metadata = p4k.entry_case_insensitive(geom_path).and_then(|e| p4k.read(e).ok());
        let Ok(mut mesh) = starbreaker_3d::parse_skin_pair(&bytes, metadata.as_deref()) else { continue };
        let mut mtl = starbreaker_3d::resolve_material(&p4k, "", geom_path, metadata.as_deref());
        if let Some(mtl) = mtl.as_mut() {
            // A slot past the submaterials keeps its id: no material, no drop.
            let _ = starbreaker_3d::material_slots::resolve_material_slots(&mut mesh, mtl, || {
                Err(starbreaker_3d::Error::UnsupportedFormat)
            });
        }
        files += 1;
        triangles += mesh.indices.len() / 3;
        // The export's cost: the gated drop on every mesh, copies or not.
        let mut timed = mesh.clone();
        let start = Instant::now();
        drop_opaque_coincident_triangles(&mut timed, mtl.as_ref());
        all_drop_time += start.elapsed();
        let mut colourless = mesh.clone();
        colourless.colors = None;
        let all = drop_coincident_triangles(&mut colourless.clone(), |_| true);
        if all == 0 {
            continue;
        }
        let opaque = drop_opaque_coincident_triangles(&mut mesh.clone(), mtl.as_ref());
        let split = drop_opaque_coincident_triangles(&mut colourless, mtl.as_ref()) - opaque;
        hit_files += 1;
        opaque_total += opaque;
        split_total += split;
        blended_total += all - opaque - split;
        println!("{opaque:>6} opaque {:>6} kept {split:>6} colour split  {}", all - opaque - split, entry.name);
        if per_submesh {
            for s in &mesh.submeshes {
                let k = drop_coincident_triangles(&mut mesh.clone(), |o| o.first_index == s.first_index);
                if k == 0 {
                    continue;
                }
                let sub = mtl.as_ref().and_then(|m| m.materials.get(s.material_id as usize));
                let (mat, shader, mask, blended) = sub.map_or(("-", "-", "-", None), |m| {
                    (m.name.as_str(), m.shader.as_str(), m.string_gen_mask.as_str(), Some(m.draws_blended()))
                });
                println!(
                    "         mat {} {mat} {shader} {mask} blended {blended:?} tris {} copies {k}",
                    s.material_id,
                    s.num_indices / 3
                );
            }
        }
    }
    println!(
        "files {files}, with copies {hit_files}, triangles {triangles}, opaque copies dropped {opaque_total}, blended copies kept {blended_total}, opaque copies split by colour {split_total}, gated drop time {all_drop_time:?}"
    );
    Ok(())
}
