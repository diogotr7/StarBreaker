//! `.soc` entity extraction: class identity of inline-geometry entities, entity
//! ids and links, and geometry-less class entities (e.g. proximity sensors)
//! kept for DataCore resolution.
use super::*;

fn meshes(text: &str) -> Vec<InteriorMesh> {
    let bytes = crate::test_xml::encode(text);
    extract_cryxml_entities(&starbreaker_cryxml::from_bytes(&bytes).unwrap()).0
}

const DOOR_CLASS: &str = "11110000-0000-0000-0000-000000000001";
const SENSOR_CLASS: &str = "22220000-0000-0000-0000-000000000002";
const DOOR_ID: &str = "aaaa0000-0000-0000-0000-000000000001";
const SENSOR_ID: &str = "bbbb0000-0000-0000-0000-000000000002";

/// The sensor's class name carries the prefix the extractor used to drop by
/// name; whether an entity is a sensor is a DataCore question.
fn container() -> String {
    format!(
        r#"<Entities>
             <Entity Name="synthetic_door" Pos="1,2,3" EntityClass="Synthetic_Door"
                     EntityClassGUID="{DOOR_CLASS}" EntityCryGUID="{DOOR_ID}">
               <PropertiesDataCore>
                 <EntityGeometryResource>
                   <Geometry><Geometry><Geometry path="objects/synthetic/door.cga"/></Geometry></Geometry>
                 </EntityGeometryResource>
               </PropertiesDataCore>
             </Entity>
             <Entity Name="synthetic_sensor" Pos="4,5,6" Rotate="0.70710677,0,0,0.70710677"
                     EntityClass="Door_Ship_Sensor_Synthetic" EntityClassGUID="{SENSOR_CLASS}" EntityCryGUID="{SENSOR_ID}">
               <EntityLinks><Link TargetCryGUID="{DOOR_ID}" Name="NewLink"/></EntityLinks>
             </Entity>
           </Entities>"#
    )
}

#[test]
fn inline_geometry_entities_keep_their_entity_class_and_id() {
    let parsed = meshes(&container());
    let door = parsed.iter().find(|m| !m.cgf_path.is_empty()).expect("door mesh");
    assert_eq!(door.cgf_path, "objects/synthetic/door.cga");
    // The class carries the door's animation controller (Mannequin fragments)
    // and its loadout; inline geometry only overrides the class geometry.
    assert_eq!(door.entity_class_guid.as_deref(), Some(DOOR_CLASS));
    assert_eq!(door.entity.entity_id.as_deref(), Some(DOOR_ID));
}

#[test]
fn class_entities_without_inline_geometry_keep_transform_id_and_links() {
    let parsed = meshes(&container());
    let sensor = parsed.iter().find(|m| m.cgf_path.is_empty()).expect("sensor entity");
    assert_eq!(sensor.entity_class_guid.as_deref(), Some(SENSOR_CLASS));
    assert_eq!(sensor.entity.entity_id.as_deref(), Some(SENSOR_ID));
    assert_eq!(sensor.entity.links, [DOOR_ID]);
    assert_eq!(sensor.transform[3][..3], [4.0, 5.0, 6.0]);
    // 90 degrees about Z: local X maps to world Y.
    assert!((sensor.transform[0][1] - 1.0).abs() < 1e-5);
}

