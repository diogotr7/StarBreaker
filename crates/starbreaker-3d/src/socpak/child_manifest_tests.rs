//! Synthetic regressions for the socpak child tree (WOR-1938): a system
//! manifest lists the children of its children inline, and a socpak tree
//! export loads them with the parent transform composed in, at any depth.
use super::child_manifest::parse_child_socpak_refs_from_text_xml;
use super::load_interior_tree_from_socpak_filtered_with_progress;
use starbreaker_p4k::MappedP4k;

/// Synthetic system manifest: `planet` (90 degrees about +Z, at x = 100)
/// carries an inline list (`moon`), whose own entry carries one more
/// (`station`). `skybox` is a later sibling after the nested block.
const SYS_XML: &str = r#"<ObjectContainer name="sys">
  <ChildObjectContainers>
    <Child external="1" name="Data/Sys/planet.socpak" entityName="planet" class="OrbitingObjectContainer" pos="100,0,0" rot="0.70710678,0,0,0.70710678">
      <InstanceMetadata />
      <ChildObjectContainers>
        <Child external="1" name="Data/Sys/moon.socpak" entityName="moon" class="OrbitingObjectContainer" pos="10,0,0" rot="1,0,0,0">
          <ChildObjectContainers>
            <Child external="1" name="Data/Sys/station.socpak" entityName="station" class="ObjectContainer" pos="1,0,0" rot="1,0,0,0" />
          </ChildObjectContainers>
        </Child>
      </ChildObjectContainers>
    </Child>
    <Child external="1" name="Data/Sys/skybox.socpak" entityName="skybox" class="ObjectContainer" pos="0,0,0" rot="1,0,0,0" />
  </ChildObjectContainers>
</ObjectContainer>"#;

/// The planet's own manifest: surface content the system manifest does not
/// name, plus the moon again (same instance), which must load once.
const PLANET_XML: &str = r#"<ObjectContainer name="planet">
  <ChildObjectContainers>
    <Child external="1" name="Data/Sys/surface.socpak" entityName="surface" class="ObjectContainer" pos="0,5,0" rot="1,0,0,0" />
    <Child external="1" name="Data/Sys/moon.socpak" entityName="moon" class="OrbitingObjectContainer" pos="10,0,0" rot="1,0,0,0" />
  </ChildObjectContainers>
</ObjectContainer>"#;

/// One socpak: its root manifest (when given) and a `.soc` that does not
/// parse (the walk only warns), so each payload is empty but placed.
fn socpak(stem: &str, manifest: Option<&str>) -> Vec<u8> {
    let (xml, soc) = (format!("{stem}.xml"), format!("{stem}.soc"));
    let mut files: Vec<(&str, &[u8])> = vec![(&soc, b"not a soc")];
    if let Some(manifest) = manifest {
        files.push((&xml, manifest.as_bytes()));
    }
    crate::shader_graph::tests::stored_zip(&files)
}

fn synthetic_system() -> (MappedP4k, std::path::PathBuf) {
    let packs = [
        ("sys", socpak("sys", Some(SYS_XML))),
        ("planet", socpak("planet", Some(PLANET_XML))),
        ("moon", socpak("moon", None)),
        ("station", socpak("station", None)),
        ("surface", socpak("surface", None)),
        ("skybox", socpak("skybox", None)),
    ];
    let names: Vec<String> = packs.iter().map(|(stem, _)| format!(r"Data\Sys\{stem}.socpak")).collect();
    let files: Vec<(&str, &[u8])> =
        names.iter().zip(&packs).map(|(name, (_, bytes))| (name.as_str(), bytes.as_slice())).collect();
    let dir = std::env::temp_dir().join(format!("sb-socpak-child-tree-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Data.p4k"), crate::shader_graph::tests::stored_zip(&files)).unwrap();
    (MappedP4k::open(dir.join("Data.p4k")).unwrap(), dir)
}

#[test]
fn system_tree_loads_inline_grandchildren_with_the_parent_transform_composed() {
    let (p4k, dir) = synthetic_system();
    let identity = glam::Mat4::IDENTITY.to_cols_array_2d();
    let payloads = load_interior_tree_from_socpak_filtered_with_progress(
        &p4k,
        "Data/Sys/sys.socpak",
        identity,
        identity,
        &[identity],
        None,
        &mut |_| {},
    )
    .unwrap();
    std::fs::remove_dir_all(dir).ok();

    let placed: Vec<(&str, [f32; 3])> = payloads
        .iter()
        .map(|payload| {
            let [x, y, z, _] = payload.container_transform[3];
            (payload.name.as_str(), [x, y, z])
        })
        .collect();
    let names: Vec<&str> = placed.iter().map(|(name, _)| *name).collect();
    // Inline children first (the parent's list), then the child's own list
    // without the moon it repeats; `skybox` survives the nested block.
    assert_eq!(names, ["sys", "planet", "moon", "station", "surface", "skybox"]);

    // World = parent ∘ local: the planet turns +X into +Y.
    let expected = [[0.0, 0.0, 0.0], [100.0, 0.0, 0.0], [100.0, 10.0, 0.0], [100.0, 11.0, 0.0], [95.0, 0.0, 0.0], [0.0, 0.0, 0.0]];
    for ((name, at), want) in placed.iter().zip(expected) {
        let off = at.iter().zip(want).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(off < 1e-3, "{name} placed at {at:?}, expected {want:?}");
    }
}

