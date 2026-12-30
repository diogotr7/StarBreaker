//! Submaterial IDs that some paint of an entity draws (`PaintDrawnIds`).
//!
//! The engine keeps every face of a mesh with its submaterial ID; the `.mtl`
//! bound at run time decides what is drawn, and NoDraw is a property of that
//! material, not of the face. A paint (SubGeometry variant) binds its own
//! `.mtl` to the entity's geometry, so an ID the default `.mtl` hides can be
//! drawn by a paint. A paint can do the same to an attached part. The shared mesh and every sidecar of the family (the
//! default `.mtl` and each paint `.mtl`) must keep such IDs, hidden IDs marked
//! NoDraw in the sidecar of a member that does not draw them.

use std::collections::{BTreeMap, BTreeSet};

use crate::decomposed::DecomposedInput;
use crate::mtl::{MtlFile, PaintVariant};

static NO_IDS: BTreeSet<u32> = BTreeSet::new();

/// The `.mtl` files that the paints of a ship bind to one mesh.
#[derive(Debug, Clone, Default)]
struct Family {
    /// Normalised source paths of the members.
    paths: BTreeSet<String>,
    /// IDs drawn (not hidden) by at least one member.
    drawn: BTreeSet<u32>,
}

/// The `.mtl` families of a ship: that of the hull (its material and those of its
/// paints) and that of each attached part a paint changes. Families that share a file
/// are one, because a file has one sidecar.
#[derive(Debug, Clone, Default)]
pub(crate) struct PaintDrawnIds {
    families: Vec<Family>,
}

impl PaintDrawnIds {
    pub(crate) fn of_input(input: &DecomposedInput) -> Self {
        let parts: Vec<_> = input.children.iter().map(|child| child.materials.as_ref()).collect();
        Self::new(input.root_materials.as_ref(), &parts, &input.paint_variants)
    }

    /// `root` and `parts`: the material file of the hull and of each child of the scene.
    /// Empty when no paint brings another file.
    pub(crate) fn new(root: Option<&MtlFile>, parts: &[Option<&MtlFile>], paints: &[PaintVariant]) -> Self {
        let mut ids = Self::default();
        ids.add(root, paints.iter().filter_map(|paint| paint.materials.as_ref()));
        let mut painted: BTreeMap<usize, Vec<&MtlFile>> = BTreeMap::new();
        for part in paints.iter().flat_map(|paint| &paint.parts) {
            painted.entry(part.child).or_default().extend(part.materials.as_ref());
        }
        for (child, files) in painted {
            ids.add(parts.get(child).copied().flatten(), files.into_iter());
        }
        ids
    }

    /// Add the family of a mesh: the file it wears in the scene and those of the paints.
    fn add<'m>(&mut self, scene: Option<&'m MtlFile>, paints: impl Iterator<Item = &'m MtlFile>) {
        let mut paints = paints.peekable();
        if paints.peek().is_none() {
            return;
        }
        let mut family = Family::default();
        for member in scene.into_iter().chain(paints) {
            family.paths.extend(member.source_path.as_deref().map(normalise));
            let drawn = member.materials.iter().enumerate().filter(|(_, material)| !material.should_hide());
            family.drawn.extend(drawn.map(|(index, _)| index as u32));
        }
        self.families.retain(|other| {
            let shared = !other.paths.is_disjoint(&family.paths);
            if shared {
                family.paths.extend(other.paths.iter().cloned());
                family.drawn.extend(&other.drawn);
            }
            !shared
        });
        self.families.push(family);
    }

    /// The IDs to keep for a mesh or sidecar bound to `materials`: the drawn IDs of the
    /// family it is a member of, else none.
    pub(crate) fn for_materials(&self, materials: Option<&MtlFile>) -> &BTreeSet<u32> {
        materials
            .and_then(|materials| materials.source_path.as_deref())
            .map(normalise)
            .and_then(|path| self.families.iter().find(|family| family.paths.contains(&path)))
            .map_or(&NO_IDS, |family| &family.drawn)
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