#[test]
fn binary_projector_reaches_scene_payload_with_source_identity() {
    let record = crate::included_objects::projector_tests::record();
    let included = crate::included_objects::projector_tests::chunk(&record, record.len());
    // Synthetic CrCh wrapper, one version-1 IncludedObjects chunk.
    let mut soc = Vec::new();
    for word in [0x68437243u32, 0x746, 1, 16] { soc.extend(word.to_le_bytes()); }
    soc.extend(16u16.to_le_bytes());
    soc.extend(1u16.to_le_bytes());
    soc.extend(71i32.to_le_bytes());
    soc.extend((included.len() as u32).to_le_bytes());
    soc.extend(32u32.to_le_bytes());
    soc.extend(included);
    let container = glam::Mat4::from_translation(glam::Vec3::new(23., 34., 45.)).to_cols_array_2d();
    let (payload, _) = parse_soc(&soc, "synthetic.soc", container, &HashSet::new()).unwrap();
    assert!(payload.meshes.is_empty());
    assert_eq!(payload.container_transform, container);
    assert_eq!(payload.projectors.len(), 1);
    let p = &payload.projectors[0];
    assert_eq!(p.source_soc, "synthetic.soc");
    assert_eq!(p.source_chunk_id, 71);
    assert_eq!(p.authored.position, [3.25, -7.5, 2.125]);
    assert_eq!(p.source_to_container_transform, glam::Mat4::IDENTITY.to_cols_array_2d());
    // Synthetic bounds (half extents 9/8/7) are not the rotated cube of size 2.5.
    assert_eq!(p.projection_box, None);
    assert_eq!(p.refusals, [
        "projector_unknown_fields", "projector_instance_opacity_unavailable",
        "projector_draw_order_unproved", "projector_box_unproved",
    ]);
    assert_eq!(p.material_sidecar, None);
    // Unsupported byte order/version must not reuse these field offsets.
    soc[18..20].copy_from_slice(&2u16.to_le_bytes());
    assert!(parse_soc(&soc, "synthetic.soc", container, &HashSet::new()).is_ok());
}

#[test]
fn unsupported_included_layout_preserves_other_soc_chunks() {
    let xml = crate::test_xml::encode(&container());
    for version in [2u16, 0x8001] {
        let mut soc = Vec::new();
        for word in [0x68437243u32, 0x746, 2, 16] { soc.extend(word.to_le_bytes()); }
        for (tag, ver, id, len, off) in [
            (16u16, version, 71i32, 0u32, 48u32),
            (crch::CRYXMLB, 1u16, 72i32, xml.len() as u32, 48u32),
        ] {
            soc.extend(tag.to_le_bytes()); soc.extend(ver.to_le_bytes());
            soc.extend(id.to_le_bytes()); soc.extend(len.to_le_bytes()); soc.extend(off.to_le_bytes());
        }
        soc.extend(&xml);
        let (payload, _) = parse_soc(&soc, "synthetic.soc", glam::Mat4::IDENTITY.to_cols_array_2d(), &HashSet::new()).unwrap();
        assert_eq!(payload.meshes.len(), 2);
        assert!(payload.projectors.is_empty());
        assert_eq!(payload.projector_refusals.len(), 1);
        assert_eq!(payload.projector_refusals[0].source_soc, "synthetic.soc");
        assert_eq!(payload.projector_refusals[0].source_chunk_id, 71);
        assert!(payload.projector_refusals[0].refusal.reason.starts_with("projector_chunk_layout_unsupported:"));
    }
}

#[test]
fn projector_with_cube_bounds_gets_a_proved_box() {
    let mut record = crate::included_objects::projector_tests::record();
    // Synthetic cube: half extent 2.5 on each axis around an arbitrary authoring centre.
    for (i, v) in [7.5f64, 1., -4.5, 12.5, 6., 0.5].into_iter().enumerate() {
        record[4 + i * 8..12 + i * 8].copy_from_slice(&v.to_le_bytes());
    }
    let included = crate::included_objects::projector_tests::chunk(&record, record.len());
    let io = crate::IncludedObjects::from_bytes(&included).unwrap();
    let projectors = crate::socpak::scene_projectors("synthetic.soc", 71, io.projectors);
    assert_eq!(projectors[0].projection_box, Some(crate::ProjectorBox {
        half_extent: 2.5, evidence: crate::ProjectorBoxEvidence::Direct,
    }));
    assert_eq!(projectors[0].refusals, [
        "projector_unknown_fields", "projector_instance_opacity_unavailable", "projector_draw_order_unproved",
    ]);
}

