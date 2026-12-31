//! The look of a CHF character for the app's live preview (WOR-1747): the
//! materials as the game draws them (the CHF overrides merged in,
//! [`super::rig_materials::customize_rig`]) and their textures, with the CHF
//! colours applied the way the engine shader applies them
//! ([`super::preview_tint`]).
//!
//! [`PreviewLook::load`] does the slow part once per file: DataCore, the
//! merge and the texture reads. [`super::HeadIdentityContext::build_textured_glb`]
//! then builds each preview frame from it: the rig of the edited face,
//! dressed in the look ([`PreviewLook::dress`]), written with the textures.

use std::collections::HashMap;
use std::sync::Arc;

use starbreaker_datacore::Database;
use starbreaker_p4k::MappedP4k;

use super::customization::{MaterialLookup, customizable_materials, exported_parameters, resolve_chf_materials, with_linked_parameters};
use super::face_controls::ControlSet;
use super::identity_context::HeadAssets;
use super::items::HeadItemMesh;
use super::rig_materials::{Customizer, customize_rig};
use super::shared::CharacterRig;
use super::CharacterError;
use crate::mtl::MtlFile;
use crate::types::MaterialTextures;

/// The mip the preview reads its textures at. The preview GLB crosses the
/// app's IPC on each face edit, so the textures stay small (a 4K head
/// diffuse is 1K at mip 2). A host choice, not game data.
const PREVIEW_MIP: u32 = 2;

/// The name the merged materials' own paths take (only a key here: the
/// preview writes no files).
const PREVIEW_NAME: &str = "preview";

/// The materials and textures of one CHF character, for the preview.
pub struct PreviewLook {
    /// The head's merged material, or `None` when the head keeps its own.
    head: Option<MtlFile>,
    /// Each part's material, by its lower-case `.skin` path.
    parts: HashMap<String, MtlFile>,
    /// The textures of each material, by its lower-case source path.
    textures: HashMap<String, MaterialTextures>,
}

impl PreviewLook {
    /// The look of the CHF `chf_bytes` with the head items `items` (those the
    /// preview draws), on the head rig of `assets`.
    pub(crate) fn load(
        p4k: &MappedP4k,
        db: &Database,
        assets: &HeadAssets,
        chf_bytes: &[u8],
        items: &[HeadItemMesh],
    ) -> Result<Self, CharacterError> {
        let chf = starbreaker_chf::ChfFile::from_chf(chf_bytes)?.parse().map_err(|e| CharacterError::Chf(e.into()))?;
        let mut customization = resolve_chf_materials(&MaterialLookup::load(db)?, &chf.materials);
        let editable = customizable_materials(db);
        let exported = with_linked_parameters(exported_parameters(db), &editable);
        let data = Customizer { editable, exported, ..Default::default() };
        let ports = super::items::port_geometries(db, &chf.itemport);
        let mut rig = assets.rig_state(&chf.dna, true, false, items)?;
        let head_skin = assets.head_skin_path().to_owned();
        customize_rig(p4k, PREVIEW_NAME, &mut rig, &head_skin, items, &ports, &[], &mut customization, &data, &mut ControlSet::default())?;

        // Each material once (parts may share one: a hair and the universal
        // scalp), with the hair lengths of every vertex that draws each of its
        // submaterials, from all the parts that use it.
        let mut materials: Vec<(String, MtlFile, HashMap<usize, Vec<f32>>)> = Vec::new();
        let mut add = |mtl: &MtlFile, mesh: Option<&crate::types::Mesh>| {
            let key = key_of(mtl);
            let at = match materials.iter().position(|(k, ..)| *k == key) {
                Some(at) => at,
                None => {
                    materials.push((key, mtl.clone(), HashMap::new()));
                    materials.len() - 1
                }
            };
            if let Some(mesh) = mesh {
                for (id, lengths) in hair_lengths(mesh) {
                    materials[at].2.entry(id).or_default().extend(lengths);
                }
            }
        };
        let head_mtl = rig.head_materials();
        if let Some(m) = &head_mtl {
            add(m, None);
        }
        for part in &rig.parts {
            if let Some(m) = &part.source.materials {
                add(m, Some(&part.source.mesh));
            }
        }
        let mut shaders = super::preview_tint::ShaderFacts::open(p4k);
        let mut png_cache = crate::pipeline::PngCache::new();
        let mut textures = HashMap::new();
        let mut baked: HashMap<String, MtlFile> = HashMap::new();
        for (key, mut mtl, lengths) in materials {
            // Base colour only: no normal or gloss maps (the preview is a
            // colour check, and each map adds to the payload of each frame).
            // A layered paint then has the mean of its gloss map.
            let mut set = crate::pipeline::load_material_textures(p4k, &mtl, None, PREVIEW_MIP, &mut png_cache, false, false);
            super::preview_tint::apply(p4k, &mut shaders, &mut mtl, &mut set, PREVIEW_MIP, &lengths);
            textures.insert(key.clone(), set);
            baked.insert(key, mtl);
        }
        let head = head_mtl.map(|m| baked[&key_of(&m)].clone());
        let parts = rig
            .parts
            .iter()
            .filter_map(|p| p.source.materials.as_ref().map(|m| (p.source.skin_path.to_lowercase(), baked[&key_of(m)].clone())))
            .collect();
        Ok(PreviewLook { head, parts, textures })
    }

