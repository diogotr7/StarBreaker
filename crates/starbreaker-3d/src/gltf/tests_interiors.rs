//! Bundled-GLB placement of interior containers: a container authored on a
//! helper of its owner entity hangs under that helper's node, so its
//! helper-relative `container_transform` (and the lights and meshes below it)
//! resolve to the same owner-frame positions the decomposed export reports.

use super::glb_builder::GlbBuilder;
use crate::pipeline::{InteriorContainerData, LoadedInteriors, MaterialMode};
use gltf_json as json;

// Every name and number below is synthetic.
const LIGHT_SOC: &str = r#"<Entities>
    <Entity EntityClass="LightGroup" Name="synthetic_group" Pos="-7.5,0.5,0.25">
        <EntityComponentLightGroup><BakedInLights>
            <Light><RelativeXForm translation="0.5,0,0"/><EntityComponentLight lightType="Omni"><defaultState intensity="0.125"/><sizeParams lightRadius="7"/></EntityComponentLight></Light>
        </BakedInLights></EntityComponentLightGroup>
    </Entity>
</Entities>"#;

fn builder_with_helper() -> (GlbBuilder, u32) {
    let mut builder = GlbBuilder::new();
    builder.nodes_json.push(json::Node { name: Some("synthetic_owner".into()), ..Default::default() });
    builder.nodes_json.push(json::Node {
        name: Some("Helper_Synthetic".into()),
        translation: Some([10.0, 0.0, 0.0]),
        ..Default::default()
    });
    builder.append_child_to_node(0, 1);
    builder.node_name_to_idx.insert("synthetic_owner".into(), 0);
    builder.node_name_to_idx.insert("helper_synthetic".into(), 1);
    (builder, 1)
}

fn container(parent_node_name: Option<&str>) -> LoadedInteriors {
    LoadedInteriors {
        unique_cgfs: Vec::new(),
        containers: vec![InteriorContainerData {
            name: "synthetic_container".into(),
            parent_entity_name: parent_node_name.map(|_| "synthetic_owner".into()),
            parent_node_name: parent_node_name.map(str::to_owned),
            container_transform: glam::Mat4::IDENTITY.to_cols_array_2d(),
            placements: Vec::new(),
            lights: crate::socpak::lights_from_soc_xml(LIGHT_SOC),
            room_volumes: Vec::new(),
            environment_probes: Vec::new(),
            fog_volumes: Vec::new(),
            projectors: Vec::new(),
            projector_refusals: Vec::new(),
            palette: None,
            proximity_sensors: Vec::new(),
        }],
    }
}

fn attach(builder: &mut GlbBuilder, interiors: &LoadedInteriors) -> Vec<u32> {
    let (scene_nodes, lights) = builder.attach_interiors(
        interiors,
        MaterialMode::None,
        None,
        &mut |_, _| None,
        &mut |_| None,
    );
    assert_eq!(lights.len(), 1);
    scene_nodes.iter().map(|node| node.value() as u32).collect()
}

fn node_named(builder: &GlbBuilder, name: &str) -> usize {
    builder.nodes_json.iter().position(|node| node.name.as_deref() == Some(name)).unwrap()
}

fn children(builder: &GlbBuilder, node: usize) -> Vec<usize> {
    builder.nodes_json[node].children.iter().flatten().map(|child| child.value()).collect()
}

/// World translation of a node through both `matrix` and TRS node transforms.
fn world_translation(builder: &GlbBuilder, node: usize) -> glam::Vec3 {
    let local = |index: usize| {
        let node = &builder.nodes_json[index];
        node.matrix.map_or_else(
            || glam::Mat4::from_translation(glam::Vec3::from_array(node.translation.unwrap_or_default())),
            |matrix| glam::Mat4::from_cols_array(&matrix),
        )
    };
    let mut world = local(node);
    let mut current = node;
    while let Some(parent) = (0..builder.nodes_json.len()).find(|&index| children(builder, index).contains(&current)) {
        world = local(parent) * world;
        current = parent;
    }
    world.w_axis.truncate()
}

#[test]
fn helper_parented_container_hangs_under_its_helper_node() {
    let (mut builder, helper) = builder_with_helper();
    let scene_nodes = attach(&mut builder, &container(Some("Helper_Synthetic")));

    let container_node = node_named(&builder, "interior_synthetic_container");
    assert!(scene_nodes.is_empty(), "a parented container is not a scene root");
    assert_eq!(children(&builder, helper as usize), vec![container_node]);
    let light = children(&builder, container_node)[0];
    assert_eq!(world_translation(&builder, light), glam::Vec3::new(3.0, 0.5, 0.25));
}

#[test]
fn unparented_container_stays_a_scene_root() {
    let (mut builder, helper) = builder_with_helper();
    let scene_nodes = attach(&mut builder, &container(None));

    let container_node = node_named(&builder, "interior_synthetic_container");
    assert_eq!(scene_nodes, vec![container_node as u32]);
    assert!(children(&builder, helper as usize).is_empty());
}

