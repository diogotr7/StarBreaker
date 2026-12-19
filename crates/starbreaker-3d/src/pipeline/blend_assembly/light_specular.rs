//! A light's specular multiplier in Cycles (WOR-1576).
//!
//! The engine scales a light's specular term by its authored
//! `miscParams.specularMultiplier` and leaves its diffuse term alone
//! (`TiledShadingFragLib` `frag_default_light_callback`:
//! `specularScalar *= attenuation * light.color.a`). Cycles has no per-light
//! specular gain (`Light.specular_factor` is EEVEE only), but it can keep a lamp
//! out of glossy rays. `split_by_specular` therefore writes a light whose
//! multiplier `k` is not 1 as its lamp with glossy rays hidden and, when `k > 0`,
//! a glossy-only copy at `k` times the energy. The copy carries `k` so the light
//! state switcher scales it too. `lamp_hidden_rays` gives the base ray mask
//! (camera, plus volume scatter for a light out of fog, WOR-2469).

use super::ExtractedLight;
use starbreaker_blend::{
    OB_HIDE_CAMERA, OB_HIDE_DIFFUSE, OB_HIDE_GLOSSY, OB_HIDE_TRANSMISSION, OB_HIDE_VOLUME_SCATTER,
};

/// The rays a scene lamp is hidden from before the specular split: camera
/// always, and volume scatter when the light's authored `affectsFog` is false
/// (WOR-2469, twin of the add-on's `create_light`). Unauthored keeps the default.
pub(super) fn lamp_hidden_rays(affects_fog: Option<bool>) -> i16 {
    if affects_fog == Some(false) {
        OB_HIDE_CAMERA | OB_HIDE_VOLUME_SCATTER
    } else {
        OB_HIDE_CAMERA
    }
}

/// The lamps that render `light` with the specular multiplier `multiplier`
/// (`None`: not authored, the light is left as it is).
pub(super) fn split_by_specular(light: ExtractedLight, multiplier: Option<f32>) -> Vec<ExtractedLight> {
    let Some(k) = multiplier.filter(|k| *k != 1.0) else {
        return vec![light];
    };
    let mut lamp = light;
    lamp.hidden_rays |= OB_HIDE_GLOSSY;
    if k <= 0.0 {
        return vec![lamp];
    }
    let mut glossy = lamp.clone();
    glossy.hidden_rays =
        (lamp.hidden_rays & !OB_HIDE_GLOSSY) | OB_HIDE_DIFFUSE | OB_HIDE_TRANSMISSION | OB_HIDE_VOLUME_SCATTER;
    glossy.energy_watts *= k;
    glossy.specular_multiplier = Some(k);
    vec![lamp, glossy]
}

#[cfg(test)]
mod tests {
    use super::*;
    use starbreaker_blend::OB_HIDE_CAMERA;

    fn lamp(energy_watts: f32) -> ExtractedLight {
        ExtractedLight {
            name: "synthetic".into(),
            parent_empty_name: None,
            parent_empty_parent_entity_name: None,
            parent_empty_parent_node_name: None,
            parent_empty_loc: [0.0; 3],
            parent_empty_quat: [1.0, 0.0, 0.0, 0.0],
            parent_empty_scale: [1.0; 3],
            position_blend: [0.0; 3],
            rotation_blend: [1.0, 0.0, 0.0, 0.0],
            color: [1.0; 3],
            lamp_type: 2,
            energy_watts,
            radius: 0.0,
            area_size_y: 0.0,
            power_per_intensity: None,
            cutoff_distance: 0.0,
            window: None,
            clip_box: None,
            radius_source: 0.0,
            spot_size: 0.0,
            spot_blend: 0.0,
            intensity_candela: 0.0,
            temperature_k: 0.0,
            use_temperature: false,
            gobo_path: None,
            active_state: String::new(),
            states_json: None,
            semantic_light_kind: String::new(),
            hidden_rays: OB_HIDE_CAMERA,
            source_index: None,
            helper: None,
            specular_multiplier: None,
        }
    }

    #[test]
    fn lamp_out_of_fog_hides_volume_scatter() {
        assert_eq!(lamp_hidden_rays(None), OB_HIDE_CAMERA);
        assert_eq!(lamp_hidden_rays(Some(true)), OB_HIDE_CAMERA);
        assert_eq!(lamp_hidden_rays(Some(false)), OB_HIDE_CAMERA | OB_HIDE_VOLUME_SCATTER);
    }

    #[test]
    fn unauthored_or_unit_multiplier_keeps_one_full_lamp() {
        for multiplier in [None, Some(1.0)] {
            let lamps = split_by_specular(lamp(8.0), multiplier);
            assert_eq!(lamps.len(), 1);
            assert_eq!(lamps[0].hidden_rays, OB_HIDE_CAMERA);
            assert_eq!(lamps[0].energy_watts, 8.0);
        }
    }

    #[test]
    fn zero_multiplier_hides_glossy_rays_and_adds_no_copy() {
        let lamps = split_by_specular(lamp(8.0), Some(0.0));
        assert_eq!(lamps.len(), 1);
        assert_eq!(lamps[0].hidden_rays, OB_HIDE_CAMERA | OB_HIDE_GLOSSY);
        assert_eq!(lamps[0].energy_watts, 8.0, "diffuse keeps the full energy");
        assert_eq!(lamps[0].specular_multiplier, None);
    }

    #[test]
    fn fractional_multiplier_adds_a_glossy_only_copy_at_scaled_energy() {
        let lamps = split_by_specular(lamp(8.0), Some(0.25));
        assert_eq!(lamps.len(), 2);
        assert_eq!(lamps[0].hidden_rays, OB_HIDE_CAMERA | OB_HIDE_GLOSSY);
        assert_eq!(lamps[0].energy_watts, 8.0);
        assert_eq!(
            lamps[1].hidden_rays,
            OB_HIDE_CAMERA | OB_HIDE_DIFFUSE | OB_HIDE_TRANSMISSION | OB_HIDE_VOLUME_SCATTER
        );
        assert_eq!(lamps[1].energy_watts, 2.0);
        assert_eq!(lamps[1].specular_multiplier, Some(0.25));
        assert_eq!(lamps[1].name, lamps[0].name, "the scene writer makes the name unique");
    }

    #[test]
    fn multiplier_above_one_moves_the_boosted_specular_to_the_copy() {
        let lamps = split_by_specular(lamp(8.0), Some(2.0));
        assert_eq!(lamps.len(), 2);
        assert_eq!(lamps[1].energy_watts, 16.0);
        assert_eq!(lamps[0].hidden_rays & OB_HIDE_GLOSSY, OB_HIDE_GLOSSY);
    }
}
