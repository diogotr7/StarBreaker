//! Missing texture causes stay distinct from a table's absent-slot channels.
//! Synthetic records exercise missing exports, files not in the game data,
//! virtual inputs and size queries.

use super::textures::{DdsInfo, NoFormat, textures_no_slot};
use starbreaker_shadergraph::binding::{Table, tables};

fn table() -> Table {
    let mut table = tables().unwrap().remove(0);
    table.material_textures = serde_json::from_value(serde_json::json!({
        "Synthetic": {"slot": "TexSlot1", "absent": {
            "channels": [0.125, 0.25, 0.375, 0.5], "assumed": "assumed: synthetic test channels"
        }}
    }))
    .unwrap();
    table.layer_textures.clear();
    table
}

fn synthetic_slot(source: &str, virtual_slot: bool) -> serde_json::Value {
    serde_json::json!({"texture_slots": [{
        "slot": "TexSlot1", "source_path": source, "is_virtual": virtual_slot, "export_path": null
    }]})
}

/// A file that is in the game data but has no exported image is an export
/// fault, and a virtual input is bound at run time: neither is an empty slot.
#[test]
fn absent_slot_channels_do_not_replace_an_unexported_image_or_virtual_input() {
    for (source, virtual_slot, reason) in [
        ("synthetic/unexported.dds", false, "the export has no image of synthetic/unexported.dds"),
        ("$SyntheticRuntime", true, "the slot has the virtual input $SyntheticRuntime"),
    ] {
        let mut info = |path: &str| -> Result<DdsInfo, NoFormat> {
            assert!(!virtual_slot, "a virtual input is not looked up: {path}");
            Ok(DdsInfo { unorm: true, channels: 4, srgb: false, signed: false, size: (4, 4), cube: false, pictures: 1, average: None })
        };
        let out = textures_no_slot(&table(), &synthetic_slot(source, virtual_slot), &mut info);
        assert!(!out.constants.contains_key("Synthetic"), "{source}");
        assert_eq!(out.missing["Synthetic"], reason);
    }
}

/// A file that the material names and the game data does not have does not
/// load: the engine draws the slot as an empty one (WOR-2311: the GlassPBR
/// cracks mask of the medical vial glass), so the slot takes the absent
/// channels.
#[test]
fn a_slot_whose_file_is_not_in_the_game_data_takes_the_absent_channels() {
    let record = synthetic_slot("synthetic/not_in_p4k.dds", false);
    let out = textures_no_slot(&table(), &record, &mut |_| Err(NoFormat::NotInGameData));
    assert!(!out.missing.contains_key("Synthetic"));
    assert_eq!(out.constants["Synthetic"], [0.125, 0.25, 0.375, 0.5]);
    assert!(!out.inputs.contains_key("Synthetic") && !out.sizes.contains_key("Synthetic"));
}

#[test]
fn constant_channels_do_not_prove_the_dimensions_of_an_absent_engine_image() {
    let out = textures_no_slot(&table(), &serde_json::json!({}), &mut |_| panic!("no file"));
    assert_eq!(out.constants["Synthetic"], [0.125, 0.25, 0.375, 0.5]);
    assert!(!out.sizes.contains_key("Synthetic"));
}

#[test]
fn missing_hardsurface_layer_texture_uses_archive_image_and_neutral_average() {
    let table = tables().unwrap().into_iter().find(|t| t.family == "HardSurface").unwrap();
    let record = serde_json::json!({"layer_manifest": [{
        "name": "Primary",
        "texture_slots": [
            {"slot": "TexSlot2", "source_path": "synthetic/missing.dds", "is_virtual": false},
            {"slot": "TexSlot3", "source_path": "", "is_virtual": false},
            {"slot": "TexSlot6", "source_path": "synthetic/unreadable.dds", "is_virtual": false}
        ]
    }]});
    let replacement = "Engine/EngineAssets/TextureMsg/ReplaceMeRelease.dds";
    let mut info = |path: &str| match path {
        path if path == replacement => Ok(DdsInfo {
            unorm: true, channels: 4, srgb: true, signed: false, size: (4, 4), cube: false, pictures: 1, average: Some(0.25)
        }),
        "synthetic/unreadable.dds" => Err(NoFormat::Refused("synthetic read failure".into())),
        _ => Err(NoFormat::NotInGameData),
    };
    let out = textures_no_slot(&table, &record, &mut info);
    for name in ["Primary_Normal", "Primary_Gloss"] {
        assert_eq!(out.images.get(name).map(String::as_str), Some(replacement), "{name}");
        assert_eq!(out.inputs[name].encoding, starbreaker_shadergraph::Encoding::Srgb);
        assert_eq!(out.sizes[name], (4, 4));
    }
    assert_eq!(out.inputs["Primary_Gloss"].channels[0], starbreaker_shadergraph::reads::Channel::Alpha);
    assert!(!out.images.contains_key("Primary_Height"));
    assert!(!out.images.contains_key("Primary_Specular"));
    let averages = super::textures::layer_slot_averages(Some(&table), &record, &mut info);
    assert_eq!(averages["Primary_TexSlot2"], Some(1.0));
    assert_eq!(averages["Primary_TexSlot6"], None);
    assert!(!averages.contains_key("Primary_TexSlot3"));
}
