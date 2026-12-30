use super::*;

fn item(name: &str, tags: &str) -> PaintItem {
    PaintItem {
        name: name.into(),
        tags: words(tags).collect(),
        selects: words(tags).find_map(|tag| tag.strip_prefix('@').map(str::to_string)),
    }
}

/// The items of the 300 series: a paint for one ship, and one for all of them.
fn items() -> Vec<PaintItem> {
    vec![
        item("Paint_300i_Base", "ORIG_300i_Base 300i_Paint webcustom @300i_Base"),
        item("Paint_315p_Base", "ORIG_315p_Base 315p_Paint webcustom @315p_Base"),
        item("Paint_300_Series_Solid_Red", "300i_Paint 315p_Paint @300_Series_Solid_Red"),
    ]
}

fn listed(ports: &[&str], equipped: Option<&str>) -> Vec<(String, Option<String>)> {
    let entries = ["300i_Base", "", "315p_Base", "300_Series_Solid_Red", "300I_BASE", "No_Item"];
    let ports: Vec<Vec<String>> = ports.iter().map(|port| words(port).collect()).collect();
    paint_tags(entries.into_iter(), &items(), &ports, equipped).into_iter().map(|paint| (paint.tag, paint.item)).collect()
}

#[test]
fn a_ship_lists_its_entries_without_those_of_a_sister_ship() {
    let row = |tag: &str, item: Option<&str>| (tag.to_string(), item.map(str::to_string));
    let base = row("300i_Base", Some("Paint_300i_Base"));
    let sister = row("315p_Base", Some("Paint_315p_Base"));
    let shared = row("300_Series_Solid_Red", Some("Paint_300_Series_Solid_Red"));
    let no_item = row("No_Item", None);

    assert_eq!(listed(&["300i_Paint"], None), [base.clone(), shared.clone(), no_item.clone()]);
    assert_eq!(listed(&["315P_Paint"], None), [sister.clone(), shared.clone(), no_item.clone()]);
    // The ship wears it, so it is one of its paints.
    let all = [base, sister, shared, no_item];
    assert_eq!(listed(&["300i_Paint"], Some("315p_base")), all);
    // No paint port: nothing tells the ships apart.
    assert_eq!(listed(&[], None), all);
}

#[test]
fn a_port_takes_an_item_with_all_its_tags() {
    let item = item("Paint_300i_Base", "ORIG_300i_Base 300i_Paint @300i_Base");
    let fits = |required: &str| fits(&item, &[words(required).collect()]);
    assert!(fits("300i_Paint"));
    assert!(fits("ORIG_300i_Base 300i_paint"));
    assert!(fits(""));
    assert!(!fits("300i_Paint webcustom"));
    assert!(!fits("300i"));
}

fn node(name: &str, material: &str, tag: Option<&str>, children: Vec<ResolvedNode>) -> ResolvedNode {
    let mut node = crate::pipeline::tests::resolved_node(name, "port", true, false, children);
    node.material_path = Some(material.into());
    node.geometry_tag = tag.map(str::to_string);
    node
}

#[test]
fn only_parts_that_look_different_are_listed_by_their_scene_child() {
    let tree = |fin: &str, tag: Option<&str>| {
        vec![node("mount", "mount.mtl", None, vec![node("fin", fin, tag, vec![]), node("gun", "gun.mtl", None, vec![])])]
    };
    let scene = tree("Base.mtl", Some("Base"));
    // The mount has no payload; two gears come first in the scene.
    let payloads = HashMap::from([(1, 2), (2, 3)]);
    let changed = |painted: &[ResolvedNode]| {
        changed_parts(&scene, painted, &payloads)
            .into_iter()
            .map(|(child, part, new_entry)| (child, part.entity_name.clone(), new_entry))
            .collect::<Vec<_>>()
    };

    assert!(changed(&tree("base.mtl", Some("base"))).is_empty());
    assert_eq!(changed(&tree("red.mtl", Some("Red"))), [(2, "fin".to_string(), true)]);
    assert_eq!(changed(&tree("Base.mtl", None)), [(2, "fin".to_string(), true)]);

    // A part that wears the ship's palette gets that of the paint, on its own file.
    let mut painted = tree("base.mtl", Some("base"));
    painted[0].children[1].root_palette = Some(TintPalette::default());
    assert_eq!(changed(&painted), [(3, "gun".to_string(), false)]);
}

#[test]
fn the_palette_id_is_the_tag_without_paint() {
    assert_eq!(canonical_tag("Paint_Gladius_Blue Gold"), "gladius_blue_gold");
    assert_eq!(canonical_tag("300i_Base"), "300i_base");
}

