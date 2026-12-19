//! Tests for fog volume extraction and record-default resolution (`fog_volume`).
//! All values are synthetic; the layout mirrors a `.soc` FogVolume entity.
use super::*;

const SOC: &str = r#"<Entities>
<Entity Name="SyntheticFog" Pos="1,2,3" Rotate="0.70710677,0,0,0.70710677" Scale="2,2,2" EntityClassGUID="class-guid" EntityCryGUID="fog-guid">
  <PropertiesDataCore __fullyInstanced="0" __version="2">
    <FogVolume __type="FogVolumeComponentParams" volumeType="3" globalDensity="0.125" affectsThisAreaOnly="1">
      <size __type="Vec3" x="4" y="5" z="6"/>
      <color __type="RGB" g="0.25" b="0.5"/>
    </FogVolume>
  </PropertiesDataCore>
  <RenderProxy AllowBakedRendering="1"/>
  <FogVolume FogVolumeHash="1"/>
</Entity>
<Entity Name="SyntheticBareFog" Pos="7,8,9" EntityClassGUID="class-guid">
  <FogVolume FogVolumeHash="2"/>
</Entity>
<Entity Name="NotFog" Pos="0,0,0"><RenderProxy/></Entity>
</Entities>"#;

fn volumes() -> Vec<FogVolume> {
    let bytes = crate::test_xml::encode(SOC);
    extract(&starbreaker_cryxml::from_bytes(&bytes).unwrap())
}

/// Synthetic record component: every field differs from the authored delta.
fn defaults() -> Map<String, Json> {
    serde_json::json!({
        "_Type_": "FogVolumeComponentParams",
        "active": true,
        "volumeType": 0,
        "size": { "_Type_": "Vec3", "x": 1.5, "y": 1.5, "z": 1.5 },
        "color": { "_Type_": "RGB", "r": 0.75, "g": 0.75, "b": 0.75 },
        "globalDensity": 9.0,
        "affectsThisAreaOnly": false,
        "maxDistance": 42.0
    }).as_object().unwrap().clone()
}

#[test]
fn entities_with_a_fog_volume_proxy_are_extracted() {
    let volumes = volumes();
    let names: Vec<_> = volumes.iter().map(|v| v.name.as_str()).collect();
    assert_eq!(names, ["SyntheticFog", "SyntheticBareFog"]);
    let fog = &volumes[0];
    assert_eq!(fog.entity_id.as_deref(), Some("fog-guid"));
    assert_eq!(fog.entity_class_guid.as_deref(), Some("class-guid"));
    assert_eq!(fog.position, [1.0, 2.0, 3.0]);
    assert!((fog.rotation[0] - 0.70710677).abs() < 1e-9 && (fog.rotation[3] - 0.70710677).abs() < 1e-9);
    assert_eq!(fog.scale, [2.0, 2.0, 2.0]);
    assert_eq!(fog.transform_basis, "cryengine_z_up");
    assert!(volumes[1].authored.is_empty(), "no PropertiesDataCore: no delta");
}

#[test]
fn delta_overlays_the_record_and_takes_its_types() {
    let mut fog = volumes().remove(0);
    let defaults = defaults();
    fog.resolve(Some(("EntityClassDefinition.SyntheticFog", &defaults)));
    let p = Json::Object(fog.params.clone());
    assert_eq!(fog.defaults_record.as_deref(), Some("EntityClassDefinition.SyntheticFog"));
    assert_eq!(p["volumeType"], serde_json::json!(3), "integer like the record");
    assert_eq!(p["globalDensity"], serde_json::json!(0.125));
    assert_eq!(p["affectsThisAreaOnly"], serde_json::json!(true), "boolean like the record");
    assert_eq!(p["active"], serde_json::json!(true), "omitted field keeps the record value");
    assert_eq!(p["maxDistance"], serde_json::json!(42.0));
    assert_eq!(p["size"], serde_json::json!({ "x": 4.0, "y": 5.0, "z": 6.0 }));
    // A nested delta omits the components equal to the record: r keeps the record value.
    assert_eq!(p["color"], serde_json::json!({ "r": 0.75, "g": 0.25, "b": 0.5 }));
    assert!(p.get("_Type_").is_none(), "DataCore type tags are dropped at every level");
}

