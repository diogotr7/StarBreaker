//! The texture that the engine binds to a material texture slot with no
//! picture ([`declaration_default`], [`failed_load_default`]).
//!
//! The game data does not hold that rule; the engine code does. Star
//! Engine's rule (WOR-1240, from the LIVE game executable
//! `Bin64/StarCitizen.exe` of 2026-11-25) is one switch on the `TexUsage` of
//! the shader's texture declaration. [`USAGE_DEFAULTS`] holds it whole
//! (WOR-1287). The name of the engine slot (`Texture = $Opacity`) does not
//! count: the slot table of the executable holds names only. The shader
//! parser `CShaderManBin` reads the use to a number: `Albedo` 1, `Normal` 2,
//! `Height` 3, `Blend` 4, `Specular` 5, `Gloss` 6, `Mask` 7, `Stencil` 8,
//! `EdgeWear` 9, `Iridescence` 10, `Detail` 11, `Overlay` 12, `HAL` 13, `Env`
//! 14, `3D` 15, `Other` 16; a name it does not know leaves the number at its
//! start value 0. The switch returns a system texture that
//! `CTexture::CreateSystemTextures` loads. Each number with no case (0,
//! `Albedo`, `Specular`, `Gloss`, `Mask`, `Other`) takes the default case,
//! `$White`, which is filled from `White.dds` ([`USAGE_FALL_THROUGH`]; for a
//! declaration with no `TexUsage`, [`NO_USAGE_DEFAULT`], decision WOR-1239).
//!
//! The rule also covers the slots that the public CryEngine names
//! (`$Diffuse`, `$Height`), decision WOR-4784. Before, these had the defaults
//! of the Lumberyard source. A capture of the running game shows the switch
//! (WOR-3877): `Illum` binds `White` to `$Diffuse`, and `flatHeight_displ` to
//! `$Height` and `$CustomSecondaryMap`, when the material has no such entry.
//!
//! An entry whose file does not load is not the same as no entry: see
//! [`failed_load_default`].
//!
//! The files are under `Engine/` in `Data.p4k`. Their texels and size come
//! from the file, not from this table.

/// The default texture of one declared use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotDefault {
    /// The `TexUsage` of the texture declaration; empty when there is none.
    pub usage: &'static str,
    /// The file of the default texture, from the root of `Data.p4k`.
    pub file: &'static str,
    /// Where the rule comes from.
    pub source: &'static str,
}

const WHITE: &str = "Engine/EngineAssets/Textures/White.dds";
const GREY: &str = "Engine/EngineAssets/Textures/Grey.dds";
const FLAT_BUMP: &str = "Engine/EngineAssets/Textures/White_ddn.dds";
/// `NoTexture` of a release build. Also the substitute for failed 2-D
/// HardSurface layer textures (WOR-2840).
pub const NO_TEXTURE: &str = "Engine/EngineAssets/TextureMsg/ReplaceMeRelease.dds";

const BLACK_ALPHA: &str = "Engine/EngineAssets/Textures/BlackAlpha.dds";
const FLAT_HEIGHT: &str = "Engine/EngineAssets/Textures/flatHeight_displ.dds";
const GREY_ALPHA: &str = "Engine/EngineAssets/Textures/GreyAlpha.dds";
const GREY_SRGB: &str = "Engine/EngineAssets/Textures/Grey_SRGB.dds";
const EDGE_WEAR: &str = "Engine/EngineAssets/Textures/Stencil/EdgeWear_mask.dds";
const THIN_FILM: &str = "Engine/EngineAssets/Textures/thinfilm.dds";
const HAL: &str = "Engine/EngineAssets/Textures/hal.dds";
const GREY_CUBE: &str = "Engine/EngineAssets/Textures/gray_cm.dds";
const WHITE_3D: &str = "Engine/EngineAssets/Textures/white_3D.dds";

