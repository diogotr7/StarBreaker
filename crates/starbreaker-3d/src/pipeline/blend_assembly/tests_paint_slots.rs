//! Tests of a paint whose `.mtl` has fewer materials than the mesh has slots, through the whole
//! decomposed export: its material sidecar and the materials of `scene.blend` (WOR-4194, WOR-4309).

use serde_json::Value;
use starbreaker_blend::reader::BlendFile;

use super::tests_5a_scene_blend::create_test_input;
use super::tests_decal_sheets::{quads, square};
use super::*;
use crate::decomposed::texture_container_tests::fixture::archive_with_extra;
use crate::material_slots::{cover_slots, load_default_material};
use crate::mtl::{parse_mtl, PaintVariant, PartPaint};
use crate::pipeline::ship_paints::cover_mesh_slots;

/// The material files of the ship and of two paints, each with its submaterials. The last one has no `<SubMaterials>`.
const OWN: &str = r#"<Material><SubMaterials><Material Name="hull" Shader="Illum"/><Material Name="trim" Shader="Illum"/>
    <Material Name="panel" Shader="Illum"/><Material Name="cover" Shader="NoDraw"/>
    <Material Name="sign" Shader="MeshDecal"/></SubMaterials></Material>"#;
const SHORT: &str = r#"<Material><SubMaterials><Material Name="hull" Shader="Illum"/><Material Name="trim" Shader="NoDraw"/></SubMaterials></Material>"#;
const SINGLE: &str = r#"<Material Name="only" Shader="Illum"/>"#;
const DEFAULT: &str = r#"<Material Shader="Illum"/>"#;

/// The export of a ship in its own look, with these paints.
fn export(paints: &[(&str, &str)]) -> DecomposedExport {
    export_in(None, paints)
}

/// The export of a ship that wears the paint `worn` (its number in `paints`). Its mesh has a face in each of its five slots.
/// It covers the slots of the worn file as `glb_assembly` does, but does not run that code: a real export must check it.
fn export_in(worn: Option<usize>, paints: &[(&str, &str)]) -> DecomposedExport {
    let encoded = |text: &str| crate::test_xml::encode(text);
    let paths: Vec<String> = paints.iter().map(|(name, _)| format!("Data\\Test\\{name}.mtl")).collect();
    let mut entries = vec![("Data\\Test\\own.mtl", encoded(OWN)), ("Data\\Materials\\material_default.mtl", encoded(DEFAULT))];
    entries.extend(paths.iter().zip(paints).map(|(path, (_, text))| (&**path, encoded(text))));
    let archive = archive_with_extra(entries);
    let p4k = &archive.p4k;
    let materials = |path: &str, text: &str| {
        let parsed = parse_mtl(&encoded(text)).unwrap();
        MtlFile { source_path: Some(path.replace('\\', "/")), ..parsed }
    };

    let mut input = create_test_input("ship", 0);
    input.geometry_path = "Data/Test/ship.cga".into();
    input.material_path = "Data/Test/own.mtl".into();
    input.root_mesh = quads(&[0, 1, 2, 3, 4].map(|slot| (slot, square(2.0 * slot as f32, 0.0, 0.0))));
    let own = materials("Data/Test/own.mtl", OWN);
    let mut hull = worn.map_or_else(|| own.clone(), |worn| materials(&paths[worn], paints[worn].1));
    cover_slots(&mut hull, &input.root_mesh, Some(&own), || load_default_material(p4k)).unwrap();
    input.root_materials = Some(hull);
    input.paint_variants = paths.iter().zip(paints).map(|(path, (name, text))| PaintVariant {
        subgeometry_tag: name.to_string(), palette_id: Some(format!("palette/{name}")), palette: None, display_name: None,
        material_path: Some(path.replace('\\', "/")), materials: Some(materials(path, text)), parts: Vec::new(), is_equipped: false,
    }).collect();
    cover_mesh_slots(&mut input.paint_variants, &input.root_mesh, Some(&own), &input.children, p4k).unwrap();

    let data = starbreaker_datacore::dcb_builder::DcbBuilder::new().build();
    let db = Database::from_bytes(&data).unwrap();
    let opts = ExportOptions { kind: crate::ExportKind::Decomposed, format: crate::ExportFormat::Blend, include_interior: false, ..Default::default() };
    write_decomposed_export_blend(&db, p4k, input, &opts, None, None, None, None).unwrap()
}

fn json_file(export: &DecomposedExport, end: &str) -> Value {
    let file = export.files.iter().find(|file| file.relative_path.ends_with(end)).unwrap_or_else(|| panic!("no {end}"));
    serde_json::from_slice(&file.bytes).unwrap()
}