#[test]
fn entity_without_delta_is_the_record_component() {
    let mut bare = volumes().remove(1);
    let defaults = defaults();
    bare.resolve(Some(("EntityClassDefinition.SyntheticFog", &defaults)));
    let p = Json::Object(bare.params);
    assert_eq!(p["volumeType"], serde_json::json!(0));
    assert_eq!(p["globalDensity"], serde_json::json!(9.0));
    assert_eq!(p["size"], serde_json::json!({ "x": 1.5, "y": 1.5, "z": 1.5 }));
    assert_eq!(p.as_object().unwrap().len(), defaults.len() - 1, "every record field, no `_Type_`");
}

#[test]
fn missing_record_keeps_the_delta_only() {
    let mut fog = volumes().remove(0);
    fog.resolve(None);
    assert!(fog.defaults_record.is_none());
    assert_eq!(fog.params["globalDensity"], serde_json::json!(0.125));
    assert!(fog.params.get("maxDistance").is_none());
}

#[test]
fn record_component_finds_the_fog_component() {
    let record = serde_json::json!({ "_RecordValue_": { "Components": [
        { "_Type_": "OtherParams" }, defaults()
    ] } });
    assert_eq!(component_of(&record, COMPONENT_TYPE), Some(defaults()));
}

#[test]
fn container_delta_moves_and_turns_the_volume() {
    let fog = volumes().remove(1);
    let turn = glam::Mat4::from_rotation_translation(glam::Quat::from_rotation_z(std::f32::consts::FRAC_PI_2), glam::vec3(10.0, 0.0, 0.0));
    let moved = fog.transformed(turn.to_cols_array_2d());
    let expected = [2.0, 7.0, 9.0];
    for (got, want) in moved.position.iter().zip(expected) {
        assert!((got - want).abs() < 1e-5, "{:?}", moved.position);
    }
    assert!((moved.rotation[0] - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-6);
}

/// LIVE data (skips without a Data.p4k): the Clipper interior's ten fog
/// volumes come out of the socpak and resolve against their class record.
#[test]
fn clipper_fog_volumes_resolve_against_the_class_record() {
    let Some(p4k) = crate::test_p4k::p4k() else { return };
    let identity = glam::Mat4::IDENTITY.to_cols_array_2d();
    let payload = crate::socpak::load_interior_from_socpak(
        p4k,
        r"Data\ObjectContainers\Ships\DRAK\Clipper\base_int_body_main.socpak",
        identity,
        identity,
        &[],
    )
    .unwrap();
    let dcb = p4k.read_file(r"Data\Game2.dcb").or_else(|_| p4k.read_file(r"Data\Game.dcb")).unwrap();
    let db = Database::from_bytes(&dcb).unwrap();
    let mut defaults = ClassDefaults::default();
    let mut volumes = payload.fog_volumes;
    for volume in &mut volumes {
        volume.resolve(defaults.get(&db, volume.entity_class_guid.as_deref()));
    }
    assert_eq!(volumes.len(), 10);
    assert!(volumes.iter().all(|v| v.defaults_record.is_some()), "every volume finds its record");
    let cockpit = volumes.iter().find(|v| v.name == "FogVolume-001").unwrap();
    let p = Json::Object(cockpit.params.clone());
    assert_eq!(p["volumeType"], serde_json::json!(1));
    assert_eq!(p["globalDensity"], serde_json::json!(0.2));
    assert_eq!(p["size"], serde_json::json!({ "x": 4.0, "y": 5.0, "z": 3.0 }));
    assert_eq!(p["active"], serde_json::json!(true), "record value");
    // No PropertiesDataCore: the record component as is.
    let bare = volumes.iter().find(|v| v.name == "FogVolume-008").unwrap();
    let record = defaults.get(&db, bare.entity_class_guid.as_deref()).unwrap().1;
    assert_eq!(bare.params.len(), record.len() - 1);
}
