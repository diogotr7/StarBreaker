//! The texture that the engine binds to an empty material texture slot
//! ([`slot_default`], [`SLOT_DEFAULTS`], [`declaration_default`]).
//!
//! A texture declaration of the shader names its engine slot
//! (`Texture = $Opacity`; `starbreaker_shadercache::defaults::texture_sources`).
//! When the material has no file in that slot, the renderer binds the
//! slot's default texture. The game data does not hold that rule; the
//! engine code does. This table is the public CryEngine rule, from the
//! Lumberyard source (`aws/lumberyard`, commit
//! `413ecaf24d7a534801cac64f50272fe3191d278f`, under
//! `dev/Code/CryEngine/RenderDll/`):
//!
//! - `Common/Shaders/ShaderTemplate.cpp`, `CShaderMan::mfCheckTextureSlotName`:
//!   the slot name to the slot (`$Opacity` → `EFTT_OPACITY`), case-insensitive.
//! - `Common/Textures/TextureManager.cpp`, `LoadMaterialTexturesSemantics`:
//!   the `def` texture of each slot. `LoadDefaultTextures` gives the file of
//!   each default texture (`White` → `EngineAssets/Textures/White.dds`).
//! - `XRenderD3D9/D3DHWShader.cpp`, `mfSetTextures` and `mfSetSamplers`: a
//!   slot with no texture resource gets `TextureHelpers::LookupTexDefault`,
//!   which is that `def` texture.
//!
//! The files are under `Engine/` in `Data.p4k`. Their texels and size come
//! from the file, not from this table. A slot that only Star Engine has
//! (`$TexSlot6`, `$Custom5`) has no entry: the public rule does not cover
//! it. `$BlendDetail` (Illum `DetailMap2Texture`) is one: it is declared
//! `TexUsage = Detail`, so the switch below gives it `GreyAlpha`, whose alpha
//! reads as no detail through `GetDetailMap` (`tex * 2 - 1`). Decision
//! WOR-1290 replaced its WOR-1191 entry here (the `$Detail` default, `Gray`).
//!
//! A slot with no entry takes its default by the declaration's use
//! ([`declaration_default`]), not by the slot name, because `$TexSlotN`
//! means other things in other shaders.
//!
//! Star Engine's own rule (WOR-1240, from the LIVE game executable
//! `Bin64/StarCitizen.exe` of 2026-11-25): its slot table (`EFTT_SLOT7` ↔
//! `TexSlot7`, `EFTT_CUSTOM_5` ↔ `Custom5`) holds names only, no default
//! texture. The one default-texture rule is a switch on the declaration's
//! `TexUsage`, which [`USAGE_DEFAULTS`] holds whole (WOR-1287). The shader
//! parser `CShaderManBin` reads the name to a number: `Albedo` 1, `Normal` 2,
//! `Height` 3, `Blend` 4, `Specular` 5, `Gloss` 6, `Mask` 7, `Stencil` 8,
//! `EdgeWear` 9, `Iridescence` 10, `Detail` 11, `Overlay` 12, `HAL` 13, `Env`
//! 14, `3D` 15, `Other` 16; a name it does not know leaves the number at its
//! start value 0. The switch returns a system texture that
//! `CTexture::CreateSystemTextures` loads: `Normal` `White_ddn`, `Height`
//! `flatHeight_displ`, `Blend` `Grey`, `Stencil` `BlackAlpha`, `EdgeWear`
//! `Stencil/EdgeWear_mask`, `Iridescence` `thinfilm`, `Detail` `GreyAlpha`,
//! `Overlay` `Grey_SRGB`, `HAL` `hal`, `Env` `gray_cm`, `3D` `white_3D`; each
//! other number (0, `Albedo`, `Specular`, `Gloss`, `Mask`, `Other`) takes the
//! default case, `$White`, which is filled from `White.dds`
//! ([`USAGE_FALL_THROUGH`]). `Height` is decision WOR-1242 (it replaces the
//! `$Height` default `White` of WOR-1216 for these slots); the named slots
//! `$Height` and `$BumpHeight` keep their [`SLOT_DEFAULTS`] entry. A
//! declaration with no `TexUsage` (use 0) takes the default case too
//! ([`NO_USAGE_DEFAULT`], decision WOR-1239).

/// The default texture of one engine slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotDefault {
    /// The slot name in a texture declaration, without the `$`.
    pub slot: &'static str,
    /// The file of the default texture, from the root of `Data.p4k`.
    pub file: &'static str,
    /// The slot (`EFTT_*`) and default texture of the source.
    pub source: &'static str,
}

