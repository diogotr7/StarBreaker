//! The paints of ships: material and palette of the hull and of each changed part.
//!
//! Usage: cargo run -p starbreaker-3d --example ship_paints -- <Data.p4k> <out.jsonl> <entity name>...
//! One JSON line per ship (`starbreaker_3d::ship_paint_report`), in the order given.
use std::io::Write;

use rayon::prelude::*;
use starbreaker_datacore::Database;
use starbreaker_p4k::MappedP4k;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [p4k, out, ships @ ..] = args.as_slice() else { return Err("usage: <Data.p4k> <out.jsonl> <entity name>...".into()) };
    let p4k = MappedP4k::open(p4k)?;
    let dcb = p4k.read_file(r"Data\Game2.dcb")?;
    let db = Database::from_bytes(&dcb)?;
    let names = starbreaker_3d::paint_display_names(&db, &p4k);
    let started = std::time::Instant::now();
    // An index holds a cache that threads cannot share.
    let lines: Vec<serde_json::Value> = ships
        .par_chunks(ships.len().div_ceil(8).max(1))
        .flat_map_iter(|ships| {
            let index = starbreaker_3d::archive_entity_index(&db, &p4k);
            ships
                .iter()
                .map(|name| {
                    let started = std::time::Instant::now();
                    let report = match index.find_record(name) {
                        Some(record) => starbreaker_3d::ship_paint_report(&db, &p4k, &index, record, &names)
                            .map_err(|error| error.to_string()),
                        None => Err("no record".to_string()),
                    };
                    let mut line = report.unwrap_or_else(|error| serde_json::json!({"ship": name, "error": error}));
                    line["seconds"] = started.elapsed().as_secs_f32().into();
                    line
                })
                .collect::<Vec<_>>()
        })
        .collect();
    let mut file = std::io::BufWriter::new(std::fs::File::create(out)?);
    for line in &lines {
        writeln!(file, "{line}")?;
    }
    eprintln!("{} ships in {:.1}s", lines.len(), started.elapsed().as_secs_f32());
    Ok(())
}
