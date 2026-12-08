//! LIVE corpus check: is every type-16 projector a cube of half extent `source_size`?
//!
//! Usage: cargo run -p starbreaker-3d --example projector_box_frames -- <Data.p4k>
//! Runs the exporter's own `prove_boxes` on every IncludedObjects chunk and
//! counts direct, authoring-frame and unproved boxes. Prints aggregates only.
use starbreaker_3d::{IncludedObjects, ProjectorBoxEvidence, prove_boxes};
use starbreaker_chunks::{ChunkFile, known_types::crch};
use starbreaker_p4k::{MappedP4k, P4kArchive};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args().nth(1).ok_or("usage: projector_box_frames <Data.p4k>")?;
    let p4k = MappedP4k::open(&path)?;
    let (mut direct, mut frame, mut unproved, mut chunks_unproved) = (0usize, 0usize, 0usize, 0usize);
    for entry in p4k.entries().iter().filter(|e| e.name.ends_with(".socpak")) {
        let bytes = p4k.read(entry)?;
        let pak = P4kArchive::from_bytes(&bytes)?;
        for e in pak.entries().iter().filter(|e| e.name.ends_with(".soc")) {
            let soc = pak.read(e)?;
            let ChunkFile::CrCh(cf) = ChunkFile::from_bytes(&soc)? else { continue };
            for chunk in cf.chunks().iter().filter(|c| c.chunk_type == crch::INCLUDED_OBJECTS) {
                let io = IncludedObjects::from_bytes(cf.chunk_data(chunk))?;
                let boxes = prove_boxes(&io.projectors);
                let missing = boxes.iter().filter(|b| b.is_none()).count();
                chunks_unproved += usize::from(missing > 0);
                unproved += missing;
                for b in boxes.into_iter().flatten() {
                    match b.evidence {
                        ProjectorBoxEvidence::Direct => direct += 1,
                        ProjectorBoxEvidence::AuthoringFrame => frame += 1,
                    }
                }
            }
        }
    }
    let total = direct + frame + unproved;
    println!(
        "{}",
        serde_json::json!({
            "p4k_bytes": std::fs::metadata(&path)?.len(), "projectors": total,
            "box_direct": direct, "box_authoring_frame": frame, "box_unproved": unproved,
            "chunks_with_unproved": chunks_unproved,
            "proved_share": (direct + frame) as f64 / total.max(1) as f64,
        })
    );
    Ok(())
}
