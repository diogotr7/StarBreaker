//! The names of what depends on the cover of a material ([`SubMaterial::cover`]): [`suffix`] and [`sidecar_path`].
//!
//! A source material has one sidecar. With a cover it has another one for each cover, since the cover has textures of its
//! own. The mesh stays the same.

use sha2::{Digest, Sha256};

use crate::mtl::{MtlFile, SubMaterial};

/// Hex digits that tell two covers apart.
const DIGITS: usize = 8;

/// The part of a name for this cover: its textures, which are all that a material takes from it. Empty with no cover.
pub(crate) fn suffix(cover: Option<&SubMaterial>) -> String {
    let Some(cover) = cover else { return String::new() };
    let textures: Vec<_> = cover.texture_slots.iter().map(|texture| [&texture.slot, &texture.path].map(|text| text.to_ascii_lowercase())).collect();
    let digest = Sha256::digest(serde_json::to_vec(&textures).expect("a list of strings"));
    format!("_cover_{}", crate::export_stamp::hex(&digest[..DIGITS / 2]))
}

/// The path of the sidecar of `materials`, where `path` is the one with no cover.
pub(super) fn sidecar_path(path: String, materials: &MtlFile) -> String {
    let suffix = suffix(materials.materials.iter().find_map(|material| material.cover.as_deref()));
    if suffix.is_empty() {
        return path;
    }
    let (stem, mip) = path.rsplit_once("_TEX").expect("the name of a sidecar has a mip suffix");
    format!("{stem}{suffix}_TEX{mip}")
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn materials(xml: &str) -> MtlFile {
        crate::mtl::parse_mtl(&crate::test_xml::encode(xml)).unwrap()
    }

    fn cover(image: &str) -> Arc<SubMaterial> {
        let xml = format!(r#"<Material Shader="Layer"><Textures><Texture Map="TexSlot1" File="{image}"/></Textures></Material>"#);
        Arc::new(materials(&xml).materials.remove(0))
    }

    #[test]
    fn a_sidecar_has_a_name_for_each_cover() {
        let mut rock = materials(r#"<Material><SubMaterials><Material Name="proxy" Shader="NoDraw"/><Material Name="rock" Shader="Organic"/></SubMaterials></Material>"#);
        let plain = "Data/objects/rock_TEX0.materials.json";
        let mut name = |cover: Option<Arc<SubMaterial>>| {
            rock.materials[1].cover = cover;
            sidecar_path(plain.to_owned(), &rock)
        };
        assert_eq!(name(None), plain);
        let sand = name(Some(cover("sand.dds")));
        assert!(sand.starts_with("Data/objects/rock_cover_") && sand.ends_with("_TEX0.materials.json"), "{sand}");
        assert_eq!(sand.len(), plain.len() + "_cover_".len() + DIGITS);
        assert_eq!(name(Some(cover("Sand.dds"))), sand);
        assert_ne!(name(Some(cover("snow.dds"))), sand);
    }
}
