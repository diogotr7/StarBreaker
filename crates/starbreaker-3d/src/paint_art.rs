//! The palette pictures a ship's own materials can draw (`PaletteArt`).
//!
//! A name or emblem card (`TexSlot7` = `$TintPaletteDecal`) takes its picture
//! from the palette of the object, so each paint of a ship can put another one
//! on the same mesh. The decal host split must know where no palette of the ship
//! has paint on the card (WOR-3692). The pictures are known for the materials of
//! the ship itself (its `.mtl` and those of its paints); a part with another
//! `.mtl` is shared with ships this export does not know, so its card stays
//! paint everywhere.
//!
//! Two ships that share a mesh can have other paints, so the pictures are also a
//! part of the mesh asset's name (`decomposed::native_layout`).

use std::collections::BTreeSet;

use crate::decomposed::{DecomposedInput, NO_PALETTE_RECORD};
use crate::mtl::{MtlFile, PaintVariant, TintPalette};
use crate::paint_drawn::normalise;
use crate::pipeline::blend_assembly::decal_paint::is_palette_stencil;
use crate::shader_graph::relief_decal::is_relief_multiply;

/// The pictures of all palettes a ship's own materials can be drawn with.
#[derive(Debug, Clone, Default)]
pub(crate) struct PaletteArt {
    /// Normalised source paths of the ship's `.mtl` and those of its paints.
    family: BTreeSet<String>,
    /// Lower-case texture paths; empty when no palette has a picture.
    pictures: BTreeSet<String>,
}

impl PaletteArt {
    /// The pictures for the entity of `input`; `resolve` reads a palette record by path.
    pub(crate) fn of_input(input: &DecomposedInput, resolve: impl Fn(&str) -> Option<TintPalette>) -> Self {
        Self::new(
            input.root_materials.as_ref(),
            &input.paint_variants,
            input.root_palette.iter().chain(&input.available_palettes),
            input.children.iter().map(|child| (child.materials.as_ref(), child.palette.as_ref())),
            resolve,
        )
    }

    /// `ship`: the palettes of the entity. `parts`: the material file and own
    /// palette of each part; it counts when the part draws a file of the ship.
    fn new<'a>(
        root: Option<&MtlFile>,
        paints: &[PaintVariant],
        ship: impl Iterator<Item = &'a TintPalette>,
        parts: impl Iterator<Item = (Option<&'a MtlFile>, Option<&'a TintPalette>)>,
        resolve: impl Fn(&str) -> Option<TintPalette>,
    ) -> Self {
        let files = root.into_iter().chain(paints.iter().filter_map(|paint| paint.materials.as_ref())).collect::<Vec<_>>();
        let mut art = Self {
            family: files.iter().filter_map(|file| file.source_path.as_deref()).map(normalise).collect(),
            pictures: BTreeSet::new(),
        };
        let picture = |palette: &TintPalette| {
            let path = palette.decal_texture.as_deref()?.trim().to_ascii_lowercase();
            (!path.is_empty()).then_some(path)
        };
        let mut pictures = ship.filter_map(picture).collect::<BTreeSet<_>>();
        pictures.extend(paints.iter().filter_map(|paint| paint.palette.as_ref()).filter_map(picture));
        for (materials, palette) in parts {
            pictures.extend(palette.filter(|_| art.is_member(materials)).and_then(picture));
        }
        // What a part without a palette draws: the default of its material, or of the game.
        let defaults = files.iter().filter_map(|file| file.material_set.default_palette_path());
        pictures.extend(defaults.chain([NO_PALETTE_RECORD]).filter_map(|path| picture(&resolve(path)?)));
        art.pictures = pictures;
        art
    }

    fn is_member(&self, materials: Option<&MtlFile>) -> bool {
        materials
            .and_then(|materials| materials.source_path.as_deref())
            .is_some_and(|path| self.family.contains(&normalise(path)))
    }

    /// The pictures that can lie under a relief decal of a mesh bound to
    /// `materials`. `None` when they are not known or the split does not need them.
    pub(crate) fn for_materials(&self, materials: Option<&MtlFile>) -> Option<&BTreeSet<String>> {
        let needs = |file: &MtlFile| {
            file.materials.iter().any(is_palette_stencil) && file.materials.iter().any(is_relief_multiply)
        };
        (self.is_member(materials) && materials.is_some_and(needs)).then_some(&self.pictures)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CARD: &str = r#"<Material Name="card" Shader="MeshDecal" StringGenMask="%STENCIL_MAP"><Textures><Texture Map="TexSlot7" File="$TintPaletteDecal"/></Textures></Material>"#;
    const RELIEF: &str = r#"<Material Name="relief" Shader="MeshDecal" StringGenMask="%PARALLAX_OCCLUSION_MAPPING"/>"#;

    fn file(path: &str, materials: &str) -> MtlFile {
        let xml = format!("<Material><SubMaterials>{materials}</SubMaterials></Material>");
        let mut file = crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).unwrap();
        file.source_path = Some(path.into());
        file
    }

    fn palette(picture: &str) -> TintPalette {
        TintPalette { decal_texture: Some(picture.into()), ..Default::default() }
    }

    #[test]
    fn the_pictures_are_those_of_every_palette_the_ships_material_can_have() {
        let ship = file("Data/ships/a.mtl", &format!("{CARD}{RELIEF}"));
        let other = file("Data/ships/turret.mtl", &format!("{CARD}{RELIEF}"));
        let paint = PaintVariant {
            subgeometry_tag: "Paint_A".into(),
            palette_id: None,
            palette: Some(palette("Paint.tif")),
            display_name: None,
            material_path: None,
            materials: None,
            parts: Vec::new(),
            is_equipped: false,
        };
        let (own, part, foreign) = (palette(""), palette("part.tif"), palette("foreign.tif"));
        let parts = [(Some(&ship), Some(&part)), (Some(&other), Some(&foreign)), (Some(&ship), None)];
        let art = PaletteArt::new(Some(&ship), &[paint], [&own].into_iter(), parts.into_iter(), |name| {
            (name == NO_PALETTE_RECORD).then(|| palette("none.tif"))
        });
        let pictures = art.for_materials(Some(&ship)).unwrap();
        assert_eq!(pictures.iter().map(String::as_str).collect::<Vec<_>>(), ["none.tif", "paint.tif", "part.tif"]);
        assert!(art.for_materials(Some(&other)).is_none(), "a part with its own material");
        assert!(art.for_materials(None).is_none());
        for materials in [CARD, RELIEF] {
            assert!(art.for_materials(Some(&file("Data/ships/a.mtl", materials))).is_none(), "nothing to hide, or nothing hides it");
        }
    }
}
