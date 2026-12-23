//! Mannequin fragment records carry their scopes' ScopeDefs (context, layer,
//! tags), one per name in `scopes` and in the same order.
use super::*;

/// Synthetic ControllerDef in the shape of a ship landing-gear controller:
/// a shared scope, a tagged body scope and a tagged per-gear scope. The game's
/// ScopeDefs write `tags` in lower case (e.g. every ship `LandingGear*` scope);
/// `LegA_Body` keeps `Tags` because the engine reads attributes case-insensitively.
const CONTROLLER: &str = r#"<ControllerDef>
  <Tags filename="tags.xml" />
  <FragmentDefs>
    <Gear scopes="Gear+LegA+LegA_Body+Undefined" />
  </FragmentDefs>
  <ScopeContextDefs>
    <Gear />
    <LegA />
  </ScopeContextDefs>
  <ScopeDefs>
    <Gear layer="1" numLayers="1" dynamic="0" context="Body" />
    <LegA_Body layer="2" numLayers="1" dynamic="0" context="Body" Tags="Tag_A+Tag_B" />
    <LegA layer="0" numLayers="1" dynamic="0" context="LegA" tags="Tag_Leg" />
  </ScopeDefs>
</ControllerDef>"#;

const ADB: &str = r#"<AnimDB>
  <FragmentList>
    <Gear>
      <Fragment BlendOutDuration="0.2" Tags="" FragTags="Deploy">
        <AnimLayer><Animation name="gear_deploy" /></AnimLayer>
      </Fragment>
    </Gear>
  </FragmentList>
</AnimDB>"#;

#[test]
fn fragment_carries_scope_defs_in_scope_order() {
    let controller_bytes = crate::test_xml::encode(CONTROLLER);
    let controller = controller_def_from_xml(&starbreaker_cryxml::from_bytes(&controller_bytes).unwrap());
    let adb_bytes = crate::test_xml::encode(ADB);
    let adb = starbreaker_cryxml::from_bytes(&adb_bytes).unwrap();
    let mut fragments = Vec::new();
    collect_mannequin_fragments(&adb, adb.root(), None, false, &controller, &mut fragments);

    assert_eq!(fragments.len(), 1);
    assert_eq!(
        fragments[0]["scopes"],
        serde_json::json!(["Gear", "LegA", "LegA_Body", "Undefined"])
    );
    assert_eq!(
        fragments[0]["scope_defs"],
        serde_json::json!([
            {"name": "Gear", "context": "Body", "layer": 1, "tags": []},
            {"name": "LegA", "context": "LegA", "layer": 0, "tags": ["Tag_Leg"]},
            {"name": "LegA_Body", "context": "Body", "layer": 2, "tags": ["Tag_A", "Tag_B"]},
            {"name": "Undefined", "tags": []},
        ])
    );
}

/// An ADB fragment with no `OptionWeight` attribute (most seat-item `SeatState`
/// fragments) has no `option_weight` key: never a `null` (WOR-1856). A weight the
/// ADB sets is kept.
#[test]
fn option_weight_absent_when_adb_has_none() {
    let controller_bytes = crate::test_xml::encode(CONTROLLER);
    let controller = controller_def_from_xml(&starbreaker_cryxml::from_bytes(&controller_bytes).unwrap());
    let adb_xml = ADB.replace(
        "</Gear>",
        r#"<Fragment Tags="" FragTags="Retract" OptionWeight="0.5">
        <AnimLayer><Animation name="gear_retract" /></AnimLayer>
      </Fragment>
    </Gear>"#,
    );
    let adb_bytes = crate::test_xml::encode(&adb_xml);
    let adb = starbreaker_cryxml::from_bytes(&adb_bytes).unwrap();
    let mut fragments = Vec::new();
    collect_mannequin_fragments(&adb, adb.root(), None, false, &controller, &mut fragments);

    assert_eq!(fragments.len(), 2);
    assert!(fragments[0].get("option_weight").is_none(), "{}", fragments[0]);
    assert_eq!(fragments[1]["option_weight"], serde_json::json!(0.5));
}