#[test]
fn projector_without_material_sidecar_refuses_composition() {
    let io = crate::IncludedObjects::from_bytes(&crate::included_objects::projector_tests::chunk(
        &crate::included_objects::projector_tests::record(), 136,
    )).unwrap();
    let p = crate::socpak::scene_projectors("synthetic.soc", 71, io.projectors).remove(0);
    assert_eq!(p.material_file(), "synthetic/projector.mtl");
    let with = p.clone().with_material_sidecar(Some("Data/synthetic/projector.materials.json".into()));
    assert!(!with.refusals.contains(&"projector_material_unavailable"));
    let without = p.with_material_sidecar(None);
    assert_eq!(without.refusals.last(), Some(&"projector_material_unavailable"));
}


#[test]
fn static_descriptor_port_for_authored_entity_is_not_spawned_twice() {
    // Synthetic fixture: the interaction point is offset from the physical
    // entity placement; both XML encodings must preserve the authored entity.
    let actual = meshes(r#"<Entities>
        <Entity Name="Synthetic_Console" EntityClass="Synthetic_Console"
            EntityClassGUID="33330000-0000-0000-0000-000000000003"
            EntityCryGUID="cccc0000-0000-0000-0000-000000000003" Pos="2,3,4"/>
    </Entities>"#);
    assert_eq!(actual.len(), 1);
    let descriptor = r#"<ObjectContainer><TileItemPortEntries>
        <ItemPort name="Port4_Synthetic_Console[RoomSetup]" type="Noattach"
            flags="static" resourceLinkToParent="0" interactionOffset="2,3,1"/>
        <ItemPort name="Port5_Synthetic_Console-001[RoomSetup]" type="Noattach"
            flags="static" resourceLinkToParent="0" interactionOffset="5,3,4"/>
        <ItemPort name="Port6_Synthetic_Console[RoomSetup]" type="Noattach"
            flags="static" resourceLinkToParent="1" interactionOffset="8,3,4"/>
        <ItemPort name="Port7_Synthetic_Console[RoomSetup]" type="Attach"
            flags="static" resourceLinkToParent="0" interactionOffset="9,3,4"/>
        <ItemPort name="Port8_Synthetic_Unmatched[RoomSetup]" type="Noattach"
            flags="static" resourceLinkToParent="0" interactionOffset="10,3,4"/>
    </TileItemPortEntries></ObjectContainer>"#;
    for data in [descriptor.as_bytes().to_vec(), crate::test_xml::encode(descriptor)] {
        let inferred = extract_item_port_meshes_from_container_xml(
            &data, glam::Mat4::IDENTITY.to_cols_array_2d(), None, &actual);
        let mut x: Vec<_> = inferred.iter().map(|m| m.transform[3][0] as i32).collect();
        x.sort();
        assert_eq!(x, [5, 8, 9, 10], "only the exact local static reference is redundant");
        // Existing entity keeps its own transform and ID.
        assert_eq!(actual[0].transform[3][..3], [2., 3., 4.]);
        assert!(actual[0].entity.entity_id.is_some());
    }
}

#[test]
fn ambiguous_or_unidentified_descriptor_port_is_preserved() {
    let source = r#"<Entities>
        <Entity Name="Synthetic_Console" EntityClass="Synthetic_Console"
            EntityClassGUID="33330000-0000-0000-0000-000000000003"
            EntityCryGUID="cccc0000-0000-0000-0000-000000000003" Pos="2,3,4"/>
    </Entities>"#;
    let actual = meshes(source);
    let descriptor = r#"<ObjectContainer><ItemPort name="Port4_Synthetic_Console[RoomSetup]"
        type="Noattach" flags="static" resourceLinkToParent="0" interactionOffset="2,3,1"/>
    </ObjectContainer>"#;
    let mut ambiguous = actual.clone();
    ambiguous.push(actual[0].clone());
    let mut unidentified = actual.clone();
    unidentified[0].entity.entity_id = None;
    let mut different_class = actual.clone();
    different_class[0].entity.authored_class = Some("Synthetic_Different".into());
    for authored in [&ambiguous[..], &unidentified, &different_class, &[]] {
        let inferred = extract_item_port_meshes_from_container_xml(
            descriptor.as_bytes(), glam::Mat4::IDENTITY.to_cols_array_2d(), None, authored);
        assert_eq!(inferred.len(), 1);
    }
}
