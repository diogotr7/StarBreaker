//! `GeomLink`: the brush a LightGroup light drives.
//!
//! A baked light can carry `<GeomLink BrushID="N"/>`. N is the index of a brush
//! in its `.soc`'s IncludedObjects list (checked on the Clipper's
//! `base_int_body_main.soc`: 169 of 213 links land within 1 m of their brush,
//! nearly all light fixtures; the other 44 show no common index shift, and most
//! of them share a few far brushes). The index counts type-1 records only; that
//! soc has no type-7 / type-16 records, so their effect is unverified. The engine drives the instance glow of that brush
//! from the light (`instData.glow` in `ShadeLib.CalculateEmissive`), which is
//! the only glow a `*_Linked` material has. Both ends get the key
//! `<soc>#<N>` ([`brush_key`]); [`resolve`] turns a light's raw id into it.
//! `SubObjectName`, when present, names the glow node inside the brush's geometry.
use starbreaker_cryxml::{CryXml, CryXmlNode};

use crate::types::{InteriorMesh, LightInfo};

/// The key of brush `index` of `.soc` `soc`.
pub(crate) fn brush_key(soc: &str, index: usize) -> String {
    format!("{soc}#{index}")
}

/// One authored `GeomLink`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GeomLink {
    /// Index of the brush in its `.soc`'s IncludedObjects list.
    pub brush_id: u32,
    /// Node of the brush's geometry that glows; `None` for the whole brush.
    pub sub_object: Option<String>,
}

/// The `GeomLink` child of a baked `Light` node.
pub(super) fn parse(xml: &CryXml, light_node: &CryXmlNode) -> Option<GeomLink> {
    let link = xml.node_children(light_node).find(|node| xml.node_tag(node) == "GeomLink")?;
    let (_, value) = xml.node_attributes(link).find(|(key, _)| *key == "BrushID")?;
    match value.parse() {
        Ok(brush_id) => Some(GeomLink {
            brush_id,
            sub_object: xml
                .node_attributes(link)
                .find(|(key, value)| *key == "SubObjectName" && !value.is_empty())
                .map(|(_, value)| value.to_owned()),
        }),
        Err(_) => {
            log::warn!("GeomLink BrushID '{value}' is not an index; the link is dropped");
            None
        }
    }
}

/// Key the links of `lights` (all from `.soc` `soc`) to the brushes of `meshes`.
/// A link to no brush of this `.soc` is dropped with a warning.
pub(super) fn resolve(soc: &str, meshes: &[InteriorMesh], lights: &mut [LightInfo]) {
    for light in lights {
        let Some(id) = light.geom_link.as_ref().map(|link| link.brush_id) else { continue };
        let key = brush_key(soc, id as usize);
        if meshes.iter().any(|mesh| mesh.brush_key.as_deref() == Some(key.as_str())) {
            light.geom_link_brush_key = Some(key);
        } else {
            log::warn!("{soc}: light '{}' GeomLink names brush {id}, which is not in this .soc", light.name);
        }
    }
}
