//! Tests of the paint table (`paint_table`): the rows, the registry and the paint list, read back
//! from the bytes of the file.

use serde_json::{json, Value};
use starbreaker_blend::dna::layout;
use starbreaker_blend::reader::{cstr, i32_at, ptr_at, Block, BlendFile};

use super::package_files::PackageFiles;
use super::tests_scene_materials::{file, finished, fixed_groups, instance, package_files, palette_graph, record, slot, text_with, write_scene, SIDECAR};
use super::tests_scene_state::passes;
use super::*;

const PAINTED: &str = "Data/Objects/seat_red.materials.json";

fn field(name: &str) -> usize {
    layout("IDProperty").offset(name)
}

/// The properties of each object of the file, by the name of the object.
pub(super) struct Properties<'a> {
    pub(super) blend: &'a BlendFile,
}

impl<'a> Properties<'a> {
    fn members(&self, group: &Block) -> Vec<Block<'a>> {
        self.blend.list(group.data, field("data.group"))
    }

    fn of(&self, object: &str) -> Vec<Block<'a>> {
        let object = self.blend.ids(b"OB").find(|block| block.id_name() == object).expect("the object");
        let root = ptr_at(object.data, starbreaker_blend::ID_PROPERTIES_OFFSET);
        self.members(&self.blend.block(root).expect("its properties"))
    }

    fn get(&self, object: &str, name: &str) -> Option<Block<'a>> {
        self.of(object).into_iter().find(|property| cstr(property.data, field("name"), 64) == name)
    }

    /// `object` can have no properties.
    pub(super) fn has(&self, object: &str, name: &str) -> bool {
        let block = self.blend.ids(b"OB").find(|block| block.id_name() == object).expect("the object");
        ptr_at(block.data, starbreaker_blend::ID_PROPERTIES_OFFSET) != 0 && self.get(object, name).is_some()
    }

    pub(super) fn text(&self, object: &str, name: &str) -> Option<String> {
        let data = self.blend.block(ptr_at(self.get(object, name)?.data, field("data.pointer")))?.data;
        Some(cstr(data, 0, data.len()).to_string())
    }

    pub(super) fn numbers(&self, object: &str, name: &str) -> Option<Vec<i32>> {
        let property = self.get(object, name)?;
        let data = self.blend.block(ptr_at(property.data, field("data.pointer")))?.data;
        let len = i32_at(property.data, field("len")) as usize;
        Some((0..len).map(|index| i32_at(data, 4 * index)).collect())
    }

    /// The name of the datablock that the property points at.
    pub(super) fn pointed(&self, object: &str, name: &str) -> Option<String> {
        let property = self.get(object, name)?;
        Some(self.blend.block(ptr_at(property.data, field("data.pointer"))).expect("a datablock").id_name().to_string())
    }

    /// The names of the materials in the slots of `object` in a paint; `None`: it is not finished.
    fn slots(&self, root: &str, object: &str, paint: usize) -> Vec<Option<String>> {
        self.row(root, "starbreaker_paint_registry", object, &format!("starbreaker_paint_slots_{paint}")).expect("the row")
    }

    /// The names of the materials in the row `row` of `object`, by the numbers in `registry` of `root`.
    pub(super) fn row(&self, root: &str, registry: &str, object: &str, row: &str) -> Option<Vec<Option<String>>> {
        let registry = self.members(&registry_group(self.blend, &self.get(root, registry).expect("the registry")));
        let row = self.numbers(object, row)?;
        let name = |number: i32| {
            let key = number.to_string();
            let entry = registry.iter().find(|entry| cstr(entry.data, field("name"), 64) == key).expect("the number");
            self.blend.block(ptr_at(entry.data, field("data.pointer"))).expect("the material").id_name().to_string()
        };
        Some(row.into_iter().map(|number| (number >= 0).then(|| name(number))).collect())
    }
}

/// The pointers of a registry: the custom properties of the text that the property of the package root points at.
pub(super) fn registry_group<'a>(blend: &'a BlendFile, property: &Block) -> Block<'a> {
    let text = blend.block(ptr_at(property.data, field("data.pointer"))).expect("a pointer to a datablock");
    assert_eq!(&text.id_code(), b"TX", "Blender does not give the render what a text points at");
    blend.block(ptr_at(text.data, layout("Text").offset("id.properties"))).expect("the properties of the text")
}

/// The package root is the object with the paint list.
fn root_name(blend: &BlendFile) -> Option<String> {
    object_with(blend, "starbreaker_paints")
}

