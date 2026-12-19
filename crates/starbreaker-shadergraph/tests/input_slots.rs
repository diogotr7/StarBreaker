//! Resource-slot regression coverage for bindings proved by LIVE declarations.
//! These test slot identities, not copied texture values or dimensions.

use starbreaker_shadergraph::binding::tables;

#[test]
fn glass_frost_mask_uses_its_declared_resource_slot() {
    // glassLib: frostMaskTexture declares Texture=$TexSlot14. UITexSlot is
    // an editor ordering hint and must not be used as the resource identity.
    let tables = tables().unwrap();
    let glass = tables.iter().find(|t| t.family == "GlassPBR").unwrap();
    assert_eq!(
        glass.material_textures["frostMaskTexture"].slot,
        "TexSlot14"
    );
    assert!(glass.material_textures["frostMaskTexture"].absent.is_none());
}

#[test]
fn interior_light_tint_uses_its_declared_resource_slot() {
    // InteriorParams declares Texture=$TexSlot13 and sRGBLookup=true.
    // The exported file's format still determines the image encoding.
    let tables = tables().unwrap();
    let hard_surface = tables.iter().find(|t| t.family == "HardSurface").unwrap();
    assert_eq!(
        hard_surface.material_textures["InteriorLightTintMap"].slot,
        "TexSlot13"
    );
    assert!(
        hard_surface.material_textures["InteriorLightTintMap"]
            .absent
            .is_none()
    );
}

#[test]
fn interior_resources_use_all_source_declared_slots_without_defaults() {
    let tables = tables().unwrap();
    let table = tables.iter().find(|t| t.family == "HardSurface").unwrap();
    // InteriorParams supplies these resource identities, independently of
    // whether any particular material authors an image in the slot.
    for (image, slot) in [
        ("RoomMap1", "TexSlot7"), ("RoomMap2", "TexSlot8"),
        ("RoomMap3", "TexSlot9"), ("RoomMap4", "TexSlot10"),
        ("RoomLayoutMap", "TexSlot11"), ("InteriorTintMap", "TexSlot12"),
        ("InteriorCustomMaskMap", "TexSlot14"),
    ] {
        assert_eq!(table.material_textures[image].slot, slot);
        assert!(table.material_textures[image].absent.is_none());
    }
}

#[test]
fn hologram_device_noise_uses_its_source_declared_file() {
    // Illum includes HologramDevice, which declares this fixed engine file.
    let tables = tables().unwrap();
    let illum = tables.iter().find(|t| t.family == "Illum").unwrap();
    assert_eq!(
        illum.engine_textures["screenNoiseMap"],
        "Engine/EngineAssets/Textures/interference.dds"
    );
}
