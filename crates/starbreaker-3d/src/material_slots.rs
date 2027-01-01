//! Which material each submesh draws with — the engine's slot rule.
//!
//! A submesh names a material slot (`SubMesh::material_id`) of its `.mtl`.
//! The engine resolves it like CryEngine's `CMatInfo::GetSafeSubMtl`:
//!
//! - a material that is not a multi-material (no `<SubMaterials>`: the
//!   engine sets `MTL_FLAG_MULTI_SUBMTL` from their count) serves every
//!   slot;
//! - a multi-material serves the slots it has; a slot past its
//!   submaterials (a mesh compiled against an older `.mtl`) draws with the
//!   engine's default material (`Materials/material_default.mtl`) — it is
//!   drawn, not dropped.
//!
//! [`resolve_material_slots`] rewrites a mesh's slots to that rule (the
//! default material appended to the set when a slot needs it), so every
//! writer sees only valid slots and draws the same submeshes. A slot it moves
//! changes in `material_id` and `source_material_id` alike: both index the
//! resolved set, and readers prefer the source one.
//! [`cover_slots`] applies the rule to the `.mtl` of a paint: the mesh keeps the
//! slots of the ship's own `.mtl`, so the paint's set grows instead. A slot that
//! is a `MeshDecal` in the ship's own `.mtl` draws nothing without an entry in the
//! paint: the game shows bare hull there (WOR-4249). The equipped paint and the
//! paint list both use it, so an export in a paint and a change to it draw the same.
//! This decal rule is for the hull. A missing slot of an attached part has the default.
//! [`PartMaterials`] gives a mesh merged from several files (the attachments
//! of a `.cdf`) one set, where each part still draws with its own materials, and
//! [`paint_parts`] dresses that set in a paint: only the parts that the paint
//! lists in `MaterialAttachments` wear its `.mtl` ([`MergedParts`]).
//! [`DEFAULT_MATERIAL_PATH`] is the engine default's P4k path.

use std::sync::Arc;

use crate::error::Error;
use crate::mtl::{MaterialSetAuthoredData, MtlFile, ShaderFamily, SubMaterial};
use crate::types::{Mesh, SubMesh};

/// P4k path of the engine's default material.
pub const DEFAULT_MATERIAL_PATH: &str = r"Data\Materials\material_default.mtl";

/// Point every submesh of `mesh` at the material the engine draws it with
/// (see the module docs). `default_material` loads the engine default; it
/// is only called when a slot is past a multi-material's submaterials.
pub fn resolve_material_slots(
    mesh: &mut Mesh,
    materials: &mut MtlFile,
    default_material: impl FnOnce() -> Result<SubMaterial, Error>,
) -> Result<(), Error> {
    if !materials.material_set.sub_materials {
        for submesh in &mut mesh.submeshes {
            set_slot(submesh, 0);
        }
        return Ok(());
    }
    let count = materials.materials.len() as u32;
    if mesh.submeshes.iter().all(|s| s.material_id < count) {
        return Ok(());
    }
    materials.materials.push(default_material()?);
    for submesh in mesh.submeshes.iter_mut().filter(|s| s.material_id >= count) {
        log::debug!(
            "submesh slot {} past the {count} submaterials of {}: engine default material",
            submesh.material_id,
            materials.source_path.as_deref().unwrap_or("<unknown material>"),
        );
        set_slot(submesh, count);
        submesh.material_name = None;
    }
    Ok(())
}

