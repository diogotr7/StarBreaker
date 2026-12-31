//! Explicit-data audit of material values, vertex assumptions and re-probed inputs.
//! Ignored tests write row evidence to caller-selected files; no game values are embedded.

use super::*;
use std::io::Write;

fn evidence(graphs: &mut ShaderGraphs, p4k: &MappedP4k, path: &str, index: usize) -> serde_json::Value {
    let file = load_material_file(p4k, path).unwrap();
    let sub = &file.materials[index];
    let table = graphs.shared.table(sub).unwrap();
    let p = graphs.prepare(table, sub).unwrap();
    let source = graphs.shared.opened().unwrap();
    let values = graphs.shared.values(source, table, sub, true);
    let t = &graphs.shared.tables[table];
    let binding = TableBinding::new(t, &values);
    let matrices: BTreeMap<_, _> = t.material_attributes.iter()
        .filter(|(_, rule)| rule.attribute.contains("TexCoordMatrix"))
        .map(|(leaf, rule)| (leaf.clone(), serde_json::json!({"attribute": rule.attribute,
            "value": binding.value(Kind::F, leaf).map(f32::from_bits)}))).collect();
    let assumptions: BTreeMap<_, _> = p.pixel.assumed.iter().map(|(leaf, assumptions)| {
        (leaf.clone(), assumptions.iter().map(|a| serde_json::json!({"leaf": a.leaf,
            "probe": f32::from_bits(a.bits), "material": binding.value(a.kind, &a.leaf).map(f32::from_bits)})).collect::<Vec<_>>())
    }).collect();
    let failures = binding.assumption_failures(&p.pixel.assumed);
    let (mesh, effective_failures) = graphs.shared.material_mesh(source, table, &p.pixel, &values);
    let export = graphs.material_graph(p4k, sub).map(|g| g["variant_key"].clone());
    serde_json::json!({"path":path,"index":index,"family":sub.shader,
        "attributes":values.attributes,"matrices":matrices,"assumptions":assumptions,
        "failures":failures,"effective_failures":effective_failures,
        "probe_mesh":format!("{:?}",p.pixel.mesh),"material_mesh":format!("{mesh:?}"),"export":export})
}

/// SB_PROBE_P4K, SB_PROBE_IDS (JSON path/index pairs), SB_PROBE_OUT.
#[test]
#[ignore = "requires explicit game archive and evidence destinations"]
fn matrix_rows() {
    let p4k = MappedP4k::open(std::env::var("SB_PROBE_P4K").unwrap()).unwrap();
    let ids: Vec<(String, usize)> = serde_json::from_slice(&std::fs::read(std::env::var("SB_PROBE_IDS").unwrap()).unwrap()).unwrap();
    let mut out = std::io::BufWriter::new(std::fs::File::create(std::env::var("SB_PROBE_OUT").unwrap()).unwrap());
    for order in ["forward", "reverse", "isolated"] {
        let mut graphs = ShaderGraphs::open(&p4k, None).unwrap();
        let mut rows = ids.clone();
        if order == "reverse" { rows.reverse(); }
        for (path, index) in rows {
            if order == "isolated" { graphs = ShaderGraphs::open(&p4k, None).unwrap(); }
            let mut row = evidence(&mut graphs, &p4k, &path, index);
            row["order"] = order.into();
            writeln!(out, "{row}").unwrap();
            out.flush().unwrap();
        }
    }
}