#[test]
fn prefixed_helper_node_is_found_like_the_nmc_helper_lookup() {
    let (mut builder, helper) = builder_with_helper();
    builder.nodes_json[helper as usize].name = Some("body_7_Helper_Synthetic".into());
    builder.node_name_to_idx.remove("helper_synthetic");
    builder.node_name_to_idx.insert("body_7_helper_synthetic".into(), helper);
    let scene_nodes = attach(&mut builder, &container(Some("Helper_Synthetic")));

    let container_node = node_named(&builder, "interior_synthetic_container");
    assert!(scene_nodes.is_empty());
    assert_eq!(children(&builder, helper as usize), vec![container_node]);
}

#[test]
fn container_whose_helper_has_no_node_hangs_under_its_owner_entity() {
    let (mut builder, helper) = builder_with_helper();
    let scene_nodes = attach(&mut builder, &container(Some("helper_absent")));

    let container_node = node_named(&builder, "interior_synthetic_container");
    assert!(scene_nodes.is_empty());
    assert_eq!(children(&builder, 0), vec![helper as usize, container_node]);
}

#[test]
fn container_whose_parents_have_no_node_stays_a_scene_root() {
    let (mut builder, helper) = builder_with_helper();
    builder.node_name_to_idx.remove("synthetic_owner");
    let scene_nodes = attach(&mut builder, &container(Some("helper_absent")));

    let container_node = node_named(&builder, "interior_synthetic_container");
    assert_eq!(scene_nodes, vec![container_node as u32]);
    assert_eq!(children(&builder, 0), vec![helper as usize]);
}

#[test]
fn exported_light_states_include_the_effective_colour() {
    use super::{ExportOptionsMetadata, GlbInput, GlbLoaders, GlbMetadata, GlbOptions, write_glb};

    let mut interiors = container(None);
    interiors.containers[0].lights = crate::socpak::lights_from_soc_xml(
        r#"<Entities>
        <Entity EntityClass="Light" Name="with_temperature">
            <PropertiesDataCore><EntityComponentLight lightType="Omni" useTemperature="true">
                <defaultState intensity="1" temperature="4500"><color r="0.25" g="0.5" b="0.75"/></defaultState>
                <auxiliaryState intensity="0" temperature="8000"><color r="0.25" g="0.5" b="0.75"/></auxiliaryState>
                <emergencyState intensity="2"><color r="0.75" g="0.5" b="0.25"/></emergencyState>
                <offState intensity="0"/>
            </EntityComponentLight></PropertiesDataCore>
        </Entity>
        <Entity EntityClass="Light" Name="without_temperature">
            <PropertiesDataCore><EntityComponentLight lightType="Omni" useTemperature="false">
                <defaultState intensity="1" temperature="4500"><color r="0.25" g="0.5" b="0.75"/></defaultState>
            </EntityComponentLight></PropertiesDataCore>
        </Entity>
        </Entities>"#,
    );
    let glb = write_glb(
        GlbInput {
            root_mesh: None,
            root_materials: None,
            root_textures: None,
            root_nmc: None,
            root_palette: None,
            skeleton_bones: Vec::new(),
            children: Vec::new(),
            interiors,
            animations: Vec::new(),
        },
        &mut GlbLoaders {
            load_textures: &mut |_, _| None,
            load_interior_mesh: &mut |_| None,
        },
        &GlbOptions {
            material_mode: MaterialMode::None,
            preserve_textureless_decal_primitives: false,
            preserve_material_slots: false,
            metadata: GlbMetadata {
                entity_name: Some("synthetic".into()),
                geometry_path: None,
                material_path: None,
                export_options: ExportOptionsMetadata {
                    kind: "Bundled".into(),
                    material_mode: "None".into(),
                    format: "Glb".into(),
                    lod_level: 0,
                    texture_mip: 0,
                    include_attachments: false,
                    include_interior: true,
                },
            },
            fallback_palette: None,
        },
    )
    .unwrap();
    let glb = gltf::Glb::from_slice(&glb).unwrap();
    let document: serde_json::Value = serde_json::from_slice(&glb.json).unwrap();
    let lights = document["extensions"]["KHR_lights_punctual"]["lights"]
        .as_array()
        .unwrap();
    assert_eq!(lights.len(), 2);
    let stateful = &lights[0]["extras"];
    assert_eq!(stateful["active_state"], "defaultState");
    assert_eq!(stateful["states"]["auxiliaryState"]["intensity_raw"], 0.0);
    for (light, state, authored, expected) in [
        (
            stateful,
            "defaultState",
            Some([0.25, 0.5, 0.75]),
            Some(crate::socpak::temperature_rgb(4500.0)),
        ),
        (
            stateful,
            "auxiliaryState",
            Some([0.25, 0.5, 0.75]),
            Some(crate::socpak::temperature_rgb(8000.0)),
        ),
        (
            stateful,
            "emergencyState",
            Some([0.75, 0.5, 0.25]),
            Some([0.75, 0.5, 0.25]),
        ),
        (stateful, "offState", None, None),
        (
            &lights[1]["extras"],
            "defaultState",
            Some([0.25, 0.5, 0.75]),
            Some([0.25, 0.5, 0.75]),
        ),
    ] {
        let entry = &light["states"][state];
        assert_eq!(entry["color"], serde_json::json!(authored), "{state}");
        let actual: Option<[f32; 3]> =
            serde_json::from_value(entry["effective_color"].clone()).unwrap();
        assert_eq!(actual, expected, "{state}");
    }
    assert_eq!(
        stateful["color"],
        stateful["states"]["defaultState"]["effective_color"]
    );
}