/// Star Engine's default texture by the declared `TexUsage` (see the module
/// doc): every name of the parser, with its case of the switch. A name the
/// parser does not know takes [`USAGE_FALL_THROUGH`].
pub const USAGE_DEFAULTS: &[SlotDefault] = &[
    SlotDefault { usage: "Albedo", file: WHITE, source: "Star Engine, TexUsage = Albedo (1), default case, $White (WOR-1240, WOR-1127, WOR-1287)" },
    SlotDefault { usage: "Normal", file: FLAT_BUMP, source: "Star Engine, TexUsage = Normal (2), White_ddn (WOR-1240, WOR-1127)" },
    SlotDefault { usage: "Height", file: FLAT_HEIGHT, source: "Star Engine, TexUsage = Height (3), flatHeight_displ (WOR-1242)" },
    SlotDefault { usage: "Blend", file: GREY, source: "Star Engine, TexUsage = Blend (4), Grey (WOR-1287)" },
    SlotDefault { usage: "Specular", file: WHITE, source: "Star Engine, TexUsage = Specular (5), default case, $White (WOR-1287)" },
    SlotDefault { usage: "Gloss", file: WHITE, source: "Star Engine, TexUsage = Gloss (6), default case, $White (WOR-1287)" },
    SlotDefault { usage: "Mask", file: WHITE, source: "Star Engine, TexUsage = Mask (7), default case, $White (WOR-1287)" },
    SlotDefault { usage: "Stencil", file: BLACK_ALPHA, source: "Star Engine, TexUsage = Stencil (8), BlackAlpha (WOR-1240)" },
    SlotDefault { usage: "EdgeWear", file: EDGE_WEAR, source: "Star Engine, TexUsage = EdgeWear (9), Stencil/EdgeWear_mask (WOR-1287)" },
    SlotDefault { usage: "Iridescence", file: THIN_FILM, source: "Star Engine, TexUsage = Iridescence (10), thinfilm (WOR-1287)" },
    SlotDefault { usage: "Detail", file: GREY_ALPHA, source: "Star Engine, TexUsage = Detail (11), GreyAlpha (WOR-1287)" },
    SlotDefault { usage: "Overlay", file: GREY_SRGB, source: "Star Engine, TexUsage = Overlay (12), Grey_SRGB (WOR-1287)" },
    SlotDefault { usage: "HAL", file: HAL, source: "Star Engine, TexUsage = HAL (13), hal (WOR-1287)" },
    SlotDefault { usage: "Env", file: GREY_CUBE, source: "Star Engine, TexUsage = Env (14), gray_cm (WOR-1287)" },
    SlotDefault { usage: "3D", file: WHITE_3D, source: "Star Engine, TexUsage = 3D (15), white_3D (WOR-1287)" },
    SlotDefault { usage: "Other", file: WHITE, source: "Star Engine, TexUsage = Other (16), default case, $White (WOR-1240)" },
];

/// Star Engine's default for a declaration with no `TexUsage`: the parser
/// leaves the use at 0, which the switch sends to its default case, `White`
/// (WOR-1239, accepted by the owner).
pub const NO_USAGE_DEFAULT: SlotDefault =
    SlotDefault { usage: "", file: WHITE, source: "Star Engine, no TexUsage (0), White (WOR-1239)" };

/// The default case of the switch: a `TexUsage` name that the parser does not
/// know leaves the use at 0, which no case names.
pub const USAGE_FALL_THROUGH: SlotDefault =
    SlotDefault { usage: "", file: WHITE, source: "Star Engine, TexUsage not known to the parser (0), default case, $White (WOR-1287)" };

/// What a colour slot reads when its entry has a file that does not load.
const FAILED_DIFFUSE: SlotDefault = SlotDefault {
    usage: "Albedo",
    file: NO_TEXTURE,
    source: "Lumberyard TextureManager.cpp, EFTT_DIFFUSE, NoTexture; seen for an Organic layer in a game capture (WOR-4759)",
};

/// The default texture of a texture declaration with the use `usage`
/// (`TexUsage`) for a material that has no entry for its slot:
/// [`USAGE_DEFAULTS`], [`USAGE_FALL_THROUGH`] for a use the parser does not
/// know, or [`NO_USAGE_DEFAULT`] when no use is declared.
pub fn declaration_default(usage: Option<&str>) -> &'static SlotDefault {
    let Some(usage) = usage else { return &NO_USAGE_DEFAULT };
    USAGE_DEFAULTS.iter().find(|d| d.usage.eq_ignore_ascii_case(usage)).unwrap_or(&USAGE_FALL_THROUGH)
}

/// The default texture when the material has an entry for the engine slot
/// `slot` (without the `$`), but its file is empty or does not load. `$Diffuse`
/// reads [`NO_TEXTURE`], not the default of its use. No capture shows another
/// slot, so those read as a slot with no entry (WOR-2311).
pub fn failed_load_default(slot: &str, usage: Option<&str>) -> &'static SlotDefault {
    if slot.eq_ignore_ascii_case("Diffuse") { &FAILED_DIFFUSE } else { declaration_default(usage) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_load_differs_from_no_entry_only_for_the_colour_slot() {
        assert_eq!(declaration_default(Some("Albedo")).file, WHITE);
        assert_eq!(failed_load_default("diffuse", Some("Albedo")).file, NO_TEXTURE);
        assert_eq!(failed_load_default("Height", Some("Height")), declaration_default(Some("Height")));
        assert_eq!(failed_load_default("TexSlot9", None), &NO_USAGE_DEFAULT);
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
            assert_eq!(declaration_default(Some(usage)).file, file, "{usage}");
            assert_eq!(declaration_default(Some(&usage.to_lowercase())).file, file, "{usage}");
        }
        // A use name the parser does not know leaves the use 0: the switch's
        // default case, White.
        assert_eq!(declaration_default(Some("Roughness")).file, WHITE);
    }
}
