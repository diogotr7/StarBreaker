//! LIVE corpus guard for geometry retention and independently framed projectors.
//!
//! Usage: cargo run -p starbreaker-3d --example projector_corpus -- <Data.p4k>
//! Compares every IncludedObjects chunk with the frozen base geometry cursor.
//! Prints aggregate evidence only; no decoded records or game assets are saved.
#[path = "projector_corpus/legacy.rs"]
mod legacy;
use starbreaker_3d::IncludedObjects;
use starbreaker_chunks::{ChunkFile, known_types::crch};
use starbreaker_p4k::{MappedP4k, P4kArchive};
use std::collections::{BTreeMap, BTreeSet};

fn material_path(source: &str) -> String {
    let mut path = source.replace('\\', "/");
    if !path.to_ascii_lowercase().ends_with(".mtl") {
        path.push_str(".mtl");
    }
    if !path.to_ascii_lowercase().starts_with("data/") {
        path = format!("Data/{path}");
    }
    path
}

fn has_decal(xml: &starbreaker_cryxml::CryXml<'_>, node: &starbreaker_cryxml::CryXmlNode) -> bool {
    xml.node_attributes(node)
        .any(|(k, v)| k == "Shader" && v.eq_ignore_ascii_case("Decal"))
        || xml.node_children(node).any(|child| has_decal(xml, child))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .ok_or("usage: projector_corpus <Data.p4k>")?;
    let metadata = std::fs::metadata(&path)?;
    let p4k = MappedP4k::open(&path)?;
    let mut chunks = 0usize;
    let mut geometry = 0usize;
    let mut base_geometry = 0usize;
    let mut projectors = 0usize;
    let mut previous_chunks = 0usize;
    let mut previous_projectors = 0usize;
    let mut previous_retained = 0usize;
    let mut previous_refused = 0usize;
    let mut refused_chunks = 0usize;
    let mut refusals = BTreeMap::<String, usize>::new();
    let mut versions = BTreeMap::<u32, usize>::new();
    let mut materials = BTreeSet::new();
    let mut max_norm_error = 0f64;
    let mut max_extent_error = 0f64;
    let mut max_relative_extent_error = 0f64;
    let mut extent_outliers = 0usize;
    let mut groups = BTreeMap::<String, [usize; 2]>::new();
    let mut material_groups = BTreeMap::<String, BTreeMap<String, usize>>::new();
    let diagnostics = std::env::args().any(|arg| arg == "--diagnostics");
    for entry in p4k.entries().iter().filter(|e| e.name.ends_with(".socpak")) {
        let bytes = p4k.read(entry)?;
        let pak = P4kArchive::from_bytes(&bytes)?;
        for e in pak.entries().iter().filter(|e| e.name.ends_with(".soc")) {
            let soc = pak.read(e)?;
            let ChunkFile::CrCh(cf) = ChunkFile::from_bytes(&soc)? else {
                continue;
            };
            for c in cf
                .chunks()
                .iter()
                .filter(|c| c.chunk_type == crch::INCLUDED_OBJECTS)
            {
                assert_eq!(
                    (c.version, c.big_endian),
                    (1, false),
                    "unsupported corpus chunk layout"
                );
                let data = cf.chunk_data(c);
                let base = legacy::scan(data);
                let io = IncludedObjects::from_bytes(data)?;
                assert_eq!(
                    io.objects.len(),
                    base.geometry,
                    "geometry regression in {} / {}",
                    entry.name,
                    e.name
                );
                let tables =
                    io.cgf_paths.len() + io.material_paths.len() + io.tint_palette_paths.len();
                let v = u32::from_le_bytes(data[12 + 256 * tables..16 + 256 * tables].try_into()?);
                *versions.entry(v).or_default() += 1;
                chunks += 1;
                base_geometry += base.geometry;
                geometry += io.objects.len();
                projectors += io.projectors.len();
                refused_chunks += usize::from(!io.projector_refusals.is_empty());
                for refusal in &io.projector_refusals {
                    *refusals.entry(refusal.reason.clone()).or_default() += 1;
                }
                if diagnostics && base.uncertain {
                    eprintln!("PREVIOUS_HEAD_REJECTED {} / {} geometry={}", entry.name, e.name, base.geometry);
                }
                if !base.uncertain {
                    previous_chunks += 1;
                    previous_projectors += base.projector_offsets.len();
                    let accepted: BTreeSet<_> =
                        io.projectors.iter().map(|p| p.record_offset).collect();
                    for &offset in &base.projector_offsets {
                        if accepted.contains(&offset) {
                            previous_retained += 1;
                        } else {
                            assert!(
                                !io.projector_refusals.is_empty(),
                                "unexplained prior projector loss"
                            );
                            previous_refused += 1;
                        }
                    }
                }
                for p in &io.projectors {
                    let q = glam::DQuat::from_array(p.rotation_xyzw);
                    max_norm_error = max_norm_error.max((q.length_squared() - 1.).abs());
                    let predicted =
                        glam::DMat3::from_quat(q).abs() * glam::DVec3::splat(p.source_size);
                    let extent = (glam::DVec3::from_array(p.authoring_bounds[1])
                        - glam::DVec3::from_array(p.authoring_bounds[0]))
                        / 2.;
                    let error = (predicted - extent).abs().max_element();
                    max_extent_error = max_extent_error.max(error);
                    // Relative tolerance accounts for subtraction of large authoring coordinates.
                    let scale = p
                        .authoring_bounds
                        .iter()
                        .flatten()
                        .map(|v| v.abs())
                        .fold(1., f64::max);
                    max_relative_extent_error = max_relative_extent_error.max(error / scale);
                    let outlier = usize::from(error / scale > 1e-10);
                    extent_outliers += outlier;
                    let group = format!(
                        "version_{v}_previous_{}",
                        !base.uncertain && base.projector_offsets.contains(&p.record_offset)
                    );
                    let counts = groups.entry(group.clone()).or_default();
                    counts[0] += 1;
                    counts[1] += outlier;
                    *material_groups
                        .entry(material_path(&p.material_path))
                        .or_default()
                        .entry(group)
                        .or_default() += 1;
                    let mut rebuilt = 16u32.to_le_bytes().to_vec();
                    for v in p.authoring_bounds.iter().flatten() {
                        rebuilt.extend(v.to_le_bytes());
                    }
                    rebuilt.extend(p.unknown_header);
                    for v in p.rotation_xyzw.iter().chain(p.position.iter()) {
                        rebuilt.extend(v.to_le_bytes());
                    }
                    rebuilt.extend(p.source_size.to_le_bytes());
                    rebuilt.extend(p.material_index.to_le_bytes());
                    rebuilt.extend(p.unknown_tail);
                    assert_eq!(rebuilt, data[p.record_offset..p.record_offset + 136]);
                    materials.insert(material_path(&p.material_path));
                }
            }
        }
    }
    let mut unresolved = 0;
    let mut non_decal = 0;
    let mut material_failures = BTreeMap::<String, [usize; 2]>::new();
    for path in &materials {
        match p4k.read_file(&path.replace('/', "\\")) {
            Ok(bytes) => {
                let xml = starbreaker_cryxml::from_bytes(&bytes)?;
                if !has_decal(&xml, xml.root()) {
                    non_decal += 1;
                    for (group, count) in &material_groups[path] {
                        material_failures.entry(group.clone()).or_default()[1] += count;
                    }
                    if diagnostics {
                        eprintln!("NON_DECAL {path}");
                    }
                }
            }
            Err(error) => {
                unresolved += 1;
                for (group, count) in &material_groups[path] {
                    material_failures.entry(group.clone()).or_default()[0] += count;
                }
                if diagnostics {
                    eprintln!("UNRESOLVED {path}: {error}");
                }
            }
        }
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "archive_bytes": metadata.len(), "chunks_ok": chunks, "base_chunks_ok": chunks,
            "base_geometry": base_geometry, "geometry": geometry, "projectors": projectors,
            "previous_head_chunks_ok": previous_chunks, "previous_head_projectors": previous_projectors,
            "previous_projectors_retained": previous_retained, "previous_projectors_explicitly_refused": previous_refused,
            "chunks_with_refusals": refused_chunks, "refusals": refusals, "serialization_versions": versions,
            "distinct_materials": materials.len(), "unresolved_materials": unresolved, "non_decal_materials": non_decal,
            "max_quaternion_norm_error": max_norm_error, "max_extent_error": max_extent_error,
            "max_relative_extent_error": max_relative_extent_error, "extent_outliers": extent_outliers,
            "projector_groups_count_and_extent_outliers": groups,
            "material_group_unresolved_and_non_decal_records": material_failures,
            "lossless_byte_roundtrip": true, "projector_resynchronisation": false,
        }))?
    );
    assert!(max_norm_error < 1e-12);
    Ok(())
}