/// The engine finds fragments and scopes by a lower-cased name hash, and game
/// ControllerDefs rely on it: MISC_Freelancer_MAX lists scope `LandingGearRight`
/// but defines `LandingGearright` (WOR-3055). The record keeps the name that
/// `scopes` uses, so the two lists still join by name.
#[test]
fn fragment_and_scope_names_match_in_any_case() {
    let controller_xml = CONTROLLER.replace("<LegA layer", "<Lega layer").replace("<Gear scopes", "<gear scopes");
    let controller_bytes = crate::test_xml::encode(&controller_xml);
    let controller = controller_def_from_xml(&starbreaker_cryxml::from_bytes(&controller_bytes).unwrap());
    let adb_bytes = crate::test_xml::encode(ADB);
    let adb = starbreaker_cryxml::from_bytes(&adb_bytes).unwrap();
    let mut fragments = Vec::new();
    collect_mannequin_fragments(&adb, adb.root(), None, false, &controller, &mut fragments);

    assert_eq!(fragments[0]["scopes"][1], "LegA");
    assert_eq!(
        fragments[0]["scope_defs"][1],
        serde_json::json!({"name": "LegA", "context": "LegA", "layer": 0, "tags": ["Tag_Leg"]})
    );
}

/// A port's `deployAnim` and state pick one option, in any case; its animations keep their speed.
#[test]
fn fragment_and_tag_pick_the_animations_to_play() {
    let bytes = crate::test_xml::encode(
        r#"<AnimDB><FragmentList><Tail_Turret>
          <Fragment FragTags="Deploy"><AnimLayer><Animation name="tail_out" /></AnimLayer></Fragment>
          <Fragment FragTags="Retract"><AnimLayer><Animation name="tail_out" speed="-1" /></AnimLayer></Fragment>
        </Tail_Turret></FragmentList></AnimDB>"#,
    );
    let xml = starbreaker_cryxml::from_bytes(&bytes).unwrap();
    let mut fragments = Vec::new();
    collect_mannequin_fragments(&xml, xml.root(), None, false, &ControllerDef::default(), &mut fragments);
    assert_eq!(option_animations(&fragments, "tail_turret", "deploy"), [("tail_out".to_owned(), 1.0)]);
    assert_eq!(option_animations(&fragments, "Tail_Turret", "Retract"), [("tail_out".to_owned(), -1.0)]);
    assert!(option_animations(&fragments, "Nose_Turret", "Deploy").is_empty());
}

/// A hull whose `.chrparams` gives the event `gear_deploy` to another CAF does not play the
/// database's leftover `gear_deploy.caf`. A hull that names its CAFs by wildcard has no such
/// event: there the file name is the event name, also when the gear rig has its own `gear_deploy`.
#[test]
fn file_name_match_yields_to_the_same_rigs_event_of_that_name() {
    let fragments = HashMap::from([("gear_deploy".to_string(), vec![serde_json::json!({"fragment": "Gear"})])]);
    let annotated = |event_rigs: &[&str]| {
        let sources: Vec<_> = event_rigs.iter().map(|rig| serde_json::json!({"skeleton_path": rig})).collect();
        let mut clips = vec![
            serde_json::json!({"name": "gear_deploy", "sources": sources}),
            serde_json::json!({
                "name": "animations/ship/gear_deploy.caf",
                "sources": [{"skeleton_path": "Data/Objects/Ship/Hull.cga"}],
            }),
        ];
        attach_fragments(&mut clips, &fragments);
        clips.iter().map(|clip| clip.get("fragments").is_some()).collect::<Vec<_>>()
    };
    assert_eq!(annotated(&["Objects\\Ship\\hull.cga", "Objects/Ship/gear.chr"]), [true, false]);
    assert_eq!(annotated(&["Objects/Ship/gear.chr"]), [true, true]);
}
