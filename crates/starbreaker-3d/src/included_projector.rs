//! Lossless type-16 IncludedObjects projector records and their scene provenance.
//!
//! Decodes the verified 136-byte layout, retaining unclassified bytes. These
//! `SceneProjector` adds the proved projection box, the exported material sidecar
//! and the named inputs the game's composition needs but the record cannot supply.
//! Source refusals retain rejected record/chunk provenance.
use starbreaker_common::ParseError;

/// A rejected source record, or a whole section whose boundaries are unproved.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ProjectorRefusal {
    /// `None` means the entire IncludedObjects chunk is unsupported.
    pub record_offset: Option<usize>,
    pub reason: String,
}

/// A refusal with enough provenance to locate the source without a log file.
#[derive(Debug, Clone, serde::Serialize)]
pub struct SceneProjectorRefusal {
    pub source_soc: String,
    pub source_chunk_id: i32,
    pub refusal: ProjectorRefusal,
}

/// Authored projector data in the `.soc` coordinate basis, without axis conversion.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct IncludedProjector {
    /// Byte offset relative to the IncludedObjects chunk, preserving source order.
    pub record_offset: usize,
    /// Bounds in the original authoring frame; distinct from `position`'s frame.
    pub authoring_bounds: [[f64; 3]; 2],
    /// Unclassified render-node bytes at +52..+64.
    pub unknown_header: [u8; 12],
    /// Authored quaternion in XYZW order. No normalisation is applied.
    pub rotation_xyzw: [f64; 4],
    /// Container-local position, as with IncludedObjects geometry transforms.
    pub position: [f64; 3],
    /// Positive source scalar at +120. It matches a uniform-box half extent in
    /// the two original samples, but that interpretation does not hold corpus-wide.
    /// No projection-depth or receiver-box meaning is inferred.
    pub source_size: f64,
    /// Index into this IncludedObjects chunk's material table.
    pub material_index: u16,
    /// Exact authored material table entry (often extensionless).
    pub material_path: String,
    /// Unclassified bytes at +130..+136. No receiver or ordering meaning is assumed.
    pub unknown_tail: [u8; 6],
}

/// A projector plus the source identity and transform required to interpret it.
#[derive(Debug, Clone, serde::Serialize)]
pub struct SceneProjector {
    pub source_soc: String,
    pub source_chunk_id: i32,
    /// Applied after the authored local transform, before the container transform.
    /// Stored separately to retain the authored f64 fields without a lossy bake.
    pub source_to_container_transform: [[f32; 4]; 4],
    pub authored: IncludedProjector,
    /// The projection cube when the stored bounds prove it (`included_projector_box`).
    pub projection_box: Option<crate::ProjectorBox>,
    /// The exported sidecar of `authored.material_path`; set by the decomposed export.
    pub material_sidecar: Option<String>,
    /// Inputs of the game's composition that this record cannot supply.
    pub refusals: Vec<&'static str>,
}

/// Header/tail bytes stay uninterpreted.
pub const PROJECTOR_UNKNOWN_FIELDS: &str = "projector_unknown_fields";
/// The pass multiplies opacity by a per-instance value that no record field carries.
pub const PROJECTOR_INSTANCE_OPACITY_UNAVAILABLE: &str = "projector_instance_opacity_unavailable";
/// Overlapping projectors blend in submission order; no field is proved to be it.
pub const PROJECTOR_DRAW_ORDER_UNPROVED: &str = "projector_draw_order_unproved";
/// The stored bounds are not the rotated cube of `source_size`.
pub const PROJECTOR_BOX_UNPROVED: &str = "projector_box_unproved";
/// The referenced material file could not be exported.
pub const PROJECTOR_MATERIAL_UNAVAILABLE: &str = "projector_material_unavailable";

impl SceneProjector {
    pub fn new(
        source_soc: String,
        source_chunk_id: i32,
        authored: IncludedProjector,
        projection_box: Option<crate::ProjectorBox>,
    ) -> Self {
        let mut refusals = vec![
            PROJECTOR_UNKNOWN_FIELDS,
            PROJECTOR_INSTANCE_OPACITY_UNAVAILABLE,
            PROJECTOR_DRAW_ORDER_UNPROVED,
        ];
        if projection_box.is_none() {
            refusals.push(PROJECTOR_BOX_UNPROVED);
        }
        Self {
            source_soc,
            source_chunk_id,
            source_to_container_transform: glam::Mat4::IDENTITY.to_cols_array_2d(),
            authored,
            projection_box,
            material_sidecar: None,
            refusals,
        }
    }

    /// Records the exported material sidecar, or refuses composition without one.
    pub fn with_material_sidecar(mut self, sidecar: Option<String>) -> Self {
        if sidecar.is_none() {
            self.refusals.push(PROJECTOR_MATERIAL_UNAVAILABLE);
        }
        self.material_sidecar = sidecar;
        self
    }

    /// The archive path of `authored.material_path`: the table entry often has no extension.
    pub fn material_file(&self) -> String {
        let path = self.authored.material_path.replace('\\', "/");
        if path.to_ascii_lowercase().ends_with(".mtl") { path } else { format!("{path}.mtl") }
    }
}

impl IncludedProjector {
    pub(crate) const BYTE_LEN: usize = 136;

    pub(crate) fn decode(
        bytes: &[u8],
        record_offset: usize,
        materials: &[String],
    ) -> Result<Self, ParseError> {
        if bytes.len() != Self::BYTE_LEN {
            return Err(ParseError::InvalidLayout(
                "type-16 projector must be 136 bytes".into(),
            ));
        }
        let scalar = |offset| super::included_objects::read_f64_at(bytes, offset);
        let mut bounds = [[0.; 3]; 2];
        for (i, value) in bounds.iter_mut().flatten().enumerate() {
            *value = scalar(4 + i * 8)?;
        }
        let mut rotation = [0.; 4];
        for (i, value) in rotation.iter_mut().enumerate() {
            *value = scalar(64 + i * 8)?;
        }
        let mut position = [0.; 3];
        for (i, value) in position.iter_mut().enumerate() {
            *value = scalar(96 + i * 8)?;
        }
        let source_size = scalar(120)?;
        if bounds
            .iter()
            .flatten()
            .chain(rotation.iter())
            .chain(position.iter())
            .chain(std::iter::once(&source_size))
            .any(|v| !v.is_finite())
            || rotation.iter().all(|&v| v == 0.)
            || source_size <= 0.
            || (0..3).any(|axis| bounds[0][axis] > bounds[1][axis])
        {
            return Err(ParseError::InvalidLayout(format!(
                "invalid type-16 projector transform/bounds at {record_offset}"
            )));
        }
        let material_index = super::included_objects::read_u16_at(bytes, 128)?;
        let material_path = materials.get(usize::from(material_index))
            .filter(|path| !path.is_empty())
            .ok_or_else(|| ParseError::InvalidLayout(format!(
                "type-16 projector at {record_offset}: unresolved material index {material_index}"
            )))?.clone();
        Ok(Self {
            record_offset,
            authoring_bounds: bounds,
            unknown_header: bytes[52..64].try_into().expect("fixed projector header"),
            rotation_xyzw: rotation,
            position,
            source_size,
            material_index,
            material_path,
            unknown_tail: bytes[130..136].try_into().expect("fixed projector tail"),
        })
    }
}
