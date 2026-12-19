//! Material sidecar of a `Sphere3D` radar's card (WOR-2220).
//!
//! A `Sphere3D` map/radar display has no screen mesh: the engine builds the
//! hologram at the item's helper and draws the UI canvas on a card with
//! `HoloVolume::card_material_path` (`UISimpleRenderNodeEntityComponentParams.
//! materialName`). No mesh names that material, so the mesh loop never writes
//! its `.materials.json`. [`card_material_to_export`] picks the bindings that
//! need one; the export loops write it with the same writer as a screen mesh
//! (shader graph included) and record its path in
//! `HoloVolume::card_material_sidecar`.

use crate::types::UiBinding;

/// The card material `binding` needs a sidecar for: only a `Sphere3D` holo
/// volume (an `Ellipse2DRTT` display draws on a screen mesh, whose own sidecar
/// carries the material).
pub(super) fn card_material_to_export(binding: &UiBinding) -> Option<&str> {
    let volume = binding.holo_volume.as_ref()?;
    (volume.frame_type == "Sphere3D")
        .then_some(volume.card_material_path.as_deref())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::HoloVolume;

    fn binding(frame_type: &str, card: Option<&str>) -> UiBinding {
        UiBinding {
            holo_volume: Some(HoloVolume {
                frame_type: frame_type.into(),
                card_material_path: card.map(str::to_string),
                ..HoloVolume::default()
            }),
            ..UiBinding::default()
        }
    }

    #[test]
    fn sphere3d_card_material_is_exported() {
        let b = binding("Sphere3D", Some("Materials/UI/ui_general_holo_primitive.mtl"));
        assert_eq!(card_material_to_export(&b), Some("Materials/UI/ui_general_holo_primitive.mtl"));
    }

    #[test]
    fn screen_mesh_and_plain_bindings_export_no_card_material() {
        assert_eq!(card_material_to_export(&binding("Ellipse2DRTT", Some("x.mtl"))), None);
        assert_eq!(card_material_to_export(&binding("Sphere3D", None)), None);
        assert_eq!(card_material_to_export(&UiBinding::default()), None);
    }

    /// The sidecar path is additive: a scene.json written before WOR-2220 has
    /// no `card_material_sidecar` and still reads back.
    #[test]
    fn holo_volume_without_card_sidecar_still_deserializes() {
        let v: HoloVolume = serde_json::from_value(serde_json::json!({"frame_type": "Sphere3D"})).unwrap();
        assert_eq!(v.card_material_sidecar, None);
    }
}