/// The object that has this property.
pub(super) fn object_with(blend: &BlendFile, property: &str) -> Option<String> {
    let properties = Properties { blend };
    let has_list = |name: &str| properties.get(name, property).is_some();
    let has_properties = |block: &Block| ptr_at(block.data, starbreaker_blend::ID_PROPERTIES_OFFSET) != 0;
    let names: Vec<_> = blend.ids(b"OB").filter(has_properties).map(|block| block.id_name().to_string()).collect();
    names.into_iter().find(|name| has_list(name))
}

/// A paint, and the palette of a surface with none.
fn palettes(paint: &str) -> ExportedFile {
    let palettes = json!({"palettes": [
        {"id": paint, "primary": [0.0, 0.25, 1.0]}, {"id": "palette/neutral", "role": "no_palette_default", "primary": [0.5, 0.5, 0.5]},
    ]});
    file("Packages/Seat/palettes.json", palettes.to_string())
}

/// A seat with a hull and two children, and the records and paints given.
fn files(records: Vec<Value>, root_palette: Value, paints: Value) -> Vec<ExportedFile> {
    let mut files = package_files(&palette_graph(), records);
    files.retain(|file| !file.relative_path.ends_with("scene.json") && !file.relative_path.ends_with("palettes.json"));
    let object = |sidecar: &str| json!({"mesh_asset": "Data/seat.blend", "material_sidecar": sidecar});
    let mut hull = object(SIDECAR);
    hull["palette_id"] = root_palette;
    let scene = json!({"root_entity": hull, "children": [{"entity_name": "no mesh"}, object(SIDECAR), object(SIDECAR)]});
    let red = json!({"normalized_export_relative_path": PAINTED, "submaterials": [record("red leather", 1)]});
    files.extend([
        palettes("palette/blue"),
        file("Packages/Seat/scene.json", scene.to_string()),
        file("Packages/Seat/paints.json", json!({"version": 1, "paint_variants": paints}).to_string()),
        file(PAINTED, red.to_string()),
    ]);
    files
}

fn row(id: &str, sidecar: Option<&str>, parts: Value) -> Value {
    json!({"subgeometry_tag": id, "palette_id": id, "display_name": null, "equipped": false, "exterior_material_sidecar": sidecar, "parts": parts})
}

/// The hull, then the children 1 and 2 of the scene.
fn ship(slots: Vec<BlendMaterialSlot>) -> Vec<LinkedMeshInstance> {
    let object = |id: usize, name: &str| LinkedMeshInstance { scene_instance_id: id, name: name.into(), ..instance(slots.clone()) };
    vec![object(0, "Hull"), object(1, "First"), LinkedMeshInstance { palette_id: Some("palette/neutral".into()), ..object(2, "Second") }]
}

#[test]
fn each_paint_has_its_materials_in_the_file_and_a_row_for_each_object_that_it_changes() {
    let red = json!([{"children": [1], "material_sidecar": PAINTED, "palette_id": null}]);
    let paints = json!([row("palette/blue", None, json!([])), row("palette/red", Some(PAINTED), red)]);
    let bytes = write_scene(&files(vec![record("leather", 1)], Value::Null, paints), &ship(vec![slot("leather", 1)]), None);
    let blend = BlendFile::parse(&bytes).unwrap();
    let properties = Properties { blend: &blend };
    let root = root_name(&blend).expect("a paint list");
    let passes = passes(&bytes);
    assert_eq!([&passes["engine_glow"], &passes["shared_glow"]], [1, 1], "no slot shows a glow copy");

    let list: Value = serde_json::from_str(&properties.text(&root, "starbreaker_paints").unwrap()).unwrap();
    // The second child keeps the neutral leather: in the other paints the ship has two materials.
    // The package has no palette `red`, so that paint names none.
    let counts = |translated: usize| json!({"translated": translated, "fallbacks": [], "missing_data": {}});
    assert_eq!(
        list,
        json!({"schema": 2, "hosts": false, "sheets": false, "blockers": false, "objects": 2, "slots": 2, "looks": list["looks"], "paints": [
            {"id": "as_exported", "name": "as_exported", "authored": true, "palette": null, "counts": counts(1)},
            {"id": "palette/blue", "name": "palette/blue", "authored": false, "palette": "palette/blue", "counts": counts(2)},
            {"id": "palette/red", "name": "palette/red", "authored": false, "palette": null, "counts": counts(2)},
        ]})
    );
    let looks = |object: &str| properties.numbers(object, "starbreaker_paint_looks").unwrap().into_iter().map(|place| list["looks"][place as usize].clone());
    let hull: Vec<_> = looks("Hull").collect();
    assert_eq!(hull[1..], [json!([SIDECAR, "palette/blue"]), json!([PAINTED, "palette/neutral"])]);
    assert_eq!(looks("First").nth(1).unwrap(), hull[0], "only `red` names the part");
    assert_eq!(properties.text(&root, "starbreaker_active_paint").as_deref(), Some("as_exported"));

    let shown = |object: &str| [0, 1, 2].map(|paint| properties.slots(&root, object, paint)[0].clone().unwrap());
    let hull = shown("Hull");
    assert_eq!(hull[0], "seat:leather");
    assert!(hull[1].starts_with("seat:leather#"), "{hull:?}");
    assert_eq!(hull[2], "seat:red leather");
    assert_eq!(shown("First"), [&hull[0], &hull[0], &hull[2]].map(String::clone), "only `red` names the part");
    assert_eq!(properties.numbers("Second", "starbreaker_paint_slots_0"), None, "its own palette is the same in each paint");
    assert_eq!(finished(&bytes).len(), 3, "a material that a paint does not change is there once");

    let places = ["Hull", "First", "Second"].map(|object| i32_at(properties.get(object, "starbreaker_scene_child").unwrap().data, field("data.val")));
    assert_eq!(places, [-1, 1, 2]);
    let report = text_with(&bytes, "\"translated\":").unwrap();
    assert!(report.ends_with("\"translated\": 1}"), "the report counts what the ship shows: {report}");
}