#[test]
fn parse_child_socpak_refs_from_text_xml_reads_manifest_refs_and_quaternion_transforms() {
    let xml = r#"
        <ObjectContainer>
          <ChildObjectContainers>
            <Child
              external="1"
              name="Data/objectcontainers/pu/loc/mod/common/hangar/hightech_a/hangar_component_module_cargo_elevator_xl.socpak"
              entityName="ObjectContainer_FreightElevator_XLTop-000"
              class="ObjectContainer"
              pos="-120,152,-112"
              rot="-0.70710678,0,0,0.70710678" />
          </ChildObjectContainers>
        </ObjectContainer>
    "#;

    let refs = parse_child_socpak_refs_from_text_xml(xml);

    assert_eq!(refs.len(), 1);
    assert_eq!(
        refs[0].socpak_path,
        "Data/objectcontainers/pu/loc/mod/common/hangar/hightech_a/hangar_component_module_cargo_elevator_xl.socpak"
    );
    assert_eq!(refs[0].entity_name, "ObjectContainer_FreightElevator_XLTop-000");
    assert_eq!(refs[0].class_name, "ObjectContainer");
    assert_eq!(refs[0].local_transform[3], [-120.0, 152.0, -112.0, 1.0]);
    assert!((refs[0].local_transform[0][0]).abs() < 1e-5);
    assert!((refs[0].local_transform[1][1]).abs() < 1e-5);
    assert!((refs[0].local_transform[0][1] + 1.0).abs() < 1e-5);
    assert!((refs[0].local_transform[1][0] - 1.0).abs() < 1e-5);
    assert!(refs[0].inline_children.is_empty());
}

/// Inline lists nest under their own `<Child>` at any depth; a later sibling
/// survives the nested block, and a non-external child's list is not read.
#[test]
fn manifest_children_keep_inline_lists_under_their_parent() {
    let xml = r#"
        <ObjectContainer>
          <ComponentMetadata />
          <ChildObjectContainers>
            <Child external="1" name="first.socpak">
              <InstanceMetadata><EntityComponentRoom /></InstanceMetadata>
              <ChildObjectContainers>
                <Child external="1" name="nested.socpak">
                  <ChildObjectContainers>
                    <Child external="1" name="deeper.socpak" />
                  </ChildObjectContainers>
                </Child>
                <Child external="0" name="inline_only.socpak">
                  <ChildObjectContainers>
                    <Child external="1" name="under_internal.socpak" />
                  </ChildObjectContainers>
                </Child>
              </ChildObjectContainers>
            </Child>
            <Child external="1" name="second.socpak" rot="0.70710678,0,0,0.70710678" />
          </ChildObjectContainers>
        </ObjectContainer>
    "#;
    let refs = parse_child_socpak_refs_from_text_xml(xml);
    let paths = |refs: &[super::ChildSocpakRef]| refs.iter().map(|child| child.socpak_path.clone()).collect::<Vec<_>>();
    assert_eq!(paths(&refs), ["first.socpak", "second.socpak"]);
    assert!((refs[1].local_transform[0][1] - 1.0).abs() < 1e-6);
    assert_eq!(paths(&refs[0].inline_children), ["nested.socpak"]);
    assert_eq!(paths(&refs[0].inline_children[0].inline_children), ["deeper.socpak"]);
    assert!(refs[1].inline_children.is_empty());
}

/// Live evidence for `merge_child_refs` (skips without a Data.p4k): every
/// system manifest (`PU\system\<sys>\<sys>system.socpak`) lists grandchildren
/// inline, and no inline list repeats an instance of the child's own
/// manifest, so loading both loses nothing and duplicates nothing.
#[test]
fn live_system_inline_lists_add_to_the_child_manifest() {
    use super::child_manifest::{ChildSocpakRef, read_child_socpak_refs};
    use super::normalize_socpak_filter_key;

    let Ok(found) = starbreaker_common::discover::find_p4k() else {
        return;
    };
    let p4k = MappedP4k::open(found.path).unwrap();
    let systems: Vec<String> = p4k
        .entries()
        .iter()
        .map(|entry| entry.name.to_string())
        .filter(|name| {
            let lower = name.to_ascii_lowercase();
            lower.starts_with(r"data\objectcontainers\pu\system\") && lower.ends_with("system.socpak")
        })
        .collect();
    assert!(!systems.is_empty(), "no system manifests in the archive");

    let key = |child: &ChildSocpakRef| (normalize_socpak_filter_key(&child.socpak_path), child.entity_name.clone());
    let (mut inline_lists, mut overlaps) = (0usize, Vec::new());
    let mut pending: Vec<ChildSocpakRef> = Vec::new();
    for system in &systems {
        pending.extend(read_child_socpak_refs(&p4k, system).unwrap());
    }
    while let Some(child) = pending.pop() {
        if !child.inline_children.is_empty() {
            inline_lists += 1;
            let own = read_child_socpak_refs(&p4k, &child.socpak_path).unwrap();
            let own_keys: std::collections::HashSet<_> = own.iter().map(key).collect();
            overlaps.extend(child.inline_children.iter().map(key).filter(|k| own_keys.contains(k)));
        }
        pending.extend(child.inline_children);
    }
    assert!(inline_lists > 0, "no system manifest lists children inline: {systems:?}");
    assert!(overlaps.is_empty(), "inline lists repeat own-manifest instances: {overlaps:?}");
}