    /// Give `rig`'s head and parts the look's materials.
    pub(crate) fn dress(&self, rig: &mut CharacterRig) {
        if let Some(head) = &self.head {
            let mut source = (*rig.head_source).clone();
            source.materials = Some(head.clone());
            rig.head_source = Arc::new(source);
        }
        for part in &mut rig.parts {
            if let Some(mtl) = self.parts.get(&part.source.skin_path.to_lowercase()) {
                let mut source = (*part.source).clone();
                source.materials = Some(mtl.clone());
                part.source = Arc::new(source);
            }
        }
    }

    /// The textures of `mtl` (a material of this look).
    pub(crate) fn textures(&self, mtl: &MtlFile) -> Option<MaterialTextures> {
        self.textures.get(&key_of(mtl)).cloned()
    }
}

/// The hair length (`HairPBR` `VertexData_HairLength`: the vertex colour's
/// red, at least 0.001) of each vertex of `mesh`, by the submaterial that
/// draws it. A mesh with no vertex colours has none.
fn hair_lengths(mesh: &crate::types::Mesh) -> HashMap<usize, Vec<f32>> {
    let mut out: HashMap<usize, Vec<f32>> = HashMap::new();
    let Some(colors) = &mesh.colors else { return out };
    for sub in &mesh.submeshes {
        let first = sub.first_index as usize;
        let mut vertices: Vec<u32> = mesh.indices.get(first..first + sub.num_indices as usize).unwrap_or_default().to_vec();
        vertices.sort_unstable();
        vertices.dedup();
        let lengths = vertices.iter().filter_map(|&v| colors.get(v as usize)).map(|c| (c[0] as f32 / 255.0).max(0.001));
        out.entry(sub.material_id as usize).or_default().extend(lengths);
    }
    out
}

fn key_of(mtl: &MtlFile) -> String {
    mtl.source_path.clone().unwrap_or_default().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::super::{Gender, HeadIdentityContext, default_wearer_chf, gender_tag, items};
    use super::*;

    /// The glTF JSON of a GLB.
    fn glb_json(glb: &[u8]) -> serde_json::Value {
        let len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        serde_json::from_slice(&glb[20..20 + len]).unwrap()
    }

    /// The default male file's preview: each part textured, the skin, eyes
    /// and hair baked with the file's colours (hair cut by its opacity).
    /// `SB_PREVIEW_GLB=<path>` keeps the GLB. Skipped without `Data.p4k`.
    #[test]
    fn the_default_files_preview_is_textured_in_its_colours() {
        let Some(p4k) = crate::test_p4k::p4k() else { return };
        let dcb = p4k.read_file(r"Data\Game2.dcb").unwrap();
        let db = Database::from_bytes(&dcb).unwrap();
        // `SB_PREVIEW_CHF=<file.chf>` previews that file instead (no asserts
        // on its material names).
        let other = std::env::var("SB_PREVIEW_CHF").ok();
        let chf_bytes = match &other {
            Some(path) => std::fs::read(path).unwrap(),
            None => default_wearer_chf(p4k, Gender::Male).unwrap(),
        };
        let chf = starbreaker_chf::ChfFile::from_chf(&chf_bytes).unwrap().parse().unwrap();
        let tag = gender_tag(chf.dna.gender_hash);
        let items = items::load_head_items(p4k, &items::resolve_head_items(&db, &chf.itemport, tag));
        let mut ctx = HeadIdentityContext::load(p4k, chf.dna.gender_hash).unwrap();
        ctx.bind_part_materials(p4k, &items::default_loadout_parts(p4k, &db, &chf.itemport, tag)).unwrap();
        let look = ctx.preview_look(p4k, &db, &chf_bytes, &items).unwrap();
        let glb = ctx.build_textured_glb(&chf.dna, true, &items, &look).unwrap();
        if let Ok(path) = std::env::var("SB_PREVIEW_GLB") {
            std::fs::write(path, &glb).unwrap();
        }
        if other.is_some() {
            return;
        }
        let json = glb_json(&glb);
        let materials = json["materials"].as_array().unwrap();
        let find = |stem: &str| {
            materials
                .iter()
                .find(|m| m["name"].as_str().is_some_and(|n| n.contains(stem)))
                .unwrap_or_else(|| panic!("no material {stem}: {:?}", materials.iter().map(|m| &m["name"]).collect::<Vec<_>>()))
        };
        let textured = |m: &serde_json::Value| m["pbrMetallicRoughness"]["baseColorTexture"].is_object();
        let head = find("shader_head");
        assert!(textured(head), "{head}");
        assert_eq!(head["pbrMetallicRoughness"]["baseColorFactor"], serde_json::json!([1.0, 1.0, 1.0, 1.0]));
        // The skin's smoothness is `Shininess` times its gloss map times 0.8
        // (`HumanSkin_V2`), not the bare `Shininess` 255: a roughness of 0 is
        // a mirror, and a sun light draws white specks on it (WOR-1754).
        let roughness = head["pbrMetallicRoughness"]["roughnessFactor"].as_f64().unwrap();
        assert!(roughness >= 0.2, "head roughness {roughness}");
        assert!(textured(find("shader_eyeInner")));
        let hair = find("hair_31_m");
        assert!(textured(hair));
        assert_eq!(hair["alphaMode"], "MASK");
        let cap = find("hair_scalp_m");
        assert_eq!(cap["alphaMode"], "BLEND");
    }
}
