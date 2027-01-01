//! The objects of made-up bodies with made-up presets. No game data.

use glam::DMat3;
use serde_json::{Value, json};

use super::areas::AreaKind;
use super::presets::{Brush, Cover, Group, Preset};
use super::surface::tests::surfaces;
use super::*;
use crate::planet::{DetailRule, ObjectModel, Season};
use crate::planet::ground::tests::plain_ground;

pub(super) const RADIUS: f64 = 1e6;

fn brush(change: impl Fn(&mut Value)) -> Brush {
    let mut source = json!({
        "sPath": "objects/x/geology/stone.cgf", "sMaterialOverride": "", "nNumInstances": 1, "bRandomRotationOnAllAxis": false,
        "fMinScale": 1.0, "fMaxScale": 1.0, "fHumidScaleBias": 0.0, "fAlignToNormalCoefficient": 0.0, "fAlignToSlopeCoefficient": 0.0,
        "fRandomRotationRange": 0.0, "fLODClusterRandomRotationRange": 0.0, "b90DegreesRandomRotation": false, "bRandom180Flip": false,
        "fRandomOffsetMin": 0.0, "fRandomOffsetMax": 0.0, "fRandomZOffsetMin": 0.0, "fRandomZOffsetMax": 0.0,
        "fRandomZDirNoiseMin": 0.0, "fRandomZDirNoiseMax": 0.0, "fMinSpawnMask": 0.0, "fMaxSpawnMask": 1.0, "fMinSlope": 0.0, "fMaxSlope": 1.0,
        "bOaCluster": false, "bRecomputeElevationOnOffset": false, "nLodRatio": 50,
    });
    change(&mut source);
    Brush { model: 0, kind: ObjectKind::Rock, mask: [0, 255], source: serde_json::from_value(source).unwrap() }
}

pub(super) fn cover(change: impl Fn(&mut Value)) -> Cover {
    let mut source = json!({
        "sPath": "objects/x/flora/grass.cgf", "sMaterialOverride": "", "nInstances": 1, "fMinScale": 1.0, "fMaxScale": 1.0,
        "fPlaneMaxDistError": 1.0, "fZOffset": 0.0, "fXYOffset": 0.0, "bAlignToSurface": false, "nLodRatio": 15,
    });
    change(&mut source);
    Cover { model: 0, kind: ObjectKind::Plant, source: serde_json::from_value(source).unwrap() }
}

pub(super) fn group(chance: f32) -> Group {
    Group {
        chance, elevation: [-100.0, 1000.0], mask: [0, 255], bedrock_offset: 0.0, on_bedrock: false, ground_cover: Vec::new(), cover_slope: [0.0, 1.0],
        on_sea: false, offsets: None,
        brushes: vec![brush(|_| {})],
    }
}

/// A body with these presets and one kind of ground with these lists.
pub(super) fn rules(presets: &[&[Group]], lists: &[&[(u32, usize)]]) -> ObjectRules {
    ObjectRules {
        radius: RADIUS,
        has_objects: true,
        sea: Some(Sea { height: 0.0, frozen: false }),
        sea_level: 0.0,
        coast: Coast { lowest: -10.0, highest: 5.0, blend: 20.0 },
        entries: Vec::new(),
        ground_kinds: vec![GroundKind { lists: lists.iter().map(|list| list.to_vec()).collect(), coast: Some(1) }],
        presets: Presets {
            presets: presets.iter().map(|groups| Preset { groups: groups.to_vec() }).collect(),
            models: vec![ObjectModel { geometry: "stone".into(), material: None, cover: None, detail: DetailRule::FULL }],
            offsets: [(4, vec![DVec3::new(5.0, 0.0, 0.0), DVec3::new(0.0, 7.0, 1.0)])].into(),
        },
        keep_out: Vec::new(),
        points: Vec::new(),
        cover_grid: None,
        surfaces: surfaces(),
    }
}

/// A point on top of the body, on flat ground at the height 0.
const STAND: Stand = Stand {
    up: DVec3::Z, distance: RADIUS, normal: DVec3::Z, slope: 0.0, mask: 100, climate: [255, 255], place_climate: [7, 8], on_ice: false, seed: 10, group_seed: 3, keep_out: &[],
};

fn spawned(stand: Stand, group: &Group, height: f64) -> Vec<PlacedObject> {
    let mut objects = Vec::new();
    rules(&[], &[]).spawn(&stand, group, |_| height, |object| objects.push(object));
    objects
}