const WHITE: &str = "Engine/EngineAssets/Textures/White.dds";
const GREY: &str = "Engine/EngineAssets/Textures/Grey.dds";
const FLAT_BUMP: &str = "Engine/EngineAssets/Textures/White_ddn.dds";
/// `NoTexture` of a release build. Also the substitute for failed 2-D
/// HardSurface layer textures (WOR-2840).
pub const NO_TEXTURE: &str = "Engine/EngineAssets/TextureMsg/ReplaceMeRelease.dds";

/// Each slot name of `mfCheckTextureSlotName`, with the `def` texture of
/// its slot.
pub const SLOT_DEFAULTS: &[SlotDefault] = &[
    SlotDefault { slot: "Diffuse", file: NO_TEXTURE, source: "EFTT_DIFFUSE, NoTexture" },
    SlotDefault { slot: "Normal", file: FLAT_BUMP, source: "EFTT_NORMALS, FlatBump" },
    SlotDefault { slot: "Bump", file: FLAT_BUMP, source: "EFTT_NORMALS, FlatBump" },
    SlotDefault { slot: "Specular", file: WHITE, source: "EFTT_SPECULAR, White" },
    SlotDefault { slot: "Env", file: WHITE, source: "EFTT_ENV, White" },
    SlotDefault { slot: "Cubemap", file: WHITE, source: "EFTT_ENV, White" },
    SlotDefault { slot: "Detail", file: GREY, source: "EFTT_DETAIL_OVERLAY, Gray" },
    SlotDefault { slot: "SecondSmoothness", file: WHITE, source: "EFTT_SECOND_SMOOTHNESS, White" },
    SlotDefault { slot: "Translucency", file: WHITE, source: "EFTT_SECOND_SMOOTHNESS, White" },
    SlotDefault { slot: "BumpDiffuse", file: WHITE, source: "EFTT_SECOND_SMOOTHNESS, White" },
    SlotDefault { slot: "Height", file: WHITE, source: "EFTT_HEIGHT, White" },
    SlotDefault { slot: "BumpHeight", file: WHITE, source: "EFTT_HEIGHT, White" },
    SlotDefault { slot: "DecalOverlay", file: GREY, source: "EFTT_DECAL_OVERLAY, Gray" },
    SlotDefault { slot: "Subsurface", file: WHITE, source: "EFTT_SUBSURFACE, White" },
    SlotDefault { slot: "CustomMap", file: WHITE, source: "EFTT_CUSTOM, White" },
    SlotDefault { slot: "Specular2", file: WHITE, source: "EFTT_SPECULAR_2, White" },
    SlotDefault { slot: "CustomSecondaryMap", file: FLAT_BUMP, source: "EFTT_CUSTOM_SECONDARY, FlatBump" },
    SlotDefault { slot: "Opacity", file: WHITE, source: "EFTT_OPACITY, White" },
    SlotDefault { slot: "Smoothness", file: WHITE, source: "EFTT_SMOOTHNESS, White" },
    SlotDefault { slot: "Emittance", file: WHITE, source: "EFTT_EMITTANCE, White" },
    SlotDefault { slot: "Occlusion", file: WHITE, source: "EFTT_OCCLUSION, White" },
];

const BLACK_ALPHA: &str = "Engine/EngineAssets/Textures/BlackAlpha.dds";
const FLAT_HEIGHT: &str = "Engine/EngineAssets/Textures/flatHeight_displ.dds";
const GREY_ALPHA: &str = "Engine/EngineAssets/Textures/GreyAlpha.dds";
const GREY_SRGB: &str = "Engine/EngineAssets/Textures/Grey_SRGB.dds";
const EDGE_WEAR: &str = "Engine/EngineAssets/Textures/Stencil/EdgeWear_mask.dds";
const THIN_FILM: &str = "Engine/EngineAssets/Textures/thinfilm.dds";
const HAL: &str = "Engine/EngineAssets/Textures/hal.dds";
const GREY_CUBE: &str = "Engine/EngineAssets/Textures/gray_cm.dds";
const WHITE_3D: &str = "Engine/EngineAssets/Textures/white_3D.dds";