/// The add-on changes the list of the translation report with these at a paint change (`with_paint_counts`).
#[test]
fn each_paint_lists_its_hand_made_materials() {
    let water = |name: &str| {
        let mut water = record(name, 1);
        water["shader_family"] = json!("Waterfall");
        water["shader_graph"] = Value::Null;
        water
    };
    let mut files = files(vec![water("leather")], Value::Null, json!([row("palette/red", Some(PAINTED), json!([]))]));
    files.retain(|file| file.relative_path != PAINTED);
    files.push(file(PAINTED, json!({"normalized_export_relative_path": PAINTED, "submaterials": [water("red leather")]}).to_string()));
    let hull = ship(vec![slot("leather", 1)]).remove(0);
    let bytes = write_scene(&files, &[hull], None);
    let blend = BlendFile::parse(&bytes).unwrap();
    let root = root_name(&blend).expect("a paint list");
    let property = |name: &str| -> Value { serde_json::from_str(&Properties { blend: &blend }.text(&root, name).unwrap()).unwrap() };
    let (list, report) = (property("starbreaker_paints"), property("starbreaker_translation_report"));
    let names = |paint: usize| {
        let entries = list["paints"][paint]["counts"]["fallbacks"].as_array().expect("the list");
        entries.iter().map(|entry| entry["material"].as_str().unwrap()).collect::<Vec<_>>()
    };
    assert_eq!((names(0), names(1)), (vec!["seat:leather"], vec!["seat:red leather"]));
    assert_eq!(list["paints"][0]["counts"]["fallbacks"], report["fallbacks"], "the add-on finds the entries by their value");
}

/// The part and the object of an interior have no palette, and their file has no `DefaultPalette`. A paint
/// that names neither changes the hull only, whether the ship has a palette in the export or not.
#[test]
fn a_paint_does_not_change_an_object_that_it_does_not_name() {
    for equipped in [Value::Null, json!("palette/blue")] {
        let mut files = files(vec![record("leather", 1)], equipped.clone(), json!([row("palette/red", None, json!([]))]));
        files.retain(|file| !file.relative_path.ends_with("palettes.json"));
        let palettes = json!({"palettes": [
            {"id": "palette/blue", "primary": [0.0, 0.25, 1.0]}, {"id": "palette/red", "primary": [1.0, 0.0, 0.0]},
            {"id": "palette/neutral", "role": "no_palette_default", "primary": [0.5, 0.5, 0.5]},
        ]});
        files.push(file("Packages/Seat/palettes.json", palettes.to_string()));
        let mut objects = ship(vec![slot("leather", 1)]);
        objects.push(LinkedMeshInstance { scene_instance_id: 3, name: "Interior".into(), ..instance(vec![slot("leather", 1)]) });
        let bytes = write_scene(&files, &objects, None);
        let blend = BlendFile::parse(&bytes).unwrap();
        let properties = Properties { blend: &blend };
        let root = root_name(&blend).expect("a paint list");

        let hull = [0, 1].map(|paint| properties.slots(&root, "Hull", paint));
        assert_ne!(hull[0], hull[1], "{equipped}: the hull wears the paint");
        for object in ["First", "Second", "Interior"] {
            assert_eq!(properties.numbers(object, "starbreaker_paint_slots_1"), None, "{equipped}: {object} has the look of the export");
        }
        // The hull in two paints, and the neutral `Second` when the ship has a palette.
        assert_eq!(finished(&bytes).len(), if equipped.is_null() { 2 } else { 3 }, "{equipped}");
    }
}