/// The index, the name and the shader family of each record in the material sidecar of the first paint.
fn records(export: &DecomposedExport) -> Vec<(u64, String, String)> {
    let paints = json_file(export, "/paints.json");
    let sidecar = json_file(export, paints["paint_variants"][0]["exterior_material_sidecar"].as_str().unwrap());
    let text = |record: &Value, field: &str| record[field].as_str().unwrap().to_string();
    let records = sidecar["submaterials"].as_array().unwrap().iter();
    records.map(|record| (record["index"].as_u64().unwrap(), text(record, "submaterial_name"), text(record, "shader_family"))).collect()
}

fn scene_materials(export: &DecomposedExport) -> Vec<String> {
    let scene = export.files.iter().find(|file| file.relative_path.ends_with("/scene.blend")).expect("a scene.blend");
    BlendFile::parse(&scene.bytes).unwrap().ids(b"MA").map(|material| material.id_name().to_string()).collect()
}

fn expected(rows: &[(u64, &str, &str)]) -> Vec<(u64, String, String)> {
    rows.iter().map(|(index, name, family)| (*index, name.to_string(), family.to_string())).collect()
}

/// The panel is not in the file of the paint, and `cover`, which the ship hides, is not either: the engine
/// draws both with its default material. A slot that the paint itself hides stays hidden. `sign` is a decal: without
/// an entry in the paint it draws nothing.
#[test]
fn a_slot_past_the_file_of_a_paint_draws_the_default_material_in_that_paint() {
    let export = export(&[("short", SHORT)]);
    assert_eq!(records(&export), expected(&[
        (0, "hull", "Illum"), (1, "trim", "NoDraw"), (2, "material_default", "Illum"), (3, "material_default", "Illum"),
        (4, "sign", "NoDraw"),
    ]));
    let names = scene_materials(&export);
    for slot in [2, 3] {
        assert!(names.contains(&format!("short:material_default_{slot}")), "{names:?}");
    }
}

/// WOR-4309: a ship that is exported in the short paint has the same materials as one that changes to it. `plain` has the
/// ship's own materials: the paint list has them also when the ship wears another file.
#[test]
fn a_fresh_export_in_a_short_paint_has_the_materials_of_a_change_to_it() {
    let paints = [("short", SHORT), ("plain", OWN)];
    let (fresh, changed) = (export_in(Some(0), &paints), export(&paints));
    assert!(records(&fresh).contains(&(4, "sign".into(), "NoDraw".into())), "{:?}", records(&fresh));
    assert_eq!(records(&fresh), records(&changed));
}

/// WOR-4309: the paint file of an attached part gets the same materials whichever file the part wears in the export.
/// A missing decal has the default there: the decal rule is for the hull.
#[test]
fn a_short_paint_of_a_part_does_not_depend_on_the_file_that_the_part_wears() {
    let archive = archive_with_extra(vec![("Data\\Materials\\material_default.mtl", crate::test_xml::encode(DEFAULT))]);
    let file = |text: &str| parse_mtl(&crate::test_xml::encode(text)).unwrap();
    let covered = |worn: &str| -> Vec<String> {
        let mut children = create_test_input("ship", 1).children;
        children[0].mesh = quads(&[0, 1, 2, 3, 4].map(|slot| (slot, square(2.0 * slot as f32, 0.0, 0.0))));
        children[0].materials = Some(file(worn));
        let part = PartPaint { child: 0, material_path: String::new(), materials: Some(file(SHORT)), palette: None };
        let mut paints = [PaintVariant {
            subgeometry_tag: "short".into(), palette_id: None, palette: None, display_name: None,
            material_path: None, materials: None, parts: vec![part], is_equipped: false,
        }];
        cover_mesh_slots(&mut paints, &children[0].mesh, None, &children, &archive.p4k).unwrap();
        paints[0].parts[0].materials.as_ref().unwrap().materials.iter().map(|material| material.name.clone()).collect()
    };
    assert_eq!(covered(OWN), ["hull", "trim", "material_default", "material_default", "material_default"]);
    assert_eq!(covered(OWN), covered(SHORT));
}

#[test]
fn a_paint_file_with_no_submaterials_draws_every_slot() {
    let export = export(&[("single", SINGLE)]);
    assert_eq!(records(&export), expected(&[0, 1, 2, 3, 4].map(|slot| (slot, "only", "Illum"))));
}

/// A paint with all the slots gets no more records.
#[test]
fn a_paint_with_a_material_for_each_slot_stays_as_it_is() {
    let export = export(&[("full", OWN)]);
    assert_eq!(records(&export), expected(&[(0, "hull", "Illum"), (1, "trim", "Illum"), (2, "panel", "Illum"), (4, "sign", "MeshDecal")]));
}
