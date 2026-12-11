//! The light clip box of a baked-in LightGroup light (WOR-1517).
//!
//! [`parse`] reads `RelativeClipBounds` (box edges `col0..col2` and corner `col3`,
//! in the LightGroup entity's frame, the frame of `RelativeXForm`) and
//! `ClipFadeAABB` from a `Light` node and returns them as a
//! [`LightClipBox`] in the light's own frame. [`use_clip_box`] reads the
//! component flag that switches the box on. Engine rule:
//! `docs/engine-light-ambient-exposure-rule.md`, "Light clip box".

use glam::{DQuat, DVec3};
use starbreaker_cryxml::{CryXml, CryXmlNode};

use super::light_component::LightComponent;
use crate::types::LightClipBox;

/// The LightGroup entity's frame, which `RelativeClipBounds` is written in.
pub(super) struct GroupFrame<'a> {
    pub position: &'a [f64; 3],
    pub rotation: &'a [f64; 4],
    pub scale: &'a [f64; 3],
}

/// `clipBoxParams.useClipBox` of a light component, None when not authored.
pub(crate) fn use_clip_box(component: &LightComponent) -> Option<bool> {
    component.boolean("clipBoxParams.useClipBox")
}

/// The box of `light_node` in the frame of the light at `light_position` /
/// `light_rotation` (container frame, `[w, x, y, z]`). None when the node has
/// no `RelativeClipBounds` or no `ClipFadeAABB`: without both, the box is not
/// known.
pub(super) fn parse(
    xml: &CryXml,
    light_node: &CryXmlNode,
    group: &GroupFrame<'_>,
    light_position: &[f64; 3],
    light_rotation: &[f64; 4],
) -> Option<LightClipBox> {
    let child = |tag: &str| xml.node_children(light_node).find(|c| xml.node_tag(c) == tag);
    let attr = |node: &CryXmlNode, key: &str| -> Option<[f64; 3]> {
        let (_, value) = xml.node_attributes(node).find(|(k, _)| *k == key)?;
        let mut parts = value.split(',').map(|v| v.trim().parse::<f64>());
        let out = [parts.next()?.ok()?, parts.next()?.ok()?, parts.next()?.ok()?];
        parts.next().is_none().then_some(out)
    };
    let bounds = child("RelativeClipBounds")?;
    let fade = child("ClipFadeAABB")?;
    let cols = [attr(bounds, "col0")?, attr(bounds, "col1")?, attr(bounds, "col2")?];
    let corner = attr(bounds, "col3")?;
    let (fade_min, fade_max) = (attr(fade, "min")?, attr(fade, "max")?);

    let quat = |q: &[f64; 4]| DQuat::from_xyzw(q[1], q[2], q[3], q[0]);
    let group_rotation = quat(group.rotation);
    let scale = DVec3::from_array(*group.scale);
    let to_container = |v: [f64; 3]| group_rotation * (DVec3::from_array(v) * scale);
    let to_light = quat(light_rotation).inverse();
    let origin = DVec3::from_array(*group.position) + to_container(corner) - DVec3::from_array(*light_position);
    Some(LightClipBox {
        origin: (to_light * origin).to_array(),
        axes: cols.map(|col| (to_light * to_container(col)).to_array()),
        fade_min: fade_min.map(|v| v as f32),
        fade_max: fade_max.map(|v| v as f32),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_doc(body: &str, group_rotation: [f64; 4], light_position: [f64; 3], light_rotation: [f64; 4]) -> Option<LightClipBox> {
        let bytes = crate::test_xml::encode(&format!("<Light>{body}</Light>"));
        let xml = starbreaker_cryxml::from_bytes(&bytes).unwrap();
        let group = GroupFrame { position: &[10.0, 0.0, 0.0], rotation: &group_rotation, scale: &[1.0; 3] };
        parse(&xml, xml.root(), &group, &light_position, &light_rotation)
    }

    const BOX: &str = r#"<RelativeClipBounds col0="50,0,0" col1="0,330,0" col2="0,0,90" col3="15,-180,-35"/>
        <ClipFadeAABB min="0.1,0.15,0.2" max="0.9,0.85,0.5"/>"#;

    #[test]
    fn box_is_written_in_the_lights_frame() {
        // Group at x = 10, no rotation; light at (37, 126, -23) in the container.
        let b = parse_doc(BOX, [1.0, 0.0, 0.0, 0.0], [37.0, 126.0, -23.0], [1.0, 0.0, 0.0, 0.0]).unwrap();
        assert_eq!(b.origin, [10.0 + 15.0 - 37.0, -180.0 - 126.0, -35.0 + 23.0]);
        assert_eq!(b.axes, [[50.0, 0.0, 0.0], [0.0, 330.0, 0.0], [0.0, 0.0, 90.0]]);
        assert_eq!((b.fade_min, b.fade_max), ([0.1, 0.15, 0.2], [0.9, 0.85, 0.5]));
    }

    #[test]
    fn group_and_light_rotations_are_applied() {
        let half = std::f64::consts::FRAC_1_SQRT_2;
        let quarter_z = [half, 0.0, 0.0, half]; // +90 degrees about z
        // Group turned +90 about z, light turned the same: in the light's frame the
        // box reads as authored in the group frame, offset by the light position.
        let b = parse_doc(BOX, quarter_z, [10.0, 0.0, 0.0], quarter_z).unwrap();
        for (axis, want) in b.axes.iter().zip([[50.0, 0.0, 0.0], [0.0, 330.0, 0.0], [0.0, 0.0, 90.0]]) {
            for k in 0..3 {
                assert!((axis[k] - want[k]).abs() < 1e-9, "{:?}", b.axes);
            }
        }
        // Light not turned: the box edges are turned by the group's rotation.
        let b = parse_doc(BOX, quarter_z, [10.0, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0]).unwrap();
        assert!((b.axes[0][1] - 50.0).abs() < 1e-9 && b.axes[0][0].abs() < 1e-9, "{:?}", b.axes);
    }

    #[test]
    fn no_box_without_bounds_and_fade() {
        let identity = [1.0, 0.0, 0.0, 0.0];
        assert_eq!(parse_doc("", identity, [0.0; 3], identity), None);
        let bounds_only = r#"<RelativeClipBounds col0="1,0,0" col1="0,1,0" col2="0,0,1" col3="0,0,0"/>"#;
        assert_eq!(parse_doc(bounds_only, identity, [0.0; 3], identity), None);
    }
}