/// Give the material set of a paint a material for every slot of `mesh`, the one
/// that the engine draws it with (see the module docs). The paints of a ship share
/// one mesh, so its slots cannot change as in [`resolve_material_slots`].
/// `own`: the file whose slots the mesh has, without the paint.
/// `default_material` is only called when a slot needs it.
pub(crate) fn cover_slots(
    materials: &mut MtlFile,
    mesh: &Mesh,
    own: Option<&MtlFile>,
    default_material: impl FnOnce() -> Result<SubMaterial, Error>,
) -> Result<(), Error> {
    let slot = |submesh: &SubMesh| submesh.source_material_id.unwrap_or(submesh.material_id);
    let count = mesh.submeshes.iter().map(|submesh| slot(submesh) as usize + 1).max().unwrap_or(0);
    if count <= materials.materials.len() {
        return Ok(());
    }
    if !materials.material_set.sub_materials {
        // Its one material serves every slot. From here on each slot has a copy.
        materials.material_set.sub_materials = true;
        let material = materials.materials[0].clone();
        materials.materials.resize(count, material);
        return Ok(());
    }
    let own = |slot: usize| own.and_then(|own| own.materials.get(slot));
    let missing: Vec<_> = (materials.materials.len()..count).map(|slot| own(slot).and_then(undrawn_decal)).collect();
    let default = if missing.iter().any(Option::is_none) { Some(default_material()?) } else { None };
    materials.materials.extend(missing.into_iter().filter_map(|material| material.or_else(|| default.clone())));
    Ok(())
}

/// What a slot that a paint has no entry for draws, when `own`, the ship's own material there, is a
/// `MeshDecal`: nothing. `None`: the slot has the engine default.
fn undrawn_decal(own: &SubMaterial) -> Option<SubMaterial> {
    (own.shader_family() == ShaderFamily::MeshDecal).then(|| undrawn(own))
}

/// A NoDraw material with the name of `material` and nothing else of it.
fn undrawn(material: &SubMaterial) -> SubMaterial {
    SubMaterial {
        name: material.name.clone(),
        shader: "NoDraw".to_owned(),
        is_nodraw: true,
        diffuse: [1.0; 3],
        opacity: 1.0,
        alpha_test: 0.0,
        string_gen_mask: String::new(),
        specular: [0.0; 3],
        shininess: 0.0,
        emissive: [0.0; 3],
        glow: 0.0,
        surface_type: String::new(),
        diffuse_tex: None,
        normal_tex: None,
        layers: Vec::new(),
        palette_tint: 0,
        texture_slots: Vec::new(),
        public_params: Vec::new(),
        authored_attributes: Vec::new(),
        authored_textures: Vec::new(),
        authored_child_blocks: Vec::new(),
        editable: Default::default(),
        cover: None,
        layers_without_file: Vec::new(),
        decal_alpha: None,
    }
}

fn set_slot(submesh: &mut SubMesh, slot: u32) {
    submesh.material_id = slot;
    submesh.source_material_id = Some(slot);
}

/// Whether the comma-separated `attachments` (`MaterialAttachments`) name the attachment `name`.
pub(crate) fn is_listed(attachments: &str, name: &str) -> bool {
    attachments.split(',').any(|listed| listed.trim().eq_ignore_ascii_case(name))
}

/// Where a part of a merged mesh gets its material from, in each look of its entity.
#[derive(Debug, Clone, Default)]
pub(crate) struct PartLooks {
    /// `AName` of the `.cdf` attachment.
    pub(crate) name: Option<String>,
    /// The first part, with no material of its own: it wears the entity's in every look.
    pub(crate) bare: bool,
    /// Whether each paint of the entity that brings a material file lists the part.
    pub(crate) listed: Vec<bool>,
    /// The part's own set, when it wears the entity's now and a paint does not list it.
    pub(crate) own: Option<Arc<MtlFile>>,
}

/// Parts that wear the same file as each other in every look, so they can share slots.
#[derive(Debug, Clone)]
struct PartGroup {
    looks: PartLooks,
    /// The file they wear now ([`source_key`]).
    source: Option<String>,
}

impl PartGroup {
    fn new(looks: PartLooks, worn: &MtlFile) -> Self {
        Self { looks, source: source_key(worn) }
    }

    fn is_same(&self, other: &Self) -> bool {
        let key = |group: &Self| {
            (group.source.clone(), group.looks.bare, group.looks.own.as_deref().and_then(source_key))
        };
        self.source.is_some() && key(self) == key(other) && self.looks.listed == other.looks.listed
    }
}

