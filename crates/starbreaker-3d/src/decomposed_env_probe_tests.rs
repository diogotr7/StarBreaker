//! Synthetic regressions for probe EXR encoding, source precedence and cached failures.
use super::*;

#[test]
fn probe_zip16_preserves_stacked_half_float_rgb() {
    use exr::prelude::{Compression, FlatSamples, ReadChannels, ReadLayers, Vec2, f16, read};
    use std::io::Cursor;

    // Distinct samples for each channel and pixel across all six synthetic faces.
    let face = 4;
    let height = face * 6;
    let rgb: Vec<f32> = (0..face * height * 3).map(|value| value as f32 / 8.0).collect();
    let rle = super::super::float_rgb_to_exr(face, height, &rgb, true).unwrap();
    let zip16 = encode_probe_cube(face, &rgb).unwrap();
    let read_layer = |bytes: &[u8]| {
        read()
            .no_deep_data()
            .largest_resolution_level()
            .all_channels()
            .first_valid_layer()
            .all_attributes()
            .from_buffered(Cursor::new(bytes))
            .unwrap()
            .layer_data
    };

    for (layer, compression) in [
        (read_layer(&rle), Compression::RLE),
        (read_layer(&zip16), Compression::ZIP16),
    ] {
        assert_eq!(layer.encoding.compression, compression);
        assert_eq!(layer.size, Vec2(face as usize, height as usize));
        let channels = &layer.channel_data.list;
        assert_eq!(channels.len(), 3);
        for (channel, (name, index)) in channels.iter().zip([("B", 2), ("G", 1), ("R", 0)]) {
            assert!(channel.name.eq(name));
            let FlatSamples::F16(samples) = &channel.sample_data else {
                panic!("expected half-float channel {name}");
            };
            let expected = rgb
                .chunks_exact(3)
                .map(|pixel| f16::from_f32(pixel[index]).to_bits());
            let actual = samples.iter().map(|sample| sample.to_bits());
            assert!(
                actual.eq(expected),
                "pixel bits differ in {name} with {compression:?}"
            );
        }
    }
}

const SOURCE: &str = "Data/Synthetic/probe_cm.dds";
const SPECULAR: &str = "Data/Synthetic/probe_cm.exr";
const DIFFUSE: &str = "Data/Synthetic/probe_cm_diff.exr";

fn probe(name: &str, dds: Option<Vec<u8>>) -> EnvironmentProbe {
    let xml = crate::test_xml::encode(&format!(
        r#"<Entities><Entity Name="Synthetic">
          <EntityComponentLightGroup><BakedInLights>
            <EnvironmentProbe Name="{name}"><EntityComponentEnvironmentLight>
              <miscParams cubemapTexture="{SOURCE}"/>
            </EntityComponentEnvironmentLight></EnvironmentProbe>
          </BakedInLights></EntityComponentLightGroup>
        </Entity></Entities>"#
    ));
    let xml = starbreaker_cryxml::from_bytes(&xml).unwrap();
    let mut probe = crate::socpak::environment_probe::extract(&xml).pop().unwrap();
    probe.specular_cube_dds = dds.map(std::sync::Arc::from);
    probe
}

fn archive(dir: &tempfile::TempDir) -> MappedP4k {
    let path = dir.path().join("Data.p4k");
    let bytes = crate::shader_graph::tests::stored_zip(&[("Data\\Synthetic\\stub", b"")]);
    std::fs::write(&path, bytes).unwrap();
    MappedP4k::open(path).unwrap()
}

/// Zero-filled BC6H blocks under a synthetic DX10 cubemap header.
fn cube_dds(face_size: u32) -> Vec<u8> {
    let face_bytes = (face_size / 4).pow(2) * 16;
    let mut bytes = vec![0; 148 + (6 * face_bytes) as usize];
    bytes[..4].copy_from_slice(b"DDS ");
    bytes[84..88].copy_from_slice(b"DX10");
    for (offset, value) in [
        (4, 124), (8, 0xA1007), (12, face_size), (16, face_size),
        (20, face_bytes), (28, 1), (76, 32), (80, 4), (128, 95),
        (132, 3), (136, 4), (140, 1),
    ] {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    bytes
}

#[test]
fn shared_cube_uses_the_first_probes_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let p4k = archive(&dir);
    let mut probes = [
        probe("first", Some(cube_dds(4))),
        probe("second", Some(cube_dds(8))),
    ];
    probes[0].diffuse_cube_dds = Some(cube_dds(8).into());
    probes[1].diffuse_cube_dds = Some(cube_dds(4).into());
    let encode = |probe: &EnvironmentProbe| {
        cube_exr(&p4k, SOURCE, probe.specular_cube_dds.as_deref()).unwrap()
    };
    let expected = encode(&probes[0]);
    let other = encode(&probes[1]);
    assert_ne!(expected, other);

    let mut files = OutputFiles::new();
    let records = probe_records(&probes, &mut files, &p4k, None, &mut CubeCache::new()).unwrap();

    assert_eq!(files.len(), 2);
    assert_eq!(files.get(SPECULAR), Some(expected));
    assert_eq!(files.get(DIFFUSE), Some(other));
    for (record, name) in records.iter().zip(["first", "second"]) {
        assert_eq!(record["name"], name);
        assert_eq!(record["specular_cube"], SPECULAR);
        assert_eq!(record["diffuse_cube"], DIFFUSE);
    }
    assert_eq!(records.len(), probes.len());
}

#[test]
fn missing_cube_warns_once_and_is_cached_for_both_probes() {
    let dir = tempfile::tempdir().unwrap();
    let p4k = archive(&dir);
    let probes = [probe("first", None), probe("second", Some(cube_dds(4)))];
    let existing = ExistingAssetPaths::from([(DIFFUSE.to_ascii_lowercase(), DIFFUSE.to_owned())]);
    let mut files = OutputFiles::new();
    let mut cache = CubeCache::new();
    let mut warnings = Vec::new();

    // The second probe has usable bytes, but the failed archive lookup wins.
    export_cubes(
        &probes, &mut files, &p4k, Some(&existing), &mut cache,
        |source| warnings.push(source.to_owned()),
    );
    assert_eq!(warnings, [SOURCE.to_owned()]);
    assert_eq!(cache.get(SOURCE), Some(&None));
    assert_eq!(files.len(), 0);
    for probe in &probes {
        assert!(probe_record(probe, &cache).unwrap()["specular_cube"].is_null());
    }

    // The cache is shared across interior containers.
    export_cubes(
        &probes[1..], &mut files, &p4k, Some(&existing), &mut cache,
        |_| panic!("cached failure was reported again"),
    );
    assert_eq!(cache.get(SOURCE), Some(&None));
    assert_eq!(files.len(), 0);
}