/// Star Engine's default texture by the declared `TexUsage`, for a slot with
/// no entry in [`SLOT_DEFAULTS`] (see the module doc): every name of the
/// parser, with its case of the switch. Here `slot` is the `TexUsage`, not a
/// slot name. A name the parser does not know takes [`USAGE_FALL_THROUGH`].
pub const USAGE_DEFAULTS: &[SlotDefault] = &[
    SlotDefault { slot: "Albedo", file: WHITE, source: "Star Engine, TexUsage = Albedo (1), default case, $White (WOR-1240, WOR-1127, WOR-1287)" },
    SlotDefault { slot: "Normal", file: FLAT_BUMP, source: "Star Engine, TexUsage = Normal (2), White_ddn (WOR-1240, WOR-1127)" },
    SlotDefault { slot: "Height", file: FLAT_HEIGHT, source: "Star Engine, TexUsage = Height (3), flatHeight_displ (WOR-1242)" },
    SlotDefault { slot: "Blend", file: GREY, source: "Star Engine, TexUsage = Blend (4), Grey (WOR-1287)" },
    SlotDefault { slot: "Specular", file: WHITE, source: "Star Engine, TexUsage = Specular (5), default case, $White (WOR-1287)" },
    SlotDefault { slot: "Gloss", file: WHITE, source: "Star Engine, TexUsage = Gloss (6), default case, $White (WOR-1287)" },
    SlotDefault { slot: "Mask", file: WHITE, source: "Star Engine, TexUsage = Mask (7), default case, $White (WOR-1287)" },
    SlotDefault { slot: "Stencil", file: BLACK_ALPHA, source: "Star Engine, TexUsage = Stencil (8), BlackAlpha (WOR-1240)" },
    SlotDefault { slot: "EdgeWear", file: EDGE_WEAR, source: "Star Engine, TexUsage = EdgeWear (9), Stencil/EdgeWear_mask (WOR-1287)" },
    SlotDefault { slot: "Iridescence", file: THIN_FILM, source: "Star Engine, TexUsage = Iridescence (10), thinfilm (WOR-1287)" },
    SlotDefault { slot: "Detail", file: GREY_ALPHA, source: "Star Engine, TexUsage = Detail (11), GreyAlpha (WOR-1287)" },
    SlotDefault { slot: "Overlay", file: GREY_SRGB, source: "Star Engine, TexUsage = Overlay (12), Grey_SRGB (WOR-1287)" },
    SlotDefault { slot: "HAL", file: HAL, source: "Star Engine, TexUsage = HAL (13), hal (WOR-1287)" },
    SlotDefault { slot: "Env", file: GREY_CUBE, source: "Star Engine, TexUsage = Env (14), gray_cm (WOR-1287)" },
    SlotDefault { slot: "3D", file: WHITE_3D, source: "Star Engine, TexUsage = 3D (15), white_3D (WOR-1287)" },
    SlotDefault { slot: "Other", file: WHITE, source: "Star Engine, TexUsage = Other (16), default case, $White (WOR-1240)" },
];

/// Star Engine's default for a declaration with no `TexUsage`: the parser
/// leaves the use at 0, which the switch sends to its default case, `White`
/// (WOR-1239, accepted by the owner).
pub const NO_USAGE_DEFAULT: SlotDefault =
    SlotDefault { slot: "", file: WHITE, source: "Star Engine, no TexUsage (0), White (WOR-1239)" };

/// The default case of the switch: a `TexUsage` name that the parser does not
/// know leaves the use at 0, which no case names.
pub const USAGE_FALL_THROUGH: SlotDefault =
    SlotDefault { slot: "", file: WHITE, source: "Star Engine, TexUsage not known to the parser (0), default case, $White (WOR-1287)" };

/// The default texture of the engine slot `slot` (without the `$`), or
/// `None` for a slot that the public rule does not have.
pub fn slot_default(slot: &str) -> Option<&'static SlotDefault> {
    SLOT_DEFAULTS.iter().find(|d| d.slot.eq_ignore_ascii_case(slot))
}