#[test]
fn paint_ports_come_from_the_vehicle_xml_and_a_later_file_wins() {
    let mut ports = HashMap::new();
    for source in [
        r#"<Vehicle><Parts><Part name="Hull"><Parts>
             <Part name="hardpoint_paint"><ItemPort requiredTags="300i_Paint"><Types><Type type="Paints"/></Types></ItemPort></Part>
             <Part name="hardpoint_gun"><ItemPort requiredTags="Gun"><Types><Type type="WeaponGun"/></Types></ItemPort></Part>
           </Parts></Part></Parts></Vehicle>"#,
        r#"<Vehicle><Parts><Part name="Hardpoint_Paint"><ItemPort requiredTags="350r_Paint"><Types><Type type="Paints"/></Types></ItemPort></Part></Parts></Vehicle>"#,
    ] {
        let bytes = crate::test_xml::encode(source);
        let xml = starbreaker_cryxml::from_bytes(&bytes).unwrap();
        super::super::vehicle_xml::collect_paint_ports(&xml, xml.root(), &mut ports);
    }
    assert_eq!(ports, HashMap::from([("hardpoint_paint".to_string(), "350r_Paint".to_string())]));
}

/// The 300i authors its paints only in `materialVariants`, next to those of its sister
/// ships. Its thrusters and doors inherit the model tag. Skips without a `Data.p4k`.
#[test]
fn the_300i_has_its_paints_with_the_material_of_each_part() {
    let Some(p4k) = crate::test_p4k::p4k() else { return };
    let dcb = p4k.read_file(r"Data\Game2.dcb").unwrap();
    let db = Database::from_bytes(&dcb).unwrap();
    let index = archive_entity_index(&db, p4k);
    let report = ship_paint_report(&db, p4k, &index, index.find_record("ORIG_300i").unwrap(), &HashMap::new()).unwrap();
    let paints = report["paints"].as_array().unwrap();
    let tags: Vec<_> = paints.iter().map(|paint| paint["tag"].as_str().unwrap()).collect();

    assert!(tags.contains(&"300i_Base") && tags.contains(&"300_Series_Solid_Red"), "{tags:?}");
    assert!(!tags.iter().any(|tag| tag.starts_with("315p") || tag.starts_with("350r")), "{tags:?}");
    let red = paints.iter().find(|paint| paint["tag"] == "300_Series_Solid_Red").unwrap();
    let is_red = |file: &serde_json::Value| file.as_str().is_some_and(|file| file.to_ascii_lowercase().ends_with("orig_300i_solid_red.mtl"));
    assert!(is_red(&red["material"]), "{red}");
    assert!(red["parts"].as_array().unwrap().iter().any(|part| is_red(&part["material"])), "{red}");
}