/// Scan every material file from SB_PROBE_PATHS, including refused records.
/// SB_PROBE_OUT contains every selected lit record and exact changed classes.
#[test]
#[ignore = "requires explicit game archive and complete material file list"]
fn lit_rows() {
    let p4k = MappedP4k::open(std::env::var("SB_PROBE_P4K").unwrap()).unwrap();
    let graphs = ShaderGraphs::open(&p4k, None).unwrap();
    let paths = std::fs::read_to_string(std::env::var("SB_PROBE_PATHS").unwrap()).unwrap();
    let mut out = std::io::BufWriter::new(std::fs::File::create(std::env::var("SB_PROBE_OUT").unwrap()).unwrap());
    let source = graphs.shared.opened().unwrap();
    let mut probes = HashMap::new();
    let mut repeats = HashMap::new();
    let mut cuts = HashMap::new();
    let mut changed_ids = HashSet::new();
    let mut class_ids = HashSet::new();
    let mut modules = 0;
    let (mut records, mut lit_records, mut changed_records, mut class_records) = (0, 0, 0, 0);
    for (file_index, path) in paths.lines().enumerate() {
        let Some(file) = load_material_file(&p4k, path) else {
            writeln!(out, "{}", serde_json::json!({"path":path,"unreadable":true})).unwrap();
            continue;
        };
        for (index, sub) in file.materials.iter().enumerate() {
            records += 1;
            let Ok(table) = graphs.shared.table(sub) else { continue };
            let t = &graphs.shared.tables[table];
            let Some(lit) = &t.lit else { continue };
            let flags = graphs.shared.flags(source, table, sub);
            if !lit.lights(&flags) { continue; }
            let selected = match graphs.shared.selected(source, table, sub) {
                Ok(selected) => selected,
                Err(error) => {
                    writeln!(out, "{}", serde_json::json!({"path":path,"index":index,"family":sub.shader,"selection_error":error})).unwrap();
                    continue;
                }
            };
            if selected.blend.is_none() { continue; }
            lit_records += 1;
            // The alpha module has no lit cut, but still contributes input
            // classes to its selected lit material's count.
            for (pass, pixel) in std::iter::once(("colour", &selected.colour))
                .chain(selected.alpha.iter().map(|p| ("alpha", p)))
            {
                modules += 1;
                let key = format!("{table} {} {} {} {:?}",pixel.hash,pixel.gl,pixel.rt,selected.vertex_entry);
                let old = probes.entry(key.clone()).or_insert_with(|| source.pixel_inputs(&t.family,
                    selected.vertex_entry.as_deref(),t.domain_entry.as_deref(),&t.vertex_instance,select::MeshRule::of(t),pixel));
                let values = graphs.shared.values(source, table, sub, true);
                let binding = TableBinding::new(t, &values);
                let new_key = format!("{key} {values:?}");
                let new = repeats.entry(new_key).or_insert_with(|| source.pixel_inputs_with(&t.family,
                    selected.vertex_entry.as_deref(),t.domain_entry.as_deref(),&t.vertex_instance,select::MeshRule::of(t),pixel,
                    &|kind, leaf| binding.vertex_value(kind, leaf), &|leaf| binding.moving(leaf).is_some(), &|leaf| t.object_word_bits(leaf)));
                let mut row = serde_json::json!({"path":path,"index":index,"family":sub.shader,"hash":pixel.hash,"pass":pass});
                match (old, new) {
                    (Ok((old, _)), Ok(new)) => {
                        let leaves: BTreeSet<_> = old.keys().chain(new.keys()).collect();
                        let mut changes = Vec::new();
                        let mut class_changed = false;
                        for leaf in leaves {
                            let before = old.get(leaf);
                            let after = new.get(leaf);
                            if before == after { continue; }
                            let changed = before.map(std::mem::discriminant) != after.map(std::mem::discriminant);
                            class_changed |= changed;
                            changes.push(serde_json::json!({"leaf":leaf,"old":format!("{before:?}"),
                                "new":format!("{after:?}"),"class_changed":changed}));
                        }
                        if !changes.is_empty() { changed_ids.insert((path.to_owned(), index)); }
                        if class_changed { class_ids.insert((path.to_owned(), index)); }
                        changed_records = changed_ids.len();
                        class_records = class_ids.len();
                        if !changes.is_empty() && pass == "colour" {
                            // Compare the role cut itself, rather than infer a role
                            // error from a UV or constant class change alone.
                            let mut cut = |inputs| {
                                let mesh = t.pixel_sources(inputs);
                                let key = format!("{table} {} {:?} {mesh:?}", pixel.hash, selected.blend);
                                cuts.entry(key).or_insert_with(|| translate_spirv(&pixel.spirv, selected.blend,
                                    Some((lit, &mesh)), &LoopCounts::new()).map(|v| format!("{:?} {:?}",v.lit,v.roots))).clone()
                            };
                            row["probe_cut"] = serde_json::to_value(cut(old)).unwrap();
                            row["material_cut"] = serde_json::to_value(cut(new)).unwrap();
                        }
                        row["changes"] = changes.into();
                    }
                    (old, new) => {
                        row["probe_error"] = serde_json::to_value(old.as_ref().err()).unwrap();
                        row["material_error"] = serde_json::to_value(new.as_ref().err()).unwrap();
                    }
                }
                writeln!(out, "{row}").unwrap();
            }
        }
        if file_index % 500 == 0 {
            eprintln!("files {file_index}, records {records}, lit {lit_records}, changed {changed_records}, class {class_records}");
            out.flush().unwrap();
        }
    }
    writeln!(out, "{}", serde_json::json!({"summary":true,"records":records,"lit_records":lit_records,
        "lit_modules":modules,"changed_records":changed_records,"class_changed_records":class_records,
        "probe_keys":probes.len(),"material_probe_keys":repeats.len()})).unwrap();
    out.flush().unwrap();
    assert!(lit_records > 0);
}