fn with(changes: &[(&str, Value)]) -> Group {
    let brush = brush(|source| changes.iter().for_each(|(field, value)| source[field] = value.clone()));
    Group { brushes: vec![brush], ..group(100.0) }
}

/// The number that the first model gets at `step`.
fn number(step: u32) -> f64 {
    chance::table(STAND.seed + 1 + step).into()
}

#[track_caller]
fn assert_near(found: DVec3, wanted: DVec3) {
    assert!(found.distance(wanted) < 1e-6, "{found} is not {wanted}");
}

#[test]
fn a_plain_model_stands_on_the_point() {
    let [object] = spawned(STAND, &group(100.0), 9.0)[..] else { panic!() };
    assert_eq!((object.position, object.size, object.kind), (DVec3::Z * RADIUS, 1.0, ObjectKind::Rock));
    assert!((object.rotation * glam::Vec3::Z).distance(glam::Vec3::Z) < 1e-6);
}

#[test]
fn a_thrown_model_is_moved_by_the_numbers_of_the_table_and_back_onto_the_ground() {
    let away = |part: f64| { let part = 2.0 * part - 1.0; part.signum() * 4.0 + part * 6.0 };
    let wanted = DVec3::new(away(number(0)), away(number(3)), RADIUS);
    let raised = 1.0 + number(0) * 2.0;
    let throw = [("fRandomOffsetMin", json!(4.0)), ("fRandomOffsetMax", json!(10.0)), ("fRandomZOffsetMin", json!(1.0)), ("fRandomZOffsetMax", json!(3.0))];
    let [object] = spawned(STAND, &with(&throw), 9.0)[..] else { panic!() };
    assert_near(object.position, wanted + DVec3::Z * raised);

    let on_ground = [&throw[..], &[("bRecomputeElevationOnOffset", json!(true))]].concat();
    let [object] = spawned(STAND, &with(&on_ground), 9.0)[..] else { panic!() };
    assert_near(object.position, (wanted + DVec3::Z * raised).normalize() * (RADIUS + 9.0) + DVec3::Z * raised);
    // The ice is flat, so the model stays where it is.
    let [object] = spawned(Stand { on_ice: true, ..STAND }, &with(&on_ground), 9.0)[..] else { panic!() };
    assert_near(object.position, wanted + DVec3::Z * raised);
}

/// The new place can be too high for the group. Here the lower limit counts as inside.
#[test]
fn a_model_that_is_moved_out_of_the_limits_of_height_is_not_there() {
    let group = with(&[("bRecomputeElevationOnOffset", json!(true))]);
    assert_eq!([-100.0, 1000.0, -100.1, 1000.1].map(|height| spawned(STAND, &group, height).len()), [1, 1, 0, 0]);
}

/// The table has one number for each model, also for those that a test leaves out.
#[test]
fn a_model_that_is_left_out_does_not_move_the_others() {
    let throw = |changes: &[(&str, Value)]| with(&[&[("fRandomOffsetMax", json!(10.0))], changes].concat()).brushes.remove(0);
    let three = Group { brushes: vec![throw(&[]), throw(&[]), throw(&[("nNumInstances", json!(2))])], ..group(100.0) };
    let all = spawned(STAND, &three, 0.0);
    assert_eq!(all.len(), 4);
    for change in [("bOaCluster", json!(true)), ("fMinSlope", json!(0.5))] {
        let mut less = three.clone();
        less.brushes[1] = throw(&[change]);
        assert_eq!(spawned(STAND, &less, 0.0), [all[0], all[2], all[3]]);
    }
    let mut less = three.clone();
    less.brushes[1].mask = [101, 255];
    assert_eq!(spawned(STAND, &less, 0.0), [all[0], all[2], all[3]]);
}

/// The number that the material gets is that of the model in the group, also behind a model that is left out.
#[test]
fn each_model_of_a_group_has_a_number_of_its_own() {
    let mut three = Group { brushes: vec![brush(|_| {}), brush(|_| {}), brush(|source| source["nNumInstances"] = json!(2))], ..group(100.0) };
    let numbers = |stand: Stand, group: &Group| spawned(stand, group, 0.0).iter().map(|object| object.number().unwrap()).collect::<Vec<_>>();
    assert_eq!(numbers(STAND, &three), [11, 12, 13, 14]);
    assert!(spawned(STAND, &three, 0.0).iter().all(|object| object.season() == Some(Season::SINGLE)));
    assert_eq!(numbers(Stand { seed: 0x5fe, ..STAND }, &three), [255, 1, 1, 2]);
    three.brushes[1].mask = [101, 255];
    assert_eq!(numbers(STAND, &three), [11, 13, 14]);
}

