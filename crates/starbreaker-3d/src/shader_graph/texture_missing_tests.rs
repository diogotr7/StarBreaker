//! Missing texture causes stay distinct from a table's absent-slot channels.
//! Synthetic records exercise missing exports, virtual inputs and size queries.

use super::textures::{DdsInfo, material_textures};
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

#[test]
fn absent_slot_channels_do_not_replace_a_named_missing_image_or_virtual_input() {
    for (source, virtual_slot, reason) in [
        (
            "synthetic/missing.dds",
            false,
            "the export has no image of synthetic/missing.dds",
        ),
        (
            "$SyntheticRuntime",
            true,
            "the slot has the virtual input $SyntheticRuntime",
        ),
    ] {
        let record = serde_json::json!({"texture_slots": [{
            "slot": "TexSlot1", "source_path": source, "is_virtual": virtual_slot, "export_path": null
        }]});
        let out = material_textures(&table(), &record, &mut |_| -> Result<DdsInfo, String> {
            panic!("no file")
        });
        assert!(!out.constants.contains_key("Synthetic"), "{source}");
        assert_eq!(out.missing["Synthetic"], reason);
    }
}

#[test]
fn constant_channels_do_not_prove_the_dimensions_of_an_absent_engine_image() {
    let out = material_textures(&table(), &serde_json::json!({}), &mut |_| panic!("no file"));
    assert_eq!(out.constants["Synthetic"], [0.125, 0.25, 0.375, 0.5]);
    assert!(!out.sizes.contains_key("Synthetic"));
}
