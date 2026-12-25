//! `GeomLink`: a LightGroup light names the IncludedObjects brush it drives
//! (`<GeomLink BrushID="N"/>`, N = the brush's index in its `.soc`). Both ends
//! carry the same `<soc>#<N>` key so the export can join them.
use super::*;

/// IncludedObjects chunk with `count` type-1 brushes of one synthetic CGF.
fn brushes(count: usize) -> Vec<u8> {
    let mut buf = vec![0u8; 4];
    buf.extend(1u32.to_le_bytes());
    let mut path = b"objects/synthetic/strip.cgf".to_vec();
    path.resize(256, 0);
    buf.extend(path);
    buf.extend(0u16.to_le_bytes());
    buf.extend(0u16.to_le_bytes());
    buf.extend([0u8; 28]);
    let mut objects = Vec::new();
    for i in 0..count {
        objects.extend(1u32.to_le_bytes());
        objects.extend([0u8; 56]);
        objects.extend(0u16.to_le_bytes()); // cgf index
        objects.extend(0u16.to_le_bytes());
        for v in [1.0, 0.0, 0.0, i as f64, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0f64] {
            objects.extend(v.to_le_bytes());
        }
        objects.extend(0u64.to_le_bytes());
        let mut extra = [0u8; 16];
        extra[4..6].copy_from_slice(&0xFFFFu16.to_le_bytes());
        objects.extend(extra);
    }
    buf.extend((objects.len() as u32).to_le_bytes());
    buf.extend(objects);
    buf
}

/// CrCh file holding an IncludedObjects chunk and a CryXMLB chunk.
fn soc(included: &[u8], xml: &[u8]) -> Vec<u8> {
    let mut soc = Vec::new();
    for word in [0x68437243u32, 0x746, 2, 16] { soc.extend(word.to_le_bytes()); }
    let data_start = 16 + 2 * 16;
    for (tag, id, len, off) in [
        (crch::INCLUDED_OBJECTS, 71i32, included.len(), data_start),
        (crch::CRYXMLB, 72i32, xml.len(), data_start + included.len()),
    ] {
        soc.extend(tag.to_le_bytes());
        soc.extend(1u16.to_le_bytes());
        soc.extend(id.to_le_bytes());
        soc.extend((len as u32).to_le_bytes());
        soc.extend((off as u32).to_le_bytes());
    }
    soc.extend(included);
    soc.extend(xml);
    soc
}

fn light(name: &str, geom_link: &str) -> String {
    format!(
        r#"<Light Name="{name}">
             <EntityComponentLight lightType="Planar" useTemperature="0">
               <defaultState intensity="0.05"><color r="1" g="0.5" b="0.25"/></defaultState>
             </EntityComponentLight>
             {geom_link}
             <RelativeXForm rotation="1,0,0,0" translation="0,0,0"/>
           </Light>"#
    )
}

#[test]
fn a_geom_link_names_the_brush_it_drives() {
    let xml = crate::test_xml::encode(&format!(
        r#"<Entities><Entity Name="synthetic_group" Pos="0,0,0" EntityClass="LightGroup">
             <EntityComponentLightGroup><BakedInLights>{}{}</BakedInLights></EntityComponentLightGroup>
           </Entity></Entities>"#,
        light("linked", r#"<GeomLink BrushID="1" SubObjectName="glow_a"/>"#),
        light("unlinked", ""),
    ));
    let (payload, ..) = parse_soc(
        &soc(&brushes(2), &xml),
        "synthetic.soc",
        glam::Mat4::IDENTITY.to_cols_array_2d(),
        &HashSet::new(),
    )
    .unwrap();
    let keys: Vec<_> = payload.meshes.iter().map(|m| m.brush_key.as_deref()).collect();
    assert_eq!(keys, [Some("synthetic.soc#0"), Some("synthetic.soc#1")]);
    let links: Vec<_> = payload.lights.iter().map(|l| l.geom_link_brush_key.as_deref()).collect();
    assert_eq!(links, [Some("synthetic.soc#1"), None]);
    let nodes: Vec<_> = payload.lights.iter().map(|l| l.geom_link.as_ref().and_then(|g| g.sub_object.as_deref())).collect();
    assert_eq!(nodes, [Some("glow_a"), None]);

    // The export rebuilds every component light in `LightResolver::resolve`;
    // the link must survive that rebuild to reach scene.json.
    let mut bytes = [0_u8; 120]; // synthetic empty v8 database
    bytes[4..8].copy_from_slice(&8_u32.to_le_bytes());
    let db = starbreaker_datacore::database::Database::from_bytes(&bytes).unwrap();
    let mut resolver = light_component::LightResolver::new(&db);
    let resolved: Vec<_> = payload.lights.into_iter().map(|l| resolver.resolve(l)).collect();
    let links: Vec<_> = resolved.iter().map(|l| l.geom_link_brush_key.as_deref()).collect();
    assert_eq!(links, [Some("synthetic.soc#1"), None]);
}

#[test]
fn a_brush_key_reaches_the_placement_identity() {
    let mesh = InteriorMesh {
        cgf_path: "objects/synthetic/strip.cgf".into(),
        material_path: None,
        placed_material_path: None,
        transform: glam::Mat4::IDENTITY.to_cols_array_2d(),
        entity_class_guid: None,
        entity_class_name: None,
        tint_palette_name: None,
        ui_canvas_guid: None,
        ui_location_loc_key: None,
        entity: Default::default(),
        brush_key: Some("synthetic.soc#3".into()),
    };
    let identity = crate::pipeline::interior_entities::placement_identity(&mesh);
    assert_eq!(identity.brush_key.as_deref(), Some("synthetic.soc#3"));
}

/// LIVE data (skips without a Data.p4k): the Clipper corridor's two linked
/// ceiling strips (`Decal_Glow_Linked` on `drak_mod_com_wall_component_150_01`)
/// are named by a light's GeomLink.
#[test]
fn clipper_strips_are_named_by_a_light_geom_link() {
    let Some(p4k) = crate::test_p4k::p4k() else { return };
    let identity = glam::Mat4::IDENTITY.to_cols_array_2d();
    let payload = load_interior_from_socpak(
        p4k,
        r"Data\ObjectContainers\Ships\DRAK\Clipper\base_int_body_main.socpak",
        identity,
        identity,
        &[],
    )
    .unwrap();
    let linked: HashSet<&str> =
        payload.lights.iter().filter_map(|l| l.geom_link_brush_key.as_deref()).collect();
    let strips = payload
        .meshes
        .iter()
        .filter(|m| m.cgf_path.ends_with("drak_mod_com_wall_component_150_01.cgf"))
        .filter(|m| m.brush_key.as_deref().is_some_and(|key| linked.contains(key)))
        .count();
    assert_eq!(strips, 2);
}