#[test]
fn a_slope_has_two_limits_and_the_upper_one_is_doubled() {
    let group = with(&[("fMinSlope", json!(0.05)), ("fMaxSlope", json!(0.1))]);
    assert_eq!([0.04, 0.06, 0.19, 0.21].map(|slope| spawned(Stand { slope, ..STAND }, &group, 0.0).len()), [0, 1, 1, 0]);
}

/// One place after the other, turned together. The height of the turn is added twice, as in the game.
#[test]
fn a_group_with_places_around_the_point_uses_them_in_turn() {
    let mut group = with(&[("nNumInstances", json!(3)), ("fLODClusterRandomRotationRange", json!(360.0)), ("fRandomZOffsetMin", json!(1.0)), ("fRandomZOffsetMax", json!(1.0))]);
    group.offsets = Some(4);
    let objects = spawned(STAND, &group, 0.0);
    let turn = DMat3::from_rotation_z(f64::from(chance::table(STAND.group_seed)) * std::f64::consts::TAU);
    for (object, place) in objects.iter().zip([DVec3::new(5.0, 0.0, 2.0), DVec3::new(0.0, 7.0, 3.0), DVec3::new(5.0, 0.0, 2.0)]) {
        assert_near(object.position, DVec3::Z * RADIUS + turn * place);
    }
}

#[test]
fn a_model_leans_with_the_ground_or_by_a_number() {
    let normal = DVec3::new(0.6, 0.0, 0.8);
    let upward = |changes: &[(&str, Value)], stand: Stand| (spawned(stand, &with(changes), 0.0)[0].rotation * glam::Vec3::Z).as_dvec3();
    let align = ("fAlignToNormalCoefficient", json!(0.5));
    let stand = Stand { normal, ..STAND };
    assert!(upward(&[align.clone()], stand).distance(DVec3::new(0.3, 0.0, 0.9).normalize()) < 1e-6);
    // On ice it stands upright.
    assert!(upward(&[align.clone()], Stand { on_ice: true, ..stand }).distance(DVec3::Z) < 1e-6);
    // The lean of 0.2 replaces the normal. Its side is at right angles to the upward axis here.
    let lean = upward(&[align, ("fRandomZDirNoiseMin", json!(0.1)), ("fRandomZDirNoiseMax", json!(0.3))], stand);
    let part = 0.1 + f64::from(chance::table((STAND.seed + 1) % 16 * 16)) * 0.2;
    assert!((lean.z - (1.0 - part) / (1.0 - part).hypot(part)).abs() < 1e-6, "{lean} {part}");
}

#[test]
fn half_of_the_flipping_models_stand_on_their_heads() {
    let group = with(&[("bRandom180Flip", json!(true)), ("fRandomRotationRange", json!(360.0))]);
    let upward = [10, 11, 12, 13].map(|seed| (spawned(Stand { seed, ..STAND }, &group, 0.0)[0].rotation * glam::Vec3::Z).z.round());
    assert_eq!(upward, [-1.0, 1.0, -1.0, 1.0]);
}

#[test]
fn the_climate_makes_the_largest_size_less() {
    let part = number(0) as f32;
    let size = |bias: f64, climate: [u8; 2]| spawned(Stand { climate, ..STAND }, &with(&[("fMaxScale", json!(3.0)), ("fHumidScaleBias", json!(bias))]), 0.0)[0].size;
    let near = |found: f32, largest: f32| (found - (1.0 + part * (largest - 1.0))).abs() < 1e-6;
    assert!(near(size(0.0, [0, 0]), 3.0));
    // Wet ground changes nothing, dry ground takes the bias off the range of 2.
    assert!(near(size(0.4, [255, 0]), 3.0) && near(size(0.4, [0, 0]), 2.2));
    assert!(near(size(-0.4, [0, 0]), 3.0) && near(size(-0.4, [0, 255]), 2.2));
}

