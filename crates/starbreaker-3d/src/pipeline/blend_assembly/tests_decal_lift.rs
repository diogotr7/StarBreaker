//! Tests of the decal lift of each object (`decal_lift`), read back from the modifiers of `scene.blend`.

use starbreaker_blend::reader::{f32_at, BlendFile};

use super::tests_foreign_meshes::{object, square};
use super::tests_scene_materials::slot;
use super::*;

const RIFLE: &str = "Data/Objects/Rifle.blend";

/// The lift of the decals of one object: a box this thick, with this scale, of a character or of a ship.
fn lift(thickness: f32, scale: f32, is_character: bool) -> f32 {
    let mut mesh = square(0.0, 0.2, 0.0);
    mesh.positions[2][2] = thickness;
    let bytes = mesh_to_blend("Magazine", &mesh, &None, None, None, &[], &[]).unwrap();
    let (mut refs, _, _) = blend_link_data_from_bytes(&bytes);
    refs[0].object_scale = [scale; 3];
    let lifts = if is_character { DecalLifts::of_character(&HashMap::from([(RIFLE.to_string(), refs)])) } else { DecalLifts::of_hull(LARGE_HULL_DECAL_LIFT) };
    let magazine = object(1, "Magazine", RIFLE, slot("relief", 2));
    let decals = HashSet::from([(RIFLE.to_ascii_lowercase(), "Magazine".to_string())]);
    let (bytes, ..) = create_scene_blend_and_materials(
        Vec::new(),
        "Seat", "Seat", &[magazine], &[], &HashMap::new(), &decals, &paint_lifts::PaintLifts::default(), &paint_splits::PaintSplits::default(), &HashSet::new(), &lifts, None, None,
    )
    .unwrap();
    let blend = BlendFile::parse(&bytes).unwrap();
    let displace = blend.blocks().find(|block| block.sdna == SDNA_IDX_DISPLACE_MODIFIER).expect("the modifier");
    f32_at(displace.data, 280)
}

/// WOR-4073: the numbers of `limit_template_decal_offset` in the add-on, which an outfit change gives the same object.
#[test]
fn an_item_of_a_character_has_the_lift_that_an_outfit_change_gives_it() {
    assert!((lift(0.0271, 1.0, true) - 0.0001355).abs() < 1e-9, "the magazine of the P4-AR");
    assert!((lift(0.0271, 2.0, true) - 0.000271).abs() < 1e-9, "the scale of the object counts");
    assert_eq!(lift(0.15, 1.0, true), 0.0005, "never more");
    assert_eq!(lift(0.0, 1.0, true), 0.0005, "a flat side does not count");
    assert_eq!(lift(0.0001, 1.0, true), 0.00001, "never less");
}

#[test]
fn an_item_of_a_ship_keeps_its_lift() {
    assert_eq!(lift(0.0271, 1.0, false), 0.001);
}

#[test]
fn the_add_on_has_the_same_limits() {
    let source = include_str!("../../../../../blender_addon/starbreaker_addon/runtime/constants.py");
    assert!(source.contains("DECAL_OFFSET_TEMPLATE_CAP = 0.0005\n"));
    let source = include_str!("../../../../../blender_addon/starbreaker_addon/runtime/decal_offset.py");
    assert!(source.contains("relative_strength = min(dimensions) * 0.005 if dimensions else DECAL_OFFSET_TEMPLATE_CAP\n"));
    assert!(source.contains("normalized_strength = min(DECAL_OFFSET_TEMPLATE_CAP, max(0.00001, relative_strength))\n"));
}
