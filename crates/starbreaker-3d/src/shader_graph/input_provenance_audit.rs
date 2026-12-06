//! Explicit-archive proof of exported graph provenance for indexed rows.
//! The ignored audit serializes real IndexEntry assumptions without changing
//! production binding rules or treating exporter success as source-only parity.

use super::*;
use std::io::Write;

/// SB_INPUT_P4K: archive; SB_INPUT_IDS: JSON path/index pairs; SB_INPUT_OUT: JSONL.
#[test]
#[ignore = "requires explicit archive and evidence paths"]
fn indexed_input_provenance() {
    let p4k = MappedP4k::open(std::env::var("SB_INPUT_P4K").unwrap()).unwrap();
    let rows: Vec<(String, usize)> =
        serde_json::from_slice(&std::fs::read(std::env::var("SB_INPUT_IDS").unwrap()).unwrap())
            .unwrap();
    let mut out = std::io::BufWriter::new(
        std::fs::File::create(std::env::var("SB_INPUT_OUT").unwrap()).unwrap(),
    );
    let mut graphs = ShaderGraphs::open(&p4k, None).unwrap();
    for (path, index) in rows {
        let mtl = load_material_file(&p4k, &path).unwrap();
        let sub = &mtl.materials[index];
        let table = graphs.shared.table(&sub.shader).unwrap();
        let prepared = graphs.prepare(table, sub).unwrap();
        let record = survey_record_of(&p4k, sub);
        let mut files = OutputFiles::new();
        let files = Mutex::new(&mut files);
        let (entry, _) = graphs
            .shared
            .material(
                &files,
                &p4k,
                graphs.shared.opened().unwrap(),
                sub,
                &record,
                &prepared,
            )
            .unwrap();
        let (graph, _, provenance) = graphs.material_graph_inventory(&p4k, sub).unwrap();
        let serialized = serde_json::to_value(&entry).unwrap();
        assert_eq!(graph, serialized["graph"]);
        for field in ["assumed", "no_flat", "missing_runtime"] {
            let expected = serialized.get(field).cloned().unwrap_or_else(|| {
                if field == "missing_runtime" { serde_json::json!([]) } else { serde_json::Value::Null }
            });
            assert_eq!(provenance[field], expected, "{path}:{index} {field}");
        }
        writeln!(
            out,
            "{}",
            serde_json::json!({"path":path,"index":index,"entry":entry})
        )
        .unwrap();
    }
}
