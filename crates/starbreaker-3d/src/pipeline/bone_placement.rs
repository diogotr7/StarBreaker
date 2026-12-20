//! Default-pose placement of a CDF `CA_BONE` attachment on its bone.
//!
//! A `.cdf` `<Attachment>` may author its default transform in model space
//! (`Rotation`, `Position`) and/or in its bone's frame (`RelRotation`,
//! `RelPosition`). [`BonePlacement::from_attributes`] reads them;
//! [`BonePlacement::world`] gives the attachment's model-space transform on
//! the bone's default world transform. Used by
//! `entity_export::load_geometry_parts` when it merges `CA_BONE` parts.
//!
//! Key type: [`BonePlacement`].

use crate::error::Error;

/// A CDF `CA_BONE` attachment's default-pose placement, as authored:
/// `Rotation`/`Position` in model space, `RelRotation`/`RelPosition` in the
/// bone's frame. Each is `None` when the attachment omits it.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct BonePlacement {
    pub(crate) rotation: Option<glam::Quat>,
    pub(crate) position: Option<glam::Vec3>,
    pub(crate) rel_rotation: Option<glam::Quat>,
    pub(crate) rel_position: Option<glam::Vec3>,
}

impl BonePlacement {
    /// The attachment's model-space default transform on a bone whose
    /// default world transform is `bone_world`. As the engine derives the
    /// bone-relative transform from the model-space one (relative =
    /// bone⁻¹ × absolute) unless the relative one is authored, each component
    /// is the authored relative one under the bone, else the authored
    /// model-space one, else the bone's own (an attachment with neither
    /// follows the bone exactly).
    pub(crate) fn world(&self, bone_world: glam::Mat4) -> glam::Mat4 {
        let (_, bone_rotation, bone_position) = bone_world.to_scale_rotation_translation();
        let rotation = self
            .rel_rotation
            .map(|r| bone_rotation * r)
            .or(self.rotation)
            .unwrap_or(bone_rotation);
        let position = self
            .rel_position
            .map(|p| bone_position + bone_rotation * p)
            .or(self.position)
            .unwrap_or(bone_position);
        glam::Mat4::from_rotation_translation(rotation.normalize(), position)
    }

    /// Read the four placement attributes of a CDF `<Attachment>`
    /// (quaternions `w,x,y,z`). A malformed value is an error naming
    /// `geometry_path`.
    pub(crate) fn from_attributes(
        attrs: &std::collections::HashMap<&str, &str>,
        geometry_path: &str,
    ) -> Result<Self, Error> {
        let floats = |key: &str, n: usize| -> Result<Option<Vec<f32>>, Error> {
            let Some(text) = attrs.get(key) else { return Ok(None) };
            let values: Result<Vec<f32>, _> = text.split(',').map(|v| v.trim().parse::<f32>()).collect();
            match values {
                Ok(values) if values.len() == n => Ok(Some(values)),
                _ => Err(Error::Other(format!(
                    "CDF {geometry_path}: attachment {key}=\"{text}\" is not {n} numbers"
                ))),
            }
        };
        let quat = |key| floats(key, 4).map(|v| v.map(|q| glam::Quat::from_xyzw(q[1], q[2], q[3], q[0])));
        let vec3 = |key| floats(key, 3).map(|v| v.map(|p| glam::Vec3::new(p[0], p[1], p[2])));
        Ok(Self {
            rotation: quat("Rotation")?,
            position: vec3("Position")?,
            rel_rotation: quat("RelRotation")?,
            rel_position: vec3("RelPosition")?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_malformed_placement_attribute_is_an_error() {
        let attrs = std::collections::HashMap::from([("RelPosition", "0,1")]);
        let err = BonePlacement::from_attributes(&attrs, "x.cdf").unwrap_err();
        assert!(err.to_string().contains("RelPosition"), "{err}");
    }
}