/// The exporter does not finish a record with no key: the row says so, and does not call the slot empty.
#[test]
fn a_slot_that_the_exporter_cannot_finish_is_for_the_add_on_in_each_paint() {
    let mut decal = record("decal", 3);
    decal["record_key"] = json!("");
    let paints = json!([row("palette/blue", None, json!([]))]);
    let slots = vec![slot("leather", 1), slot("decal", 3)];
    let bytes = write_scene(&files(vec![record("leather", 1), decal.clone()], Value::Null, paints.clone()), &ship(slots), None);
    let blend = BlendFile::parse(&bytes).unwrap();
    let root = root_name(&blend).unwrap();
    for paint in [0, 1] {
        let shown = Properties { blend: &blend }.slots(&root, "Hull", paint);
        assert!(shown[0].is_some() && shown[1].is_none(), "{shown:?}");
    }

    // An object with only such slots has a row too: the add-on must know that the paint changes it.
    let bytes = write_scene(&files(vec![decal], Value::Null, paints), &ship(vec![slot("decal", 3)]), None);
    let blend = BlendFile::parse(&bytes).unwrap();
    let properties = Properties { blend: &blend };
    assert_eq!(properties.numbers("Hull", "starbreaker_paint_slots_1"), Some(vec![-2]));
    assert_eq!(properties.numbers("Second", "starbreaker_paint_slots_1"), None);
}

/// The sidecar of a paint has no record for a slot that its `.mtl` hides. Such a slot gets a NoDraw material
/// with the name of the submaterial in the own paint.
#[test]
fn a_slot_with_no_record_in_a_paint_draws_nothing_in_that_paint() {
    let paints = json!([row("palette/red", Some(PAINTED), json!([]))]);
    let slots = vec![slot("leather", 1), slot("emblem", 5)];
    let bytes = write_scene(&files(vec![record("leather", 1), record("emblem", 5)], Value::Null, paints), &ship(slots), None);
    let blend = BlendFile::parse(&bytes).unwrap();
    let root = root_name(&blend).unwrap();
    let shown = [0, 1].map(|paint| Properties { blend: &blend }.slots(&root, "Hull", paint)[1].clone());
    assert_eq!(shown, ["seat:emblem", "seat_red:emblem"].map(|name| Some(name.to_string())));

    let identity = text_with(&bytes, "|no_record|").expect("the identity of the material");
    assert!(identity.starts_with(&format!("runtime_material_v15|{PAINTED}|5|no_record|")), "{identity}");
    let stored: Value = serde_json::from_str(&text_with(&bytes, "\"no_record\"").unwrap()).unwrap();
    assert_eq!(stored, json!({
        "index": 5, "record_key": "no_record", "shader": "NoDraw", "shader_family": "NoDraw", "submaterial_name": "emblem",
    }));
    assert!(fixed_groups(&bytes).iter().any(|name| name == "StarBreaker Runtime NoDraw"));
}

/// A slot with no ID has nothing to finish, so it must not stop the paint change.
#[test]
fn a_slot_with_no_id_stays_as_it_is_in_each_paint() {
    let paints = json!([row("palette/blue", None, json!([]))]);
    let slots = vec![slot("leather", 1), slot("unknown", 9), BlendMaterialSlot { source_id: None, ..slot("plain", 1) }];
    let bytes = write_scene(&files(vec![record("leather", 1)], Value::Null, paints), &ship(slots), None);
    let blend = BlendFile::parse(&bytes).unwrap();
    for paint in [0, 1] {
        let row = Properties { blend: &blend }.numbers("Hull", &format!("starbreaker_paint_slots_{paint}")).unwrap();
        assert!(row[0] >= 0 && row[1] >= 0 && row[2] == -3, "{row:?}");
    }
}

fn relief(tokens: Value) -> Value {
    let mut relief = record("relief", 2);
    relief["shader_family"] = json!("MeshDecal");
    relief["decoded_feature_flags"] = json!({"has_parallax_occlusion_mapping": true, "tokens": tokens});
    relief
}