/// The parts behind the material set of a merged mesh. [`paint_parts`] reads it.
#[derive(Debug, Clone)]
pub struct MergedParts {
    groups: Vec<PartGroup>,
    /// For each slot of the set: its group, and its slot in the file that the group wears.
    slots: Vec<(usize, u32)>,
    /// The slots of the first part's file. The later ones belong to other parts.
    pub(crate) first_len: usize,
}

/// The one material set of a mesh merged from several parts, each resolved
/// against its own `.mtl` ([`resolve_material_slots`]).
///
/// The first part's set keeps its slots. A material of a later part is added
/// after them, once per `.mtl` and slot, so a slot past the first `.mtl` means
/// the same to every reader as the engine default does. Parts that a paint
/// treats differently do not share a slot, also on one `.mtl` (WOR-4431).
pub(crate) struct PartMaterials {
    pub(crate) materials: MtlFile,
    parts: MergedParts,
}

impl PartMaterials {
    pub(crate) fn new(materials: MtlFile, looks: PartLooks) -> Self {
        let first_len = materials.materials.len();
        let parts = MergedParts {
            groups: vec![PartGroup::new(looks, &materials)],
            slots: (0..first_len as u32).map(|slot| (0, slot)).collect(),
            first_len,
        };
        Self { materials, parts }
    }

    /// Point the submeshes of `mesh`, whose slots index `part`, at the same
    /// materials in the merged set.
    pub(crate) fn add_part(&mut self, mesh: &mut Mesh, part: &MtlFile, looks: PartLooks) {
        let MergedParts { groups, slots, .. } = &mut self.parts;
        // A part without a source path shares slots only with itself.
        let group = PartGroup::new(looks, part);
        let group = groups.iter().position(|other| other.is_same(&group)).unwrap_or_else(|| {
            groups.push(group);
            groups.len() - 1
        });
        for submesh in &mut mesh.submeshes {
            let Some(material) = part.materials.get(submesh.material_id as usize) else {
                continue; // no such slot after `resolve_material_slots`
            };
            let origin = (group, submesh.material_id);
            let slot = slots.iter().position(|slot| *slot == origin).unwrap_or_else(|| {
                slots.push(origin);
                self.materials.materials.push(material.clone());
                slots.len() - 1
            });
            set_slot(submesh, slot as u32);
        }
        // A single material serves every slot; with more than one it cannot.
        if self.added_any() {
            self.materials.material_set.sub_materials = true;
        }
    }

    /// Whether a later part added a material to the first part's set.
    pub(crate) fn added_any(&self) -> bool {
        self.materials.materials.len() > self.parts.first_len
    }

    /// The set, with the parts behind it.
    pub(crate) fn finish(mut self) -> MtlFile {
        self.materials.merged = Some(Arc::new(self.parts));
        self.materials
    }
}

/// The material set of a mesh in a paint that brings the file `paint` for the parts in `attachments`
/// (`MaterialAttachments` of the paint). `worn`: the set of the mesh in the look it was loaded in. The slots
/// of the mesh stay.
///
/// A mesh of one part wears `paint` as it is. In a merged mesh each part that the paint does not list wears
/// the material of its own, as in the loader. A paint with an empty list goes on the parts that wear the
/// file of the first part. A slot that the paint has no entry for follows the rule of [`cover_slots`].
/// `default_material` is only called when a slot needs it.
pub(crate) fn paint_parts(
    worn: &MtlFile,
    paint: MtlFile,
    attachments: &str,
    default_material: impl Fn() -> Result<SubMaterial, Error>,
) -> Result<MtlFile, Error> {
    let Some(parts) = &worn.merged else {
        return Ok(paint);
    };
    let first = &parts.groups[0];
    let wears_paint = |group: &PartGroup| match attachments.trim() {
        "" => group.source == first.source,
        _ => group.looks.bare || group.looks.name.as_deref().is_some_and(|name| is_listed(attachments, name)),
    };
    if parts.groups.iter().all(wears_paint) && parts.slots.iter().enumerate().all(|(slot, (_, own))| slot == *own as usize) {
        return Ok(paint);
    }
    // `None`: the group keeps what it wears.
    let files: Vec<Option<&MtlFile>> =
        parts.groups.iter().map(|group| if wears_paint(group) { Some(&paint) } else { group.looks.own.as_deref() }).collect();
    let materials = parts.slots.iter().zip(&worn.materials).map(|(&(group, slot), worn)| match files[group] {
        None => Ok(worn.clone()),
        Some(file) if !file.material_set.sub_materials => Ok(file.materials[0].clone()),
        Some(file) => {
            let missing = || if wears_paint(&parts.groups[group]) { undrawn_decal(worn) } else { None };
            file.materials.get(slot as usize).cloned().or_else(missing).map_or_else(&default_material, Ok)
        }
    });
    let materials = materials.collect::<Result<_, _>>()?;
    let first = files[0].unwrap_or(worn);
    Ok(MtlFile {
        materials,
        source_path: first.source_path.clone(),
        merged: worn.merged.clone(),
        paint_override: None,
        material_set: MaterialSetAuthoredData { sub_materials: true, ..first.material_set.clone() },
    })
}

