//! Census of the material a baked `.soc` placement names (u16 at object offset +170).
//!
//! Usage: cargo run -p starbreaker-3d --example included_material_census -- <Data.p4k> <out.tsv> [path filter]
//! Tests the reading "+170 = index into the material table" on every container, and
//! compares it with the material the `.cgf` names. One TSV row per container and `.cgf`.
use rayon::prelude::*;
use starbreaker_3d::{IncludedObjects, mtl};
use starbreaker_chunks::{ChunkFile, known_types::crch};
use starbreaker_p4k::{MappedP4k, P4kArchive, P4kEntry};
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

type Counts = BTreeMap<String, usize>;
type Rows = BTreeMap<String, usize>;
type Names = Mutex<HashMap<String, Option<String>>>;

/// Archive path of `name`, in lower case, when the archive has it.
fn existing(p4k: &MappedP4k, name: &str) -> Option<String> {
    let mut path = name.replace('/', "\\").to_lowercase();
    if !path.starts_with("data\\") { path = format!("data\\{path}"); }
    if !path.ends_with(".mtl") { path.push_str(".mtl"); }
    p4k.entry_case_insensitive(&path).map(|_| path)
}

/// The material the `.cgf` itself names: a bare name is next to the `.cgf`.
fn native(p4k: &MappedP4k, cgf: &str, names: &Names) -> Option<String> {
    let key = cgf.to_lowercase();
    if let Some(hit) = names.lock().unwrap().get(&key) { return hit.clone(); }
    let mut path = cgf.replace('/', "\\");
    if !path.to_lowercase().starts_with("data\\") { path = format!("Data\\{path}"); }
    let found = p4k.entry_case_insensitive(&path)
        .and_then(|e| p4k.read(e).ok())
        .and_then(|b| mtl::extract_mtl_name(&b))
        .and_then(|n| {
            let full = if n.contains(['/', '\\']) { n } else { format!("{}\\{n}", path.rsplit_once('\\')?.0) };
            existing(p4k, &full)
        });
    names.lock().unwrap().insert(key, found.clone());
    found
}

fn scan(p4k: &MappedP4k, entry: &P4kEntry, names: &Names) -> Result<(Counts, Rows), Box<dyn std::error::Error>> {
    let (mut counts, mut rows) = (Counts::new(), Rows::new());
    let bytes = p4k.read(entry)?;
    let archive = P4kArchive::from_bytes(&bytes)?;
    for e in archive.entries().iter().filter(|e| e.name.ends_with(".soc")) {
        let soc = archive.read(e)?;
        let ChunkFile::CrCh(cf) = ChunkFile::from_bytes(&soc)? else { continue };
        for c in cf.chunks().iter().filter(|c| c.chunk_type == crch::INCLUDED_OBJECTS) {
            let io = IncludedObjects::from_bytes(cf.chunk_data(c))?;
            for o in &io.objects {
                let placed = o.material_index.and_then(|i| io.material_paths.get(i as usize));
                let class = match (o.material_index, placed) {
                    (None, _) => "none",
                    (_, Some(_)) => "in table",
                    _ => "OUT of table",
                };
                *counts.entry(format!("material index: {class}")).or_default() += 1;
                let Some(placed) = placed else { continue };
                let Some(cgf) = io.cgf_paths.get(o.cgf_index as usize) else { continue };
                let (own, placed_file) = (native(p4k, cgf, names), existing(p4k, placed));
                let verdict = match (&own, &placed_file) {
                    (_, None) => "placed material missing",
                    (None, Some(_)) => "GAINS",
                    (Some(a), Some(b)) if a == b => "same",
                    _ => "DIFFERS",
                };
                *counts.entry(format!("compare: {verdict}")).or_default() += 1;
                if verdict != "same" {
                    *rows.entry(format!("{verdict}\t{}\t{cgf}\t{placed}\t{}", entry.name, own.unwrap_or_default())).or_default() += 1;
                }
            }
        }
    }
    Ok((counts, rows))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let usage = "usage: <Data.p4k> <out.tsv> [path filter]";
    let (path, out) = (args.next().ok_or(usage)?, args.next().ok_or(usage)?);
    let filter = args.next().unwrap_or_default().to_lowercase();
    let p4k = MappedP4k::open(&path)?;
    let entries: Vec<&P4kEntry> = p4k.entries().iter().filter(|e| {
        let name = e.name.to_lowercase();
        name.ends_with(".socpak") && name.contains(&filter)
    }).collect();
    let names = Names::default();
    let results: Vec<_> = entries.par_iter()
        .map(|e| scan(&p4k, e, &names).map_err(|err| format!("{}: {err}", e.name)))
        .collect();
    let (mut counts, mut rows) = (Counts::new(), Rows::new());
    for result in results {
        match result {
            Ok((c, r)) => {
                for (k, v) in c { *counts.entry(k).or_default() += v; }
                rows.extend(r);
            }
            Err(e) => { eprintln!("{e}"); *counts.entry("container failed".into()).or_default() += 1; }
        }
    }
    std::fs::write(&out, rows.iter().map(|(k, v)| format!("{k}\t{v}\n")).collect::<String>())?;
    println!("{} containers", entries.len());
    for (k, v) in counts { println!("{v:>9}  {k}"); }
    Ok(())
}
