//! Live regression for CHF head customization and the shader-default binding
//! path. Both shipped default characters must produce a skin graph after
//! their DataCore customizer flags and CHF overrides have been merged.

use starbreaker_3d::character::customization::{
    MaterialLookup, customizable_materials, exported_parameters, port_material_slot, resolve_chf_materials,
};
use starbreaker_3d::character::material_overrides::customize_material;
use starbreaker_3d::shader_graph::{ShaderGraphs, load_material_file};
use starbreaker_datacore::Database;
use starbreaker_p4k::MappedP4k;

#[test]
fn customized_default_heads_have_shader_graphs() {
    let Ok(found) = starbreaker_common::discover::find_p4k() else {
        eprintln!("skipping live CHF graph regression: no Data.p4k installed");
        return;
    };
    let p4k = MappedP4k::open(found.path).unwrap();
    let bytes = p4k.read_file(r"Data\Game2.dcb").or_else(|_| p4k.read_file(r"Data\Game.dcb")).unwrap();
    let db = Database::from_bytes(&bytes).unwrap();
    let lookup = MaterialLookup::load(&db).unwrap();
    let editable = customizable_materials(&db);
    let exported = exported_parameters(&db);
    let head_slot = port_material_slot("head_itemport");
    let mut graphs = ShaderGraphs::open(&p4k, None).unwrap();
    for name in ["masculinedefault", "femininedefault"] {
        let bytes = p4k.read_file(&format!(r"Data\Libs\CharacterCustomizer\{name}.chf")).unwrap();
        let chf = starbreaker_chf::ChfFile::from_chf(&bytes).unwrap().parse().unwrap();
        let materials = resolve_chf_materials(&lookup, &chf.materials);
        let head = materials.iter().find(|m| m.slot == head_slot).unwrap();
        let mut mtl = load_material_file(&p4k, head.mtl_path.as_ref().unwrap()).unwrap();
        let merged = customize_material(&mut mtl, head, editable.get(&head_slot), &exported[&head_slot]);
        assert_eq!(merged.submaterials, vec![0], "{name}");
        // The only values not applied are the default files' one-value
        // makeup opacities (`Makeup1Opacity`): the presets and the shader
        // have only the per-channel `Makeup1OpacityR/G/B`.
        for n in &merged.unknown {
            assert!(exported[&head_slot].contains(&format!("{n}R")), "{name}: {n} not applied");
        }
        for &index in &editable[&head_slot].submaterials {
            let sub = &mtl.materials[index as usize];
            let graph = graphs.material_graph(&p4k, sub).unwrap_or_else(|why| panic!("{name} {}: {why}", sub.name));
            assert!(graph["variant_key"].as_str().is_some_and(|key| !key.is_empty()));
        }
    }
}