fn source_key(materials: &MtlFile) -> Option<String> {
    materials.source_path.as_ref().map(|path| path.to_ascii_lowercase())
}

/// The engine default material from `p4k`, named after its file.
pub(crate) fn load_default_material(p4k: &starbreaker_p4k::MappedP4k) -> Result<SubMaterial, Error> {
    let bytes = p4k
        .read_file(DEFAULT_MATERIAL_PATH)
        .map_err(|_| Error::FileNotFoundInP4k { path: DEFAULT_MATERIAL_PATH.to_owned() })?;
    let mut file = crate::mtl::parse_mtl(&bytes)?;
    let mut material = file.materials.remove(0);
    if material.name.is_empty() {
        material.name = "material_default".to_owned();
    }
    Ok(material)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn material(name: &str) -> SubMaterial {
        SubMaterial {
            editable: Default::default(),
            cover: None,
            layers_without_file: Vec::new(),
            decal_alpha: None,
            name: name.to_owned(),
            shader: "Illum".to_owned(),
            diffuse: [1.0; 3],
            opacity: 1.0,
            alpha_test: 0.0,
            string_gen_mask: String::new(),
            is_nodraw: false,
            specular: [0.04; 3],
            shininess: 128.0,
            emissive: [0.0; 3],
            glow: 0.0,
            surface_type: String::new(),
            diffuse_tex: None,
            normal_tex: None,
            layers: Vec::new(),
            palette_tint: 0,
            texture_slots: Vec::new(),
            public_params: Vec::new(),
            authored_attributes: Vec::new(),
            authored_textures: Vec::new(),
            authored_child_blocks: Vec::new(),
        }
    }

    fn mtl(names: &[&str], sub_materials: bool) -> MtlFile {
        MtlFile {
            materials: names.iter().map(|n| material(n)).collect(),
            source_path: None,
            merged: None,
            paint_override: None,
            material_set: MaterialSetAuthoredData { sub_materials, ..Default::default() },
        }
    }

    fn mesh(slots: &[u32]) -> Mesh {
        let mut mesh = Mesh::empty();
        mesh.submeshes = slots
            .iter()
            .map(|&material_id| SubMesh { zone: None,
                material_name: Some(format!("slot{material_id}")),
                material_id,
                source_material_id: None,
                first_index: 0,
                num_indices: 3,
                first_vertex: 0,
                num_vertices: 3,
                node_parent_index: 0,
            })
            .collect();
        mesh
    }

    fn slots(mesh: &Mesh) -> Vec<u32> {
        mesh.submeshes.iter().map(|s| s.material_id).collect()
    }

    /// A slot past a multi-material's submaterials draws with the engine
    /// default, appended once; valid slots are untouched.
    #[test]
    fn slots_past_a_multi_material_draw_with_the_default() {
        let mut m = mesh(&[0, 1, 2, 5]);
        let mut materials = mtl(&["a", "b"], true);
        resolve_material_slots(&mut m, &mut materials, || Ok(material("material_default"))).unwrap();
        assert_eq!(slots(&m), [0, 1, 2, 2]);
        assert_eq!(materials.materials.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["a", "b", "material_default"]);
        assert_eq!(m.submeshes[0].material_name.as_deref(), Some("slot0"));
    }

    #[test]
    fn valid_slots_need_no_default() {
        let mut m = mesh(&[0, 1]);
        let mut materials = mtl(&["a", "b"], true);
        resolve_material_slots(&mut m, &mut materials, || panic!("not needed")).unwrap();
        assert_eq!(slots(&m), [0, 1]);
        assert_eq!(materials.materials.len(), 2);
    }

    /// A single material (no multi flag) serves every slot.
    #[test]
    fn a_single_material_serves_every_slot() {
        let mut m = mesh(&[0, 3]);
        let mut materials = mtl(&["only"], false);
        resolve_material_slots(&mut m, &mut materials, || panic!("not needed")).unwrap();
        assert_eq!(slots(&m), [0, 0]);
        assert_eq!(materials.materials.len(), 1);
    }

    /// WOR-4194: the slots of the mesh stay, and each one past the `.mtl` of a paint has the default.
    #[test]
    fn a_short_paint_covers_the_slots_of_the_mesh_with_the_default() {
        let names = |materials: &MtlFile| materials.materials.iter().map(|m| m.name.clone()).collect::<Vec<_>>();
        let mut paint = mtl(&["a", "b"], true);
        cover_slots(&mut paint, &mesh(&[4, 0, 2]), None, || Ok(material("material_default"))).unwrap();
        assert_eq!(names(&paint), ["a", "b", "material_default", "material_default", "material_default"]);

        let mut long = mtl(&["a", "b"], true);
        cover_slots(&mut long, &mesh(&[1]), None, || panic!("not needed")).unwrap();
        assert_eq!(names(&long), ["a", "b"]);
    }

    /// WOR-4309: a slot past the `.mtl` of a paint draws nothing when it is a `MeshDecal` in the ship's own
    /// `.mtl`. A solid one, one that the ship hides, and an Illum decal have the default.
    #[test]
    fn a_mesh_decal_that_a_short_paint_does_not_have_draws_nothing() {
        let mut own = mtl(&["a", "panel", "sign", "cover", "relief"], true);
        own.materials[2].shader = "meshdecal".into();
        own.materials[2].string_gen_mask = "%DECAL%STENCIL_MAP".into();
        own.materials[2].diffuse_tex = Some("sign.tif".into());
        own.materials[3].shader = "NoDraw".into();
        own.materials[3].is_nodraw = true;
        own.materials[4].string_gen_mask = "%DECAL".into();

        let mut paint = mtl(&["a"], true);
        cover_slots(&mut paint, &mesh(&[0, 1, 2, 3, 4]), Some(&own), || Ok(material("material_default"))).unwrap();
        let drawn: Vec<_> = paint.materials.iter().map(|m| (&*m.name, m.should_hide())).collect();
        let default = ("material_default", false);
        assert_eq!(drawn, [("a", false), default, ("sign", true), default, default]);
        let sign = &paint.materials[2];
        assert_eq!((&*sign.shader, sign.is_decal(), &sign.diffuse_tex), ("NoDraw", false, &None));

        let mut only_the_decal = mtl(&["a", "panel"], true);
        cover_slots(&mut only_the_decal, &mesh(&[2]), Some(&own), || panic!("not needed")).unwrap();
        assert!(only_the_decal.materials[2].should_hide());
    }

    /// WOR-4431: a part of a merged mesh that wears a short paint follows the same rule. The part that the paint
    /// does not list keeps its decal.
    #[test]
    fn a_mesh_decal_of_a_merged_part_that_a_short_paint_does_not_have_draws_nothing() {
        let with_decal = |path: &str, names: &[&str]| {
            let mut file = sourced(path, names);
            file.materials[1].shader = "MeshDecal".into();
            file
        };
        let looks = |name: &str, listed| PartLooks { name: Some(name.into()), listed: vec![listed], ..Default::default() };
        let mut parts = PartMaterials::new(with_decal("cage.mtl", &["c0", "c1"]), looks("cage", false));
        parts.add_part(&mut mesh(&[0, 1, 2]), &with_decal("trunk.mtl", &["t0", "t1", "t2"]), looks("trunk", true));
        let paint = paint_parts(&parts.finish(), sourced("paint.mtl", &["p0"]), "trunk", || Ok(material("material_default")));
        let drawn: Vec<_> = paint.unwrap().materials.iter().map(|m| (m.name.clone(), m.should_hide())).collect();
        let expected = [("c0", false), ("c1", false), ("p0", false), ("t1", true), ("material_default", false)];
        assert_eq!(drawn, expected.map(|(name, hidden)| (name.to_string(), hidden)));
    }

    #[test]
    fn a_paint_of_one_material_covers_every_slot_with_it() {
        let mut paint = mtl(&["only"], false);
        cover_slots(&mut paint, &mesh(&[0, 2]), None, || panic!("not needed")).unwrap();
        assert_eq!(paint.materials.iter().map(|m| &*m.name).collect::<Vec<_>>(), ["only"; 3]);
    }

    fn sourced(path: &str, names: &[&str]) -> MtlFile {
        MtlFile { source_path: Some(path.to_owned()), ..mtl(names, true) }
    }

    /// Material name each submesh draws with.
    fn drawn<'a>(mesh: &Mesh, materials: &'a MtlFile) -> Vec<&'a str> {
        mesh.submeshes.iter().map(|s| {
            assert_eq!(s.source_material_id, Some(s.material_id));
            materials.materials[s.material_id as usize].name.as_str()
        }).collect()
    }

    /// WOR-3105: a merged `.cdf` part keeps its own `.mtl`'s materials, for a
    /// slot past the first part's set (its faces were dropped) and for one
    /// that also exists there (it drew with the wrong material).
    #[test]
    fn each_merged_part_draws_with_its_own_materials() {
        let nozzle = sourced("nozzle.mtl", &["n0", "n1", "n2"]);
        let hull = sourced("hull.mtl", &["h0", "h1", "h2", "h3", "h4"]);
        let mut parts = PartMaterials::new(nozzle.clone(), PartLooks::default());

        let mut housing = mesh(&[4, 1]);
        parts.add_part(&mut housing, &hull, PartLooks::default());
        assert_eq!(drawn(&housing, &parts.materials), ["h4", "h1"]);

        // The same `.mtl` again adds nothing for a slot it already has.
        let mut second = mesh(&[1, 0]);
        parts.add_part(&mut second, &sourced("HULL.mtl", &["h0", "h1", "h2", "h3", "h4"]), PartLooks::default());
        assert_eq!(drawn(&second, &parts.materials), ["h1", "h0"]);
        assert_eq!(parts.materials.materials.len(), 6);

        // A part of the first `.mtl` keeps its slots.
        let mut same = mesh(&[2]);
        parts.add_part(&mut same, &nozzle, PartLooks::default());
        assert_eq!(slots(&same), [2]);
        assert_eq!(parts.materials.source_path.as_deref(), Some("nozzle.mtl"));

        // No face is dropped by the decomposed export's material view.
        let mut merged = mesh(&[0]);
        for part in [housing, second, same] {
            merged.submeshes.extend(part.submeshes);
        }
        let view = crate::decomposed::build_decomposed_material_view(
            &merged, Some(&parts.materials), None, false, false, &Default::default(),
        );
        let names: Vec<_> = view.mesh.submeshes.iter().filter_map(|s| s.material_name.as_deref()).collect();
        assert_eq!(names, ["n0", "h4", "h1", "h1", "h0", "n2"]);
    }

    /// A single material serves every slot, until a second part adds its own.
    #[test]
    fn a_single_material_first_part_does_not_serve_the_other_parts() {
        let mut parts = PartMaterials::new(mtl(&["only"], false), PartLooks::default());
        let mut extra = mesh(&[1]);
        parts.add_part(&mut extra, &mtl(&["a", "b"], true), PartLooks::default());
        assert!(parts.added_any());
        resolve_material_slots(&mut extra, &mut parts.materials, || panic!("not needed")).unwrap();
        assert_eq!(drawn(&extra, &parts.materials), ["b"]);
    }
}