#[test]
fn an_area_keeps_away_what_it_is_for() {
    let area = |kind| KeepOut::new(&AreaSource { kind, matrix: [[3.0, 0.0, 0.0, 4.5], [0.0, 3.0, 0.0, 0.0], [0.0, 0.0, 3.0, RADIUS]] }).unwrap();
    let count = |kind, up: DVec3| spawned(Stand { up, keep_out: &[&area(kind)], ..STAND }, &group(100.0), 0.0).len();
    for (kind, left) in [(AreaKind::Hole, 0), (AreaKind::LargeObjects, 0), (AreaKind::AllObjects, 0), (AreaKind::Animals, 1)] {
        assert_eq!(count(kind, DVec3::Z), left, "{kind:?}");
    }
    // 2 m of room: the side of the box is 1.5 m away here, and 2.5 m a metre further.
    assert_eq!(count(AreaKind::Hole, DVec3::new(-1e-6, 0.0, 1.0).normalize()), 1);
}

/// One model on two kinds of ground is two models, and the objects of a point share their look.
#[test]
fn a_model_has_an_entry_for_each_cover() {
    let (ground, rules) = (plain_ground(), rules(&[], &[]));
    let stand = |place_climate| Stand { place_climate, ..STAND };
    let points = vec![stand([0, 0]), stand([65535, 0]), stand([100, 0]), stand([65535, 65535])];
    let placed = rules.collect(&ground, points, |stand, add| rules.spawn(stand, &group(100.0), |_| 0.0, |object| add(object)));
    assert_eq!(placed.objects.iter().map(|object| (object.model, object.climate().unwrap()[0])).collect::<Vec<_>>(), [(0, 0), (1, 65535), (0, 100), (2, 65535)]);
    assert_eq!(placed.models.iter().map(|model| (&*model.geometry, model.cover.as_deref())).collect::<Vec<_>>(), [("stone", Some("sand.mtl")), ("stone", Some("snow.mtl")), ("stone", None)]);
    assert_eq!(placed.soils.len(), 4);
    assert_eq!(placed.soils[&[100, 0]], rules.surfaces.look(&ground, [100, 0]).0);
}

#[test]
fn the_coast_adds_its_preset_between_two_heights() {
    let mut rules = rules(&[&[], &[]], &[]);
    assert_eq!([-20.0, 0.0, 5.0, 5.1, 19.9, 20.0].map(|height| rules.coast_preset(0, height)), [None, None, None, Some(1), Some(1), None]);
    rules.sea = None;
    assert_eq!(rules.coast_preset(0, 10.0), None);
}

/// The seed counts the lists, so a list that is not in use keeps its place. It never exchanges a preset.
#[test]
fn a_list_that_is_not_in_use_has_no_presets_but_a_place() {
    let list = |presets: &[(u32, i64)]| {
        let presets: Vec<Value> = presets.iter().map(|(weight, preset)| json!({ "probability": weight, "objectPresetIndex": preset, "guid": "" })).collect();
        serde_json::from_value::<PresetList>(json!({ "weightedObjectPresets": presets })).unwrap().presets()
    };
    assert_eq!([list(&[(30, 0), (20, 1)]), list(&[(100, -1)])], [Ok(vec![(30, 0), (20, 1)]), Ok(vec![])]);
    assert!(list(&[(30, 0), (20, -1)]).is_err());

    let rules = rules(&[&[], &[group(102.0)]], &[&[], &[(30, 0), (20, 1)]]);
    let site = Site { seed: 40, ground: 0, preset: 0, coast: None, height: 10.0, mask: 100 };
    assert_eq!(rules.choose(&site, |_| false).map(|(group, _)| group.chance), Some(102.0));
}

#[test]
fn an_entry_names_a_preset_and_a_kind_of_ground() {
    let table = |first: usize| { let mut rows = vec![vec![1; TABLE_SIDE]; TABLE_SIDE]; rows[0][0] = first; rows };
    let presets: Vec<Vec<u8>> = table(3).iter().map(|row| row.iter().map(|entry| *entry as u8).collect()).collect();
    assert_eq!(entries(&presets, &table(2), 4, 3).unwrap()[..2], [(3, Some(2)), (1, Some(1))]);
    assert_eq!(entries(&presets, &table(255), 4, 3).unwrap()[..2], [(3, None), (1, Some(1))]);
    assert!(entries(&presets, &table(0), 3, 3).unwrap_err().contains("objectPresetLUT has 3"));
    assert!(entries(&presets[1..], &table(0), 4, 3).is_err());
}
