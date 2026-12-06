//! Audit authored numeric sources consumed by shipped shader binding tables.
//! Usage: shader_material_attributes <Data.p4k>. JSONL lists invalid values;
//! stderr lists consumers and coverage. Missing sources retain their table rules.

use std::collections::{BTreeMap, BTreeSet};

use starbreaker_3d::mtl::{AuthoredAttribute, PublicParam, parse_mtl, resolve_layer_submaterial};
use starbreaker_3d::shader_graph::load_material_file;
use starbreaker_p4k::MappedP4k;
use starbreaker_shadergraph::binding::{FieldRule, tables};

#[derive(Default)]
struct Consumers {
    own: BTreeSet<String>,
    params: BTreeSet<String>,
    layer: BTreeSet<String>,
    layer_material: BTreeSet<String>,
    layer_params: BTreeSet<String>,
}

fn fields(fields: &[FieldRule], material: &mut BTreeSet<String>, params: &mut BTreeSet<String>, layer: &mut BTreeSet<String>) {
    for field in fields {
        for source in field.factors.iter().chain(field.zero_when.keys()) {
            if let Some(name) = source.strip_prefix("material.") { material.insert(name.into()); }
            if let Some(name) = source.strip_prefix("param.") { params.insert(name.into()); }
            if let Some(name) = source.strip_prefix("layer.") { layer.insert(name.into()); }
        }
    }
}

fn attributes(raw: &[AuthoredAttribute]) -> BTreeMap<&str, &str> {
    raw.iter().map(|a| (a.name.as_str(), a.value.as_str())).collect()
}

fn parameters(raw: &[PublicParam]) -> BTreeMap<&str, &str> {
    raw.iter().map(|a| (a.name.as_str(), a.value.as_str())).collect()
}

fn check(
    raw: BTreeMap<&str, &str>, consumers: &BTreeSet<String>, context: &serde_json::Value,
    authored: &mut usize, invalid: &mut usize,
) {
    for source in consumers {
        let (base, index) = source.rsplit_once('.').and_then(|(base, i)| Some((base, i.parse::<usize>().ok()?)))
            .unwrap_or((source, 0));
        // The binding gives a full-name source precedence over an indexed base.
        let entry = raw.get_key_value(source.as_str()).map(|(name, value)| (*name, *value, 0))
            .or_else(|| raw.get(base).map(|value| (base, *value, index)));
        let Some((attribute, value, index)) = entry else { continue };
        *authored += 1;
        let numbers: Option<Vec<f32>> = value.split(',').map(|p| p.trim().parse::<f32>().ok().filter(|v| v.is_finite())).collect();
        if numbers.as_ref().is_some_and(|v| v.get(index).is_some()) { continue }
        *invalid += 1;
        let mut row = context.clone();
        row["source"] = source.clone().into();
        row["attribute"] = attribute.into();
        row["value"] = value.into();
        println!("{row}");
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args().nth(1).ok_or("usage: shader_material_attributes <Data.p4k>")?;
    let p4k = MappedP4k::open(&path)?;
    let mut by_family = BTreeMap::new();
    for table in tables()? {
        let mut consumers = Consumers::default();
        for rule in table.material_attributes.values() {
            // Slot tiling/matrices are synthesized from TexMod, not raw material attributes.
            if !rule.attribute.contains("Tiling") && !rule.attribute.contains("Matrix") {
                consumers.own.insert(rule.attribute.clone());
            }
            if let Some(control) = &rule.controlled_with { consumers.own.insert(control.clone()); }
        }
        for word in table.material_words.values() {
            fields(word, &mut consumers.own, &mut consumers.params, &mut BTreeSet::new());
        }
        for word in table.layer_words.values() {
            fields(word, &mut consumers.layer_material, &mut consumers.layer_params, &mut consumers.layer);
        }
        eprintln!("{}", serde_json::json!({"family":table.family,"attributes":consumers.own,"packed_params":consumers.params,
            "layer_attributes":consumers.layer,"layer_material_attributes":consumers.layer_material,"layer_params":consumers.layer_params}));
        by_family.insert(table.family.to_ascii_lowercase(), consumers);
    }
    let (mut files, mut materials, mut authored, mut invalid, mut errors, mut unresolved) = (0, 0, 0, 0, 0, 0);
    let mut layer_files = BTreeMap::new();
    for entry in p4k.entries().iter().filter(|e| e.name.to_ascii_lowercase().ends_with(".mtl")) {
        files += 1;
        let mtl = match parse_mtl(&p4k.read(entry)?) {
            Ok(mtl) => mtl,
            Err(error) => {
                errors += 1;
                println!("{}", serde_json::json!({"path":entry.name,"parse_error":error.to_string()}));
                continue;
            }
        };
        for (index, sub) in mtl.materials.iter().enumerate() {
            materials += 1;
            let Some(consumers) = by_family.get(&sub.shader.to_ascii_lowercase()) else { continue };
            let context = serde_json::json!({"path":entry.name,"index":index,"family":sub.shader,"submaterial":sub.name,"scope":"material"});
            check(attributes(&sub.authored_attributes), &consumers.own, &context, &mut authored, &mut invalid);
            check(parameters(&sub.public_params), &consumers.params, &context, &mut authored, &mut invalid);
            for layer in &sub.layers {
                let mut context = context.clone();
                context["layer"] = layer.name.clone().into();
                context["scope"] = "layer".into();
                check(attributes(&layer.authored_attributes), &consumers.layer, &context, &mut authored, &mut invalid);
                if consumers.layer_material.is_empty() && consumers.layer_params.is_empty() { continue }
                let Some(mtl) = layer_files.entry(layer.path.clone()).or_insert_with(|| load_material_file(&p4k, &layer.path)) else {
                    unresolved += 1;
                    eprintln!("{}", serde_json::json!({"unresolved_layer":layer.path,"path":entry.name,"index":index}));
                    continue;
                };
                let Some(material) = resolve_layer_submaterial(&mtl, &layer.sub_material) else {
                    return Err("empty layer material file".into());
                };
                context["scope"] = "layer_material".into();
                check(attributes(&material.authored_attributes), &consumers.layer_material, &context, &mut authored, &mut invalid);
                check(parameters(&material.public_params), &consumers.layer_params, &context, &mut authored, &mut invalid);
            }
        }
    }
    eprintln!("{}", serde_json::json!({"files":files,"materials":materials,"authored_source_reads":authored,
        "invalid_source_reads":invalid,"parse_errors":errors,"unresolved_layer_files":unresolved}));
    Ok(())
}
