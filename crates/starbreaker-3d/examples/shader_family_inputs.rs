//! Inventory authored inputs of selected shader families without translating graphs.
//!
//! `shader_family_inputs <Data.p4k> <family,family,...>` scans material files and
//! emits JSON counts of generation flags, public parameters, material attributes
//! and texture slots. Values stay as authored strings: absent and malformed values
//! are never replaced by defaults. Unreadable material paths are reported separately.

use std::collections::{BTreeMap, BTreeSet};

use starbreaker_3d::shader_graph::load_material_file;
use starbreaker_p4k::MappedP4k;

#[derive(Default, serde::Serialize)]
struct Family {
    rows: usize,
    flags: BTreeMap<String, usize>,
    flag_sets: BTreeMap<String, usize>,
    parameters: BTreeMap<String, BTreeMap<String, usize>>,
    attributes: BTreeMap<String, BTreeMap<String, usize>>,
    slots: BTreeMap<String, usize>,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [path, families] = args.as_slice() else {
        return Err("usage: shader_family_inputs <Data.p4k> <family,family,...>".into());
    };
    let wanted: BTreeSet<_> = families.split(',').collect();
    let p4k = MappedP4k::open(path)?;
    let mut out = BTreeMap::<String, Family>::new();
    let mut unreadable = Vec::new();
    let mut files = 0;
    for entry in p4k.entries().iter().filter(|e| e.name.to_ascii_lowercase().ends_with(".mtl")) {
        files += 1;
        let Some(material) = load_material_file(&p4k, &entry.name) else {
            unreadable.push(&entry.name);
            continue;
        };
        for sub in material.materials.iter().filter(|s| wanted.contains(s.shader.as_str())) {
            let family = out.entry(sub.shader.clone()).or_default();
            family.rows += 1;
            *family.flag_sets.entry(sub.string_gen_mask.clone()).or_default() += 1;
            for flag in sub.string_gen_mask.split('%').map(str::trim).filter(|s| !s.is_empty()) {
                *family.flags.entry(flag.to_owned()).or_default() += 1;
            }
            for param in &sub.public_params {
                *family.parameters.entry(param.name.clone()).or_default().entry(param.value.clone()).or_default() += 1;
            }
            for attr in &sub.authored_attributes {
                *family.attributes.entry(attr.name.clone()).or_default().entry(attr.value.clone()).or_default() += 1;
            }
            // Count a slot once per material, even when malformed input repeats it.
            let slots: BTreeSet<_> = sub.texture_slots.iter().map(|s| s.slot.clone()).collect();
            for slot in slots {
                *family.slots.entry(slot).or_default() += 1;
            }
        }
    }
    println!("{}", serde_json::to_string_pretty(&serde_json::json!({
        "material_files": files, "unreadable": unreadable, "families": out,
    }))?);
    Ok(())
}
