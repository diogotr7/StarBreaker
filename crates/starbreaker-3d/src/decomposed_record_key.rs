//! The `record_key` of a material sidecar's submaterial records (WOR-3337).
//!
//! The Blender side identifies a built material by its record. Hashing the
//! record there needs the same float text in Rust and Python, which JSON does
//! not promise, so the exporter hashes it once and writes the result.
//! [`add_record_keys`] runs on the finished sidecar value: a field added to a
//! record afterwards would not be in its key. Format:
//! `docs/decomposed-export-contract.md`, "Record key".

use sha2::{Digest, Sha256};

/// Bytes of the SHA-256 digest that the key keeps.
const KEY_BYTES: usize = 16;

/// Adds `record_key` to each `submaterials[]` record of `sidecar`.
pub(super) fn add_record_keys(sidecar: &mut serde_json::Value) {
    let Some(records) = sidecar.get_mut("submaterials").and_then(|v| v.as_array_mut()) else { return };
    for record in records {
        let key = record_key(record);
        record["record_key"] = key.into();
    }
}

/// The key of `record`, which has no `record_key` yet: lowercase hex of its
/// compact JSON's digest. Sorts the object keys first, so that a build with
/// serde_json's `preserve_order` feature gives the same key.
fn record_key(record: &mut serde_json::Value) -> String {
    record.sort_all_objects();
    let digest = Sha256::digest(record.to_string());
    digest[..KEY_BYTES].iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use serde_json::{Value, json};

    use super::super::{OutputFiles, insert_material_sidecar};

    /// The records of `sidecar` as the exporter writes them to the file.
    fn written_records(sidecar: Value) -> Vec<Value> {
        let mut files = OutputFiles::new();
        let path = insert_material_sidecar(
            &mut files, "Data/Objects/Test/hull_TEX0.materials.json".into(),
            "Data/Objects/Test/hull.mtl".into(), sidecar,
        );
        let written: Value = serde_json::from_slice(&files.get(&path).expect("written sidecar")).unwrap();
        written["submaterials"].as_array().unwrap().clone()
    }

    fn key(record: Value) -> String {
        written_records(json!({"submaterials": [record]}))[0]["record_key"].as_str().unwrap().to_string()
    }

    fn paint() -> Value {
        json!({"index": 0, "submaterial_name": "paint", "public_params": {"WearBlendBase": 0.1, "Tiling": 3},
               "shader_graph": {"variant_key": "a"}})
    }

    #[test]
    fn the_same_record_gets_the_same_key() {
        // The digest itself, so that a change of the format shows here.
        assert_eq!(key(json!({"b": 0.1, "a": [1, null]})), "61cc664a5802cf12249704d677b8ab85");
        assert_eq!(key(paint()), key(paint()));
        let reordered = json!({"shader_graph": {"variant_key": "a"}, "submaterial_name": "paint",
                               "public_params": {"Tiling": 3, "WearBlendBase": 0.1}, "index": 0});
        assert_eq!(key(paint()), key(reordered));
    }

    #[test]
    fn a_different_record_gets_a_different_key() {
        let mut keys = HashSet::from([key(paint())]);
        for (pointer, value) in [
            ("/index", json!(1)),
            ("/submaterial_name", json!("trim")),
            ("/public_params/WearBlendBase", json!(0.100_000_000_000_000_02)),
            ("/shader_graph/variant_key", json!("b")),
        ] {
            let mut changed = paint();
            *changed.pointer_mut(pointer).unwrap() = value;
            assert!(keys.insert(key(changed)), "{pointer} is not in the key");
        }
    }

    /// The key is per record: what the sidecar says beside it (the package's
    /// palette file, the other records) does not change it. No other field moves.
    #[test]
    fn the_key_is_an_extra_field_of_its_own_record_only() {
        let trim = json!({"index": 1, "submaterial_name": "trim"});
        let records = written_records(json!({
            "palette_contract": {"shared_manifest": "Packages/Other/palettes.json"},
            "submaterials": [paint(), trim],
        }));
        assert_eq!(records[0]["record_key"], key(paint()));
        for (mut record, source) in records.into_iter().zip([paint(), trim]) {
            assert!(record.as_object_mut().unwrap().remove("record_key").is_some());
            assert_eq!(record, source);
        }
    }
}
