//! Submaterial IDs that some paint of an entity draws (`PaintDrawnIds`).
//!
//! The engine keeps every face of a mesh with its submaterial ID; the `.mtl`
//! bound at run time decides what is drawn, and NoDraw is a property of that
//! material, not of the face. A paint (SubGeometry variant) binds its own
//! `.mtl` to the entity's geometry, so an ID the default `.mtl` hides can be
//! drawn by a paint. The shared mesh and every sidecar of the family (the
//! default `.mtl` and each paint `.mtl`) must keep such IDs, hidden IDs marked
//! NoDraw in the sidecar of a member that does not draw them.

use std::collections::BTreeSet;

use crate::mtl::{MtlFile, PaintVariant};

static NO_IDS: BTreeSet<u32> = BTreeSet::new();

/// The `.mtl` family of one entity (the default material and its paints) and
/// the submaterial IDs any member of it draws.
#[derive(Debug, Clone, Default)]
pub(crate) struct PaintDrawnIds {
    /// Normalised source paths of the family members.
    family: BTreeSet<String>,
    /// IDs drawn (not hidden) by at least one member.
    drawn: BTreeSet<u32>,
}

impl PaintDrawnIds {
    /// The family of `root` and the `.mtl` of each paint variant. Empty when
    /// the entity has no paint with its own material file.
    pub(crate) fn new(root: Option<&MtlFile>, paints: &[PaintVariant]) -> Self {
        let members: Vec<&MtlFile> = paints.iter().filter_map(|paint| paint.materials.as_ref()).collect();
        if members.is_empty() {
            return Self::default();
        }
        let mut ids = Self::default();
        for member in root.into_iter().chain(members) {
            if let Some(path) = member.source_path.as_deref() {
                ids.family.insert(normalise(path));
            }
            for (index, material) in member.materials.iter().enumerate() {
                if !material.should_hide() {
                    ids.drawn.insert(index as u32);
                }
            }
        }
        ids
    }

    /// The IDs to keep for a mesh or sidecar bound to `materials`: the family's
    /// drawn IDs when `materials` is a member, else none.
    pub(crate) fn for_materials(&self, materials: Option<&MtlFile>) -> &BTreeSet<u32> {
        let member = materials
            .and_then(|materials| materials.source_path.as_deref())
            .is_some_and(|path| self.family.contains(&normalise(path)));
        if member { &self.drawn } else { &NO_IDS }
    }
}

/// Whether submaterial `index` of `materials` is left out of the export: its
/// material hides it and no member of its paint family draws it.
pub(crate) fn hidden(materials: &MtlFile, index: usize, keep: &BTreeSet<u32>) -> bool {
    materials.materials[index].should_hide() && !keep.contains(&(index as u32))
}

/// A material source path as a key: lower case, `/`, without `Data/`.
pub(crate) fn normalise(path: &str) -> String {
    let path = path.replace('\\', "/").to_ascii_lowercase();
    path.strip_prefix("data/").map(str::to_string).unwrap_or(path)
}
