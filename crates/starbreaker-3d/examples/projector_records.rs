//! Validates sampled LIVE type-16 projectors against their bounds and materials.
//! Prints only aggregate evidence and hashes; never dumps decoded game records.
use sha2::{Digest, Sha256};
use starbreaker_3d::IncludedObjects;
use starbreaker_chunks::{ChunkFile, known_types::crch};
use starbreaker_p4k::{MappedP4k, P4kArchive};
use std::collections::BTreeSet;

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().collect();
    if args.len() < 3 {
        return Err("usage: projector_records <Data.p4k> <socpak path> [socpak path...]".into());
    }
    let p4k = MappedP4k::open(&args[1])?;
    for path in &args[2..] {
        let data = p4k.read_file(&path.replace('/', "\\"))?;
        let pak = P4kArchive::from_bytes(&data)?;
        let mut count = 0;
        let mut geometry_count = 0;
        let mut materials = BTreeSet::new();
        let mut norm_error = 0f64;
        let mut extent_error = 0f64;
        let mut transposed_error = 0f64;
        let mut origin_error = 0f64;
        let mut chunks = 0;
        let mut editor_count = 0;
        let mut local_positions = Vec::new();
        let mut local_bounds = None;
        let mut source_hashes = Vec::new();
        for entry in pak.entries() {
            if entry.name.ends_with(".xml")
                && !entry.name.contains('/')
                && !entry.name.contains('\\')
                && !entry.name.ends_with("_editor.xml")
            {
                let xml = pak.read(entry)?;
                let mut reader = quick_xml::Reader::from_reader(xml.as_slice());
                loop {
                    match reader.read_event()? {
                        quick_xml::events::Event::Start(e) | quick_xml::events::Event::Empty(e)
                            if e.name().as_ref() == "ObjectContainer" =>
                        {
                            let mut min = None;
                            let mut max = None;
                            for attr in e.attributes() {
                                let attr = attr?;
                                let vector = || -> Result<[f64; 3], Box<dyn std::error::Error>> {
                                    let values: Vec<f64> = attr
                                        .value
                                        .split(',')
                                        .map(str::parse)
                                        .collect::<Result<_, _>>()?;
                                    Ok(values.try_into().map_err(|_| "expected XYZ bounds")?)
                                };
                                if attr.key.as_ref() == "minBounds" {
                                    min = Some(vector()?);
                                }
                                if attr.key.as_ref() == "maxBounds" {
                                    max = Some(vector()?);
                                }
                            }
                            local_bounds = Some((
                                min.ok_or("missing minBounds")?,
                                max.ok_or("missing maxBounds")?,
                            ));
                        }
                        quick_xml::events::Event::Eof => break,
                        _ => {}
                    }
                }
            }
            if entry.name.ends_with("_editor.xml") {
                let xml = pak.read(entry)?;
                let mut reader = quick_xml::Reader::from_reader(xml.as_slice());
                loop {
                    match reader.read_event()? {
                        quick_xml::events::Event::Empty(e) | quick_xml::events::Event::Start(e)
                            if e.name().as_ref() == "Object" =>
                        {
                            for attr in e.attributes() {
                                let attr = attr?;
                                if attr.key.as_ref() == "type" && attr.value.as_ref() == "Decal" {
                                    editor_count += 1;
                                }
                            }
                        }
                        quick_xml::events::Event::Eof => break,
                        _ => {}
                    }
                }
            }
            if !entry.name.ends_with(".soc") {
                continue;
            }
            let soc = pak.read(entry)?;
            let ChunkFile::CrCh(cf) = ChunkFile::from_bytes(&soc)? else {
                continue;
            };
            for chunk in cf
                .chunks()
                .iter()
                .filter(|c| c.chunk_type == crch::INCLUDED_OBJECTS)
            {
                assert_eq!(chunk.version, 1);
                assert!(!chunk.big_endian);
                let bytes = cf.chunk_data(chunk);
                let io = IncludedObjects::from_bytes(bytes)?;
                chunks += 1;
                geometry_count += io.objects.len();
                source_hashes.push(sha256(bytes));
                let mut origin = None;
                for record in io.projectors {
                    count += 1;
                    local_positions.push(record.position);
                    let q = glam::DQuat::from_array(record.rotation_xyzw);
                    norm_error = norm_error.max((q.length_squared() - 1.).abs());
                    let rotation = glam::DMat3::from_quat(q);
                    let extent = (glam::DVec3::from_array(record.authoring_bounds[1])
                        - glam::DVec3::from_array(record.authoring_bounds[0]))
                        / 2.;
                    let predicted = rotation.abs() * glam::DVec3::splat(record.source_size);
                    let transposed =
                        rotation.transpose().abs() * glam::DVec3::splat(record.source_size);
                    extent_error = extent_error.max((predicted - extent).abs().max_element());
                    transposed_error =
                        transposed_error.max((transposed - extent).abs().max_element());
                    let delta = (glam::DVec3::from_array(record.authoring_bounds[1])
                        + glam::DVec3::from_array(record.authoring_bounds[0]))
                        / 2.
                        - glam::DVec3::from_array(record.position);
                    let first = *origin.get_or_insert(delta);
                    origin_error = origin_error.max((first - delta).abs().max_element());
                    // Reconstruct every byte, including the unknown blocks.
                    let mut rebuilt = 16u32.to_le_bytes().to_vec();
                    for value in record.authoring_bounds.iter().flatten() {
                        rebuilt.extend(value.to_le_bytes());
                    }
                    rebuilt.extend(record.unknown_header);
                    for value in record.rotation_xyzw.iter().chain(record.position.iter()) {
                        rebuilt.extend(value.to_le_bytes());
                    }
                    rebuilt.extend(record.source_size.to_le_bytes());
                    rebuilt.extend(record.material_index.to_le_bytes());
                    rebuilt.extend(record.unknown_tail);
                    assert_eq!(
                        rebuilt,
                        bytes[record.record_offset..record.record_offset + 136]
                    );
                    let material = record.material_path.replace('\\', "/");
                    let material = if material.to_ascii_lowercase().ends_with(".mtl") {
                        material
                    } else {
                        format!("{material}.mtl")
                    };
                    let material = if material.to_ascii_lowercase().starts_with("data/") {
                        material
                    } else {
                        format!("Data/{material}")
                    };
                    materials.insert(material);
                }
            }
        }
        let mut material_shader_rows = 0;
        for material in &materials {
            let bytes = p4k.read_file(&material.replace('/', "\\"))?;
            let xml = starbreaker_cryxml::from_bytes(&bytes)?;
            fn count(
                xml: &starbreaker_cryxml::CryXml<'_>,
                node: &starbreaker_cryxml::CryXmlNode,
            ) -> usize {
                let own = usize::from(
                    xml.node_attributes(node)
                        .any(|(k, v)| k == "Shader" && v.eq_ignore_ascii_case("Decal")),
                );
                own + xml
                    .node_children(node)
                    .map(|n| count(xml, n))
                    .sum::<usize>()
            }
            material_shader_rows += count(&xml, xml.root());
        }
        let (minimum, maximum) = local_bounds.ok_or("no declared local container bounds")?;
        assert!(
            local_positions
                .iter()
                .all(|p| (0..3).all(|axis| p[axis] >= minimum[axis] && p[axis] <= maximum[axis]))
        );
        assert_eq!(count, editor_count, "editor/binary projector count");
        assert!(count > 0);
        assert!(norm_error < 1e-12 && extent_error < 1e-10 && origin_error < 1e-10);
        println!(
            "{}",
            serde_json::json!({
                "socpak": path, "sha256": sha256(&data),
                "included_chunk_sha256": source_hashes, "chunks": chunks,
                "geometry": geometry_count, "projectors": count, "editor_decals": editor_count,
                "distinct_materials_resolved": materials.len(), "decal_shader_rows": material_shader_rows,
                "max_quaternion_norm_error": norm_error, "max_extent_error": extent_error,
                "max_transposed_extent_error": transposed_error, "max_authoring_origin_error": origin_error,
                "lossless_byte_roundtrip": true, "positions_inside_declared_local_bounds": true,
                "receiver_composition": "refused"
            })
        );
    }
    Ok(())
}