/// The default texture of a texture declaration that names the engine slot
/// `slot` and states the use `usage` (`TexUsage`): the slot's own default,
/// or, for a slot with none, the default of its use in [`USAGE_DEFAULTS`]
/// ([`USAGE_FALL_THROUGH`] for a use the parser does not know), or
/// [`NO_USAGE_DEFAULT`] when no use is declared (see the module doc).
pub fn declaration_default(slot: &str, usage: Option<&str>) -> Option<&'static SlotDefault> {
    slot_default(slot).or_else(|| {
        let Some(usage) = usage else { return Some(&NO_USAGE_DEFAULT) };
        Some(USAGE_DEFAULTS.iter().find(|d| d.slot.eq_ignore_ascii_case(usage)).unwrap_or(&USAGE_FALL_THROUGH))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_names_are_case_insensitive_and_unique() {
        assert_eq!(slot_default("opacity").map(|d| d.file), Some(WHITE));
        assert_eq!(slot_default("CUSTOMSECONDARYMAP").map(|d| d.file), Some(FLAT_BUMP));
        assert_eq!(slot_default("TexSlot6"), None);
        assert_eq!(slot_default("Custom5"), None);
        for (i, a) in SLOT_DEFAULTS.iter().enumerate() {
            assert!(SLOT_DEFAULTS[i + 1..].iter().all(|b| !b.slot.eq_ignore_ascii_case(a.slot)), "{}", a.slot);
        }
    }

    #[test]
    fn an_empty_blend_detail_takes_the_detail_case_of_the_tex_usage_switch() {
        // `$BlendDetail` is Star Engine's, declared `TexUsage = Detail`: the
        // switch gives GreyAlpha, whose alpha reads as no detail through
        // `tex * 2 - 1` (decision WOR-1290; it was Grey under WOR-1191).
        assert_eq!(slot_default("BlendDetail"), None);
        assert_eq!(declaration_default("BlendDetail", Some("Detail")).map(|d| d.file), Some(GREY_ALPHA));
    }

    #[test]
    fn a_star_engine_slot_declared_tex_usage_height_takes_flat_height_displ() {
        // Layer LayerHeightSampler ($TexSlot3) and MeshDecal HeightTexture
        // ($TexSlot4): the Star Engine TexUsage rule, not $Height (WOR-1242).
        assert_eq!(declaration_default("TexSlot3", Some("Height")).map(|d| d.file), Some(FLAT_HEIGHT));
        assert_eq!(declaration_default("TexSlot4", Some("height")).map(|d| d.file), Some(FLAT_HEIGHT));
        // A named Lumberyard slot keeps its own default, whatever the use says.
        assert_eq!(declaration_default("Height", Some("Height")).map(|d| d.file), Some(WHITE));
        assert_eq!(declaration_default("BumpHeight", Some("Height")).map(|d| d.file), Some(WHITE));
        assert_eq!(declaration_default("Detail", Some("Height")), slot_default("Detail"));
    }

    #[test]
    fn a_star_engine_slot_takes_the_default_of_its_tex_usage() {
        // MeshDecal StencilMap ($TexSlot7) and TintModeTexture ($TexSlot6).
        assert_eq!(declaration_default("TexSlot7", Some("Stencil")).map(|d| d.file), Some(BLACK_ALPHA));
        assert_eq!(declaration_default("TexSlot6", Some("stencil")).map(|d| d.file), Some(BLACK_ALPHA));
        // Illum AnimGlowPulseTexture ($Custom5).
        assert_eq!(declaration_default("Custom5", Some("Other")).map(|d| d.file), Some(WHITE));
        // HumanSkin_V2 wrinkle atlases and tone adjustment mask (WOR-1127).
        assert_eq!(declaration_default("TexSlot3", Some("Albedo")).map(|d| d.file), Some(WHITE));
        assert_eq!(declaration_default("TexSlot8", Some("Normal")).map(|d| d.file), Some(FLAT_BUMP));
        // A slot with its own default keeps it.
        assert_eq!(declaration_default("Opacity", Some("Stencil")), slot_default("Opacity"));
    }

    #[test]
    fn a_star_engine_slot_with_no_tex_usage_takes_white() {
        // UIPlane emissiveTextureMat ($TexSlot9) declares no TexUsage (WOR-1239).
        assert_eq!(declaration_default("TexSlot9", None).map(|d| d.file), Some(WHITE));
        // A slot with its own default keeps it.
        assert_eq!(declaration_default("Detail", None), slot_default("Detail"));
    }

    #[test]
    fn every_case_of_the_tex_usage_switch_has_its_texture() {
        // The switch of the LIVE executable (WOR-1287), case by case.
        let cases = [
            ("Albedo", WHITE),
            ("Normal", FLAT_BUMP),
            ("Height", FLAT_HEIGHT),
            ("Blend", GREY),
            ("Specular", WHITE),
            ("Gloss", WHITE),
            ("Mask", WHITE),
            ("Stencil", BLACK_ALPHA),
            ("EdgeWear", EDGE_WEAR),
            ("Iridescence", THIN_FILM),
            ("Detail", GREY_ALPHA),
            ("Overlay", GREY_SRGB),
            ("HAL", HAL),
            ("Env", GREY_CUBE),
            ("3D", WHITE_3D),
            ("Other", WHITE),
        ];
        assert_eq!(USAGE_DEFAULTS.len(), cases.len());
        for (usage, file) in cases {
            assert_eq!(declaration_default("TexSlot9", Some(usage)).map(|d| d.file), Some(file), "{usage}");
        }
        // A use name the parser does not know leaves the use 0: the switch's
        // default case, White.
        assert_eq!(declaration_default("TexSlot9", Some("Roughness")).map(|d| d.file), Some(WHITE));
    }
}
