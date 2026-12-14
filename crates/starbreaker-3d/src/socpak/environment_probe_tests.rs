//! Tests for baked environment probe extraction (`environment_probe`).
//! All values are synthetic; the layout mirrors a light group's `BakedInLights`.
use super::*;

const SOC: &str = r#"<Entities>
<Entity Name="SyntheticGroup" EntityClass="LightGroup" Pos="1,2,3" Rotate="0.70710677,0,0,0.70710677">
  <EntityComponentLightGroup><BakedInLights>
    <Light Name="lamp"><EntityComponentLight lightType="Omni"><defaultState intensity="0.5"/></EntityComponentLight></Light>
    <EnvironmentProbe EntityCryGUID="probe-guid" Name="SyntheticProbe">
      <EntityComponentEnvironmentLight active="1" affectsThisAreaOnly="1" sortPriority="3">
        <runtimeParams enable="0"/>
        <sizeParams sizeX="4" sizeY="5" sizeZ="6" global="0"/>
        <defaultState intensity="2.25" cubemapTextureOverride=""><color r="1" g="0.5" b="0.25"/></defaultState>
        <auxiliaryState intensity="0.125" cubemapTextureOverride="Data/Synthetic/aux_cm.dds"><color r="1" g="1" b="1"/></auxiliaryState>
        <projectionParams boxProject="1" boxSizeX="7" boxSizeY="8" boxSizeZ="9"/>
        <miscParams specularMultiplier="0.75" attenuationFalloffMax="0.375" cubemapTexture="Data/Synthetic/room/cubemaps/probe_cm.dds"/>
      </EntityComponentEnvironmentLight>
      <RelativeXForm rotation="1,0,0,0" translation="1,0,0"/>
    </EnvironmentProbe>
  </BakedInLights></EntityComponentLightGroup>
</Entity>
</Entities>"#;

fn probes() -> Vec<EnvironmentProbe> {
    let bytes = crate::test_xml::encode(SOC);
    extract(&starbreaker_cryxml::from_bytes(&bytes).unwrap())
}

#[test]
fn probe_in_baked_in_lights_is_extracted_with_group_frame() {
    let probes = probes();
    assert_eq!(probes.len(), 1, "the lamp is not a probe");
    let probe = &probes[0];
    assert_eq!(probe.name, "SyntheticProbe");
    assert_eq!(probe.entity_id.as_deref(), Some("probe-guid"));
    assert_eq!(probe.group, "SyntheticGroup");
    // Group turns +90 deg about Z: the local +X offset lands on +Y.
    let expected = [1.0, 3.0, 3.0];
    for (got, want) in probe.position.iter().zip(expected) {
        assert!((got - want).abs() < 1e-6, "{:?}", probe.position);
    }
    assert!((probe.rotation[0] - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-6);
    assert_eq!(probe.transform_basis, "cryengine_z_up");
}

#[test]
fn probe_fields_and_states_follow_the_component() {
    let probe = &probes()[0];
    assert_eq!(probe.active, Some(true));
    assert_eq!(probe.runtime, Some(false));
    assert_eq!(probe.affects_this_area_only, Some(true));
    assert_eq!(probe.sort_priority, Some(3));
    assert_eq!(probe.box_size_m, Some([4.0, 5.0, 6.0]));
    assert_eq!(probe.global, Some(false));
    assert_eq!(probe.attenuation_falloff_max, Some(0.375));
    assert_eq!(probe.specular_multiplier, Some(0.75));
    assert_eq!(probe.box_projection, Some(true));
    assert_eq!(probe.box_projection_size_m, Some([7.0, 8.0, 9.0]));
    assert_eq!(probe.active_state, "defaultState");
    assert_eq!(probe.intensity, Some(2.25));
    assert_eq!(probe.color, Some([1.0, 0.5, 0.25]));
    assert_eq!(probe.states.len(), 2, "unauthored states stay absent");
    assert_eq!(probe.states["defaultState"].cubemap_override, None);
    assert_eq!(probe.states["auxiliaryState"].intensity, Some(0.125));
    assert_eq!(
        probe.states["auxiliaryState"].cubemap_override.as_deref(),
        Some("Data/Synthetic/aux_cm.dds")
    );
    assert_eq!(probe.cubemap_source.as_deref(), Some("Data/Synthetic/room/cubemaps/probe_cm.dds"));
}

#[test]
fn diffuse_cube_is_the_diff_sibling() {
    assert_eq!(diffuse_sibling("Data/A/b_cm.dds").as_deref(), Some("Data/A/b_cm_diff.dds"));
    assert_eq!(diffuse_sibling("Data/A/b_cm.DDS").as_deref(), Some("Data/A/b_cm_diff.DDS"));
    assert_eq!(diffuse_sibling("Data/A/b_cm.tif"), None);
}

#[test]
fn socpak_serves_paths_under_its_mount_directory() {
    let socpak = "Data\\Synthetic\\room.socpak";
    assert_eq!(
        socpak_entry_for(socpak, "Data/Synthetic/Room/cubemaps/probe_cm.dds").as_deref(),
        Some("room\\cubemaps\\probe_cm.dds")
    );
    assert_eq!(socpak_entry_for("Synthetic/room.socpak", "Synthetic/room/x.dds").as_deref(), Some("room\\x.dds"));
    assert_eq!(socpak_entry_for(socpak, "Data/Synthetic/roomier/x.dds"), None);
    assert_eq!(socpak_entry_for(socpak, "Data/Other/room/x.dds"), None);
}

#[test]
fn delta_moves_and_turns_the_probe() {
    let probe = probes().remove(0);
    let delta = glam::Mat4::from_translation(glam::Vec3::new(10.0, 0.0, 0.0)).to_cols_array_2d();
    let moved = probe.clone().transformed(delta);
    assert!((moved.position[0] - (probe.position[0] + 10.0)).abs() < 1e-6);
    assert_eq!(moved.position[1], probe.position[1]);
}
