//! Synthetic regressions for probe source precedence and cached cube failures.
use super::*;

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