/// The split slot of a relief decal over the leather, in a ship whose paint `red` changes the file of the hull.
fn decal_rows(tokens: Value) -> [Vec<Option<String>>; 2] {
    let split = BlendMaterialSlot { host_slot: Some(0), ..slot("relief", 2) };
    let paints = json!([row("palette/red", Some(PAINTED), json!([]))]);
    let solid = |name: &str| {
        let mut solid = record(name, 1);
        solid["shader_family"] = json!("HardSurface");
        solid
    };
    let mut files = files(vec![solid("leather"), relief(tokens.clone())], Value::Null, paints);
    files.retain(|file| file.relative_path != PAINTED);
    let red = json!({"normalized_export_relative_path": PAINTED, "submaterials": [solid("red leather"), relief(tokens)]});
    files.push(file(PAINTED, red.to_string()));
    let bytes = write_scene(&files, &ship(vec![slot("leather", 1), split]), None);
    let blend = BlendFile::parse(&bytes).unwrap();
    let root = root_name(&blend).unwrap();
    [0, 1].map(|paint| Properties { blend: &blend }.slots(&root, "Hull", paint))
}

#[test]
fn a_relief_decal_has_the_copy_of_its_host_in_each_paint() {
    let rows = decal_rows(json!(["PARALLAX_OCCLUSION_MAPPING"]));
    let copies = rows.map(|row| row[1].clone().expect("the exporter finishes it"));
    assert!(copies.iter().all(|copy| copy.contains("__host_relief_")), "{copies:?}");
    assert_ne!(copies[0], copies[1]);
}

/// WOR-3904: it blends over the host, whatever paint that has.
#[test]
fn a_decal_with_a_surface_of_its_own_is_finished_in_each_paint() {
    let rows = decal_rows(json!(["PARALLAX_OCCLUSION_MAPPING", "DISABLE_ALPHA_BLEND"]));
    let decals = rows.map(|row| row[1].clone().expect("the exporter finishes it"));
    assert!(decals.iter().all(|decal| !decal.contains("__host_")), "{decals:?}");
}

/// `paints.json` lists the paint that the ship has in the export too.
#[test]
fn the_equipped_paint_is_the_authored_one_and_is_not_there_twice() {
    let mut equipped = row("palette/first", None, json!([]));
    equipped["equipped"] = json!(true);
    equipped["display_name"] = json!("First Paint");
    let paints = json!([row("palette/red", Some(PAINTED), json!([])), equipped]);
    let bytes = write_scene(&files(vec![record("leather", 1)], json!("palette/blue"), paints), &ship(vec![slot("leather", 1)]), None);
    let list: Value = serde_json::from_str(&text_with(&bytes, "\"paints\"").unwrap()).unwrap();
    let ids: Vec<_> = list["paints"].as_array().unwrap().iter().map(|paint| (&paint["id"], &paint["name"])).collect();
    assert_eq!(ids, [(&json!("palette/blue"), &json!("First Paint")), (&json!("palette/red"), &json!("palette/red"))]);
}

/// `palette/ship_blue` has no record: its name is like that of `palette/ship_blue_two`, but an export
/// with this paint equipped has no palette on the ship.
#[test]
fn a_paint_with_no_palette_does_not_take_one_with_a_similar_name() {
    let paints = json!([row("palette/ship_blue", None, json!([]))]);
    let mut files = files(vec![record("leather", 1)], Value::Null, paints);
    files.retain(|file| !file.relative_path.ends_with("palettes.json"));
    files.push(palettes("palette/ship_blue_two"));
    let bytes = write_scene(&files, &ship(vec![slot("leather", 1)]), None);
    assert_eq!(finished(&bytes), ["seat:leather"]);
    assert_eq!(root_name(&BlendFile::parse(&bytes).unwrap()), None, "no paint changes the ship: no table");
}

#[test]
fn a_package_with_no_paint_list_has_no_table() {
    let mut files = files(vec![record("leather", 1)], Value::Null, json!([]));
    files.retain(|file| !file.relative_path.ends_with("paints.json"));
    let bytes = create_scene_blend_package_with_instances_and_decal_offsets(
        "Seat", "Seat", &ship(vec![slot("leather", 1)]), &[], &HashMap::new(), &HashSet::new(), &HashSet::new(), LARGE_HULL_DECAL_LIFT, None,
        Some(&PackageFiles::new(&files, None, None, None)),
    )
    .unwrap();
    assert_eq!(root_name(&BlendFile::parse(&bytes).unwrap()), None);
    let passes = passes(&bytes);
    assert_eq!([&passes["engine_glow"], &passes["shared_glow"]], [1, 1]);
}
