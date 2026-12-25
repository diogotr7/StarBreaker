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
