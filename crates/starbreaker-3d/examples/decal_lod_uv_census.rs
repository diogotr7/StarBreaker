//! Census of the decals whose broken LOD0 texture coordinates the export
//! replaces with those of LOD1 (WOR-3616).
//!
//! ```text
//! cargo run -p starbreaker-3d --example decal_lod_uv_census -- <Data.p4k> [path prefix]
//! ```
//!
//! Runs `starbreaker_3d::take_lod1_decal_uvs` on every LOD0 `.cgam` / `.cgfm` /
//! `.skinm` under the prefix (default `Data\Objects\`) that has a LOD1, and
//! prints one line per changed decal, then the totals.

use std::error::Error;

use rayon::prelude::*;
use starbreaker_p4k::MappedP4k;

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let p4k_path = args.next().ok_or("usage: decal_lod_uv_census <Data.p4k> [path prefix]")?;
    let prefix = args.next().unwrap_or_else(|| r"Data\Objects\".to_owned()).to_lowercase();
    let p4k = MappedP4k::open(&p4k_path)?;
    let candidates = p4k
        .entries()
        .iter()
        .filter_map(|entry| {
            let name = entry.name.to_lowercase();
            let (stem, extension) = name.rsplit_once('.')?;
            let wanted = name.starts_with(&prefix) && matches!(extension, "cgam" | "cgfm" | "skinm");
            let lod1 = wanted.then(|| p4k.entry_case_insensitive(&format!("{stem}_lod1.{extension}")))??;
            Some((entry, lod1))
        })
        .collect::<Vec<_>>();
    // One line per changed decal of a file; `None` for a file that has no readable mesh.
    let lines = candidates
        .par_iter()
        .map(|(entry, lod1)| {
            let geom_path = &entry.name[..entry.name.len() - 1];
            let metadata = p4k.entry_case_insensitive(geom_path).and_then(|e| p4k.read(e).ok());
            let parse = |entry| {
                let bytes = p4k.read(entry).ok()?;
                starbreaker_3d::parse_skin_pair(&bytes, metadata.as_deref()).ok()
            };
            let materials = starbreaker_3d::resolve_material(&p4k, "", geom_path, metadata.as_deref());
            if !materials.as_ref().is_some_and(|m| m.materials.iter().any(|m| m.is_decal())) {
                return Some(Vec::new()); // no decal: the rule cannot change it
            }
            let mut mesh = parse(entry)?;
            let changed = starbreaker_3d::take_lod1_decal_uvs(&mut mesh, materials.as_ref(), || parse(lod1));
            let line = |(node, slot): (u16, u32)| {
                let material = materials.as_ref().and_then(|m| m.materials.get(slot as usize)).map_or("?", |m| m.name.as_str());
                format!("{} node {node} slot {slot} {material}", entry.name)
            };
            Some(changed.into_iter().map(line).collect::<Vec<_>>())
        })
        .collect::<Vec<_>>();
    for line in lines.iter().flatten().flatten() {
        println!("{line}");
    }
    println!(
        "files with a LOD1 {}, unread {}, changed files {}, changed decals {}",
        lines.len(),
        lines.iter().filter(|l| l.is_none()).count(),
        lines.iter().flatten().filter(|l| !l.is_empty()).count(),
        lines.iter().flatten().flatten().count(),
    );
    Ok(())
}
