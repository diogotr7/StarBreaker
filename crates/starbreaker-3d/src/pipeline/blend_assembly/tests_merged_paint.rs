//! Tests of a paint on a mesh merged from two parts, of which it lists only the second, through the whole decomposed
//! export: the material sidecar has the materials of the right part at each slot (WOR-4431).

use serde_json::Value;

use super::tests_5a_scene_blend::create_test_input;
use super::tests_decal_sheets::{quads, square};
use super::*;
use crate::decomposed::texture_container_tests::fixture::archive_with_extra;
use crate::material_slots::{paint_parts, PartLooks, PartMaterials};
use crate::mtl::{parse_mtl, PaintVariant};

fn encoded(names: &[&str]) -> Vec<u8> {
    let subs: String = names.iter().map(|name| format!(r#"<Material Name="{name}" Shader="Illum"/>"#)).collect();
    crate::test_xml::encode(&format!("<Material><SubMaterials>{subs}</SubMaterials></Material>"))
}

/// The slot and the name of each record: in an export with the paint, and in the paint of the paint list.
/// The cage wears `cage`, the trunk `own` and in the paint `paint`; the mesh draws each slot of both.
fn records(cage: &[&str], own: &[&str], paint: &[&str]) -> [Vec<(u64, String)>; 2] {
    let files = [("cage", cage), ("own", own), ("red", paint)];
    let paths = files.map(|(name, _)| format!("Data\\Test\\{name}.mtl"));
    let archive = archive_with_extra(paths.iter().zip(files).map(|(path, (_, names))| (&**path, encoded(names))).collect());
    let file = |index: usize| MtlFile {
        source_path: Some(paths[index].replace('\\', "/")), ..parse_mtl(&encoded(files[index].1)).unwrap()
    };
    let faces = |count: usize, z: f32| quads(&(0..count).map(|slot| (slot as u32, square(2.0 * slot as f32, z, z))).collect::<Vec<_>>());
    let looks = |name: &str, listed| PartLooks { name: Some(name.into()), listed: vec![listed], ..Default::default() };

    let mut mesh = faces(cage.len(), 0.0);
    let mut parts = PartMaterials::new(file(0), looks("cage", false));
    let mut trunk = faces(own.len(), 5.0);
    parts.add_part(&mut trunk, &file(1), looks("trunk", true));
    mesh.merge_from(trunk);
    let own = parts.finish();
    let painted = paint_parts(&own, file(2), "trunk", || panic!("not needed")).unwrap();

    let export = |hull: &MtlFile| {
        let mut input = create_test_input("suit", 0);
        input.geometry_path = "Data/Test/suit.cdf".into();
        input.material_path = "Data/Test/own.mtl".into();
        input.root_mesh = mesh.clone();
        input.root_materials = Some(hull.clone());
        input.paint_variants = vec![PaintVariant {
            subgeometry_tag: "red".into(), palette_id: Some("palette/red".into()), palette: None, display_name: None,
            material_path: Some("Data/Test/red.mtl".into()), materials: Some(painted.clone()), parts: Vec::new(), is_equipped: false,
        }];
        let data = starbreaker_datacore::dcb_builder::DcbBuilder::new().build();
        let db = Database::from_bytes(&data).unwrap();
        let opts = ExportOptions { kind: crate::ExportKind::Decomposed, format: crate::ExportFormat::Blend, include_interior: false, ..Default::default() };
        write_decomposed_export_blend(&db, &archive.p4k, input, &opts, None, None, None, None).unwrap()
    };
    let json = |export: &DecomposedExport, end: &str| -> Value {
        let file = export.files.iter().find(|file| file.relative_path.ends_with(end)).unwrap_or_else(|| panic!("no {end}"));
        serde_json::from_slice(&file.bytes).unwrap()
    };
    let read = |export: &DecomposedExport, sidecar: &Value| {
        let sidecar = json(export, sidecar.as_str().unwrap());
        let records = sidecar["submaterials"].as_array().unwrap().iter();
        records.map(|record| (record["index"].as_u64().unwrap(), record["submaterial_name"].as_str().unwrap().to_string())).collect()
    };
    let (fresh, change) = (export(&painted), export(&own));
    [
        read(&fresh, &json(&fresh, "/scene.json")["root_entity"]["material_sidecar"]),
        read(&change, &json(&change, "/paints.json")["paint_variants"][0]["exterior_material_sidecar"]),
    ]
}

fn numbered(names: &[&str]) -> Vec<(u64, String)> {
    names.iter().enumerate().map(|(slot, name)| (slot as u64, name.to_string())).collect()
}

#[test]
fn the_sidecar_of_a_paint_keeps_the_part_that_the_paint_does_not_list() {
    let [fresh, change] = records(&["c0", "c1"], &["o0", "o1"], &["p0", "p1"]);
    assert_eq!(fresh, numbered(&["c0", "c1", "p0", "p1"]));
    assert_eq!(change, fresh);
}

/// The file of the listed part has more materials than that of the first part, and fewer.
#[test]
fn the_slots_do_not_depend_on_the_length_of_the_files() {
    let [fresh, change] = records(&["c0"], &["o0", "o1"], &["p0", "p1", "p2"]);
    assert_eq!(fresh, numbered(&["c0", "p0", "p1"]));
    assert_eq!(change, fresh);
}
