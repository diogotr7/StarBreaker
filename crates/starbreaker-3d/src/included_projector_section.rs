//! Walks IncludedObjects sections with versioned record framing for projectors.
//!
//! Geometry retains its legacy recovery scan. This independent walk never
//! decodes a projector after resynchronisation through an unknown payload.
use crate::{IncludedProjector, ProjectorRefusal};

pub(super) fn decode(
    data: &[u8],
    start: usize,
    serialization_version: u32,
    materials: &[String],
) -> (Vec<IncludedProjector>, Vec<ProjectorRefusal>) {
    let mut projectors = Vec::new();
    let mut refusals = Vec::new();
    // The internal render-node serialization version precedes the section's
    // float AABB. It is not the CrCh chunk-table version (which stays at 1).
    // These geometry strides are checked across LIVE by projector_corpus.
    let geometry_size = match serialization_version {
        8..=11 => 176,
        12 => 184,
        13 => 192,
        14 => 200,
        15 => 208,
        other => {
            refusals.push(ProjectorRefusal {
                record_offset: None,
                reason: format!("projector_serialization_version_unsupported: {other}"),
            });
            return (projectors, refusals);
        }
    };
    let mut off = start;
    while off < data.len() {
        let Some(tag) = data.get(off..off + 4) else {
            refuse_section(
                &mut projectors,
                &mut refusals,
                off,
                "truncated record tag".into(),
            );
            break;
        };
        let tag = u32::from_le_bytes(tag.try_into().expect("four-byte tag"));
        let size = match tag {
            0 => 4,
            1 => geometry_size,
            7 => 152,
            16 => IncludedProjector::BYTE_LEN,
            other => {
                refuse_section(
                    &mut projectors,
                    &mut refusals,
                    off,
                    format!("unsupported record type {other:#x}"),
                );
                break;
            }
        };
        let Some(record) = data.get(off..off + size) else {
            refuse_section(
                &mut projectors,
                &mut refusals,
                off,
                format!("truncated type-{tag} record"),
            );
            break;
        };
        if tag == 16 {
            match IncludedProjector::decode(record, off, materials) {
                Ok(projector) => projectors.push(projector),
                Err(error) => refusals.push(ProjectorRefusal {
                    record_offset: Some(off),
                    reason: format!("projector_record_invalid: {error}"),
                }),
            }
        }
        off += size;
    }
    (projectors, refusals)
}

/// Refuse the whole section at `off`: every projector read so far is
/// dropped, and one `projector_section_boundary_unknown` refusal is added.
/// The section refusal supersedes the record refusals before it: they stay
/// in `refusals`, but no record of the section is exported either way.
fn refuse_section(
    projectors: &mut Vec<IncludedProjector>,
    refusals: &mut Vec<ProjectorRefusal>,
    off: usize,
    detail: String,
) {
    // A framing error can be caused by the preceding record's layout. Refuse
    // this whole section, including earlier records, rather than guessing.
    projectors.clear();
    refusals.push(ProjectorRefusal {
        record_offset: Some(off),
        reason: format!("projector_section_boundary_unknown: {detail}"),
    });
}
