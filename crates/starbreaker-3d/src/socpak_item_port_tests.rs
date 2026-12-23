//! LIVE data (skips without a Data.p4k): the door screens of the Hammerhead GS
//! body container, which the Tiburon also uses (WOR-3462).
use super::*;

/// Every item port of the container has its `.soc` entity, so no port row may
/// add a mesh. Before the fix 39 door screens stood a second time, unrotated and
/// moved by the container offset: a row of dark parts under the Tiburon hull.
#[test]
fn hammerhead_gs_body_ports_do_not_repeat_their_soc_entities() {
    let Some(p4k) = crate::test_p4k::p4k() else { return };
    let owner = build_container_transform([0.0, 7.725, -5.035], [0.0; 3]);
    let payload = load_interior_from_socpak(
        p4k,
        r"Data\ObjectContainers\Ships\AEGS\hammerhead_gs\body.socpak",
        glam::Mat4::IDENTITY.to_cols_array_2d(),
        glam::Mat4::IDENTITY.to_cols_array_2d(),
        &[owner],
    )
    .unwrap();
    // A port row is the only source of a mesh with a class name and no GUID.
    let from_ports: Vec<_> =
        payload.meshes.iter().filter_map(|mesh| mesh.entity_class_name.as_deref()).collect();
    assert!(from_ports.is_empty(), "{} port meshes: {from_ports:?}", from_ports.len());
    let door_screens = payload
        .meshes
        .iter()
        .filter(|mesh| mesh.cgf_path.to_ascii_lowercase().ends_with("aegs_door_panel_screen_a.cgf"))
        .count();
    assert_eq!(door_screens, 39, "the real door screens stay");
}