/// A power suit: a `.cdf` with a cage, a foot and an emblem, which all author `base.mtl`.
/// The suit has the file `own` for the attachments `own_list`, and one paint with `red.mtl`
/// for `paint_list`. Returns the material that each part draws with: in the suit's own look,
/// in an export with the paint, and in the paint of the paint list.
fn suit_looks(own: &str, own_list: &'static str, paint_list: &'static str) -> [Vec<String>; 3] {
    use crate::pipeline::entity_export::merged_parts_tests::{part_on, skeleton};
    let cdf = r#"<CharacterDefinition><Model File="Test/suit.chr"/><AttachmentList>
        <Attachment Type="CA_SKIN" AName="cage" Binding="Test/cage.skin" Material="Test/base"/>
        <Attachment Type="CA_SKIN" AName="foot" Binding="Test/foot.skin" Material="Test/base"/>
        <Attachment Type="CA_SKIN" AName="emblem" Binding="Test/foot.skin" Material="Test/base"/>
        </AttachmentList></CharacterDefinition>"#;
    let file = |name: &str| {
        crate::test_xml::encode(&format!(r#"<Material><SubMaterials><Material Name="{name}" Shader="Illum"/></SubMaterials></Material>"#))
    };
    let archive = crate::decomposed::texture_container_tests::fixture::archive_with_extra(vec![
        (r"Data\Test\suit.cdf", crate::test_xml::encode(cdf)),
        (r"Data\Test\suit.chr", skeleton()),
        (r"Data\Test\cage.skinm", part_on(1)),
        (r"Data\Test\foot.skinm", part_on(2)),
        (r"Data\Test\base.mtl", file("base")),
        (r"Data\Test\logo.mtl", file("logo")),
        (r"Data\Test\red.mtl", file("red")),
    ]);
    let object = |fields| Value::Object { type_name: "", fields, record_id: None };
    let component = object(vec![("Geometry", object(vec![("SubGeometry", Value::Array(vec![object(vec![
        ("Tags", Value::String("Paint_Red")),
        ("Geometry", object(vec![
            ("Material", object(vec![("path", Value::String("Test/red.mtl"))])),
            ("MaterialAttachments", Value::String(paint_list)),
        ])),
    ])]))]))]);

    let opts = ExportOptions { material_mode: MaterialMode::Colors, lod_level: 0, ..Default::default() };
    let attachments = super::super::geometry_variant::MaterialAttachments { worn: own_list.into(), paints: vec![paint_list.into()] };
    let (mesh, materials, ..) =
        export_entity_from_paths(&archive.p4k, "Test/suit.cdf", own, &attachments, &opts).unwrap();

    // The record has no field, so the component is handed to the painter below.
    let mut data = starbreaker_datacore::dcb_builder::DcbBuilder::new();
    let name_offset = data.add_string2("EntityClassDefinition");
    data.struct_defs.push(starbreaker_datacore::types::StructDefinition {
        name_offset,
        parent_type_index: -1,
        attribute_count: 0,
        first_attribute_index: 0,
        struct_size: 0,
    });
    let data = data.build();
    let db = Database::from_bytes(&data).unwrap();
    let record = Record {
        name_offset: starbreaker_datacore::types::StringId2(-1),
        file_name_offset: starbreaker_datacore::types::StringId(-1),
        tag_offset: starbreaker_datacore::types::StringId2(-1),
        struct_index: 0,
        id: CigGuid::from_bytes([1; 16]),
        instance_index: 0,
        struct_size: 0,
    };
    let mut painter = ShipPainter::new(&db, &archive.p4k, &record, "Test/suit.cdf", None, materials);
    painter.components = vec![component];
    let drawn = |materials: Option<&MtlFile>| -> Vec<String> {
        let materials = &materials.expect("a material set").materials;
        mesh.submeshes.iter().map(|submesh| materials[submesh.material_id as usize].name.clone()).collect()
    };
    let fresh = painter.wear(Some(("Paint_Red", "red")), &mut []).unwrap();
    let scene = PaintedScene { parts: &[], unpainted: &[], payloads: HashMap::new(), gears: 0, equipped: None, hull_file_is_paint: false };
    let paints = painter.paint_list(&scene, &opts, &HashMap::new()).unwrap();
    [drawn(painter.materials.as_ref()), drawn(fresh.materials.as_ref()), drawn(paints[0].materials.as_ref())]
}

/// WOR-4431: the cage of the suit comes first in its mesh, and the paint does not list it.
#[test]
fn an_export_in_a_paint_puts_its_file_on_the_parts_that_it_lists() {
    let [own, fresh, _] = suit_looks("Test/logo.mtl", "foot", "foot");
    assert_eq!(own, ["base", "logo", "base"]);
    assert_eq!(fresh, ["base", "red", "base"]);
}

#[test]
fn a_paint_change_puts_its_file_on_the_parts_that_it_lists() {
    let [.., change] = suit_looks("Test/logo.mtl", "foot", "foot");
    assert_eq!(change, ["base", "red", "base"]);
}

/// The suit lists no part and all wear one file, so only the paint tells the foot from the others.
#[test]
fn a_part_that_only_the_paint_lists_has_slots_of_its_own() {
    let [own, fresh, change] = suit_looks("Test/base.mtl", "", "foot");
    assert_eq!(own, ["base"; 3]);
    assert_eq!(fresh, ["base", "red", "base"]);
    assert_eq!(change, fresh);
}

/// The foot wears the suit's file, but the paint lists only the cage: the foot goes back to the one that the `.cdf` authors.
#[test]
fn a_part_that_the_paint_leaves_out_wears_its_own_material() {
    let [own, fresh, change] = suit_looks("Test/logo.mtl", "foot", " Cage ");
    assert_eq!(own, ["base", "logo", "base"]);
    assert_eq!(fresh, ["red", "base", "base"]);
    assert_eq!(change, fresh);
}

/// A paint with a file and no list goes on the parts that wear the file of the first part. The others keep theirs.
#[test]
fn a_paint_with_no_list_goes_on_the_parts_with_the_file_of_the_first() {
    let [_, fresh, change] = suit_looks("Test/logo.mtl", "foot", "");
    assert_eq!(fresh, ["red", "base", "red"]);
    assert_eq!(change, fresh);
}
