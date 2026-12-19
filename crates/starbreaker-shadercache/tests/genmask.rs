//! Generation-mask bits are per shader family: the same flag name can sit on
//! different bits in different `.ext` files.

use starbreaker_shadercache::GenMasks;

const ALPHA: &str = "Property\n{\n  Name = %GLOW\n  Mask = 0x20\n}\nProperty\n{\n  Name = %WEAR\n  Mask = 0x100\n}\n";
const BETA: &str = "Property\n{\n  Name = %GLOW\n  Mask = 0x1000\n}\n";

fn masks() -> GenMasks {
    GenMasks::from_ext_files([
        ("Shaders/Alpha.ext", ALPHA),
        (r"Shaders\Beta.ext", BETA),
    ])
}

#[test]
fn same_flag_maps_to_each_familys_own_bit() {
    let m = masks();
    assert_eq!(m.family("Alpha").and_then(|f| f.bit("%GLOW")), Some(0x20));
    assert_eq!(m.family("Beta").and_then(|f| f.bit("GLOW")), Some(0x1000));
}

#[test]
fn flags_of_other_families_do_not_leak() {
    let m = masks();
    let beta = m.family("Beta").expect("family");
    let (mask, unknown) = beta.mask_for(&["GLOW".to_owned(), "WEAR".to_owned()]);
    assert_eq!(mask, 0x1000);
    assert_eq!(unknown, vec!["WEAR".to_owned()]);
}

#[test]
fn family_lookup_ignores_case_and_rejects_unknown_families() {
    let m = masks();
    assert!(m.family("alpha").is_some());
    assert!(m.family("Gamma").is_none());
    assert_eq!(m.families(), vec!["Alpha", "Beta"]);
}

/// A flag that a texture sets or clears: `DependencySet` and
/// `DependencyReset` in the property of the flag (Illum `%NORMAL_MAP`,
/// HardSurface `%MACRO_AO_MAP` with `$TEX_TexSlot1`).
#[test]
fn texture_rules_of_a_flag_are_read() {
    let text = "Property\n{\n  Name = %NORMAL_MAP\n  Mask = 0x1\n  DependencySet = $TEX_Normal\n  DependencyReset = $TEX_Normal\n  Hidden\n}\n\
                Property\n{\n  Name = %POM\n  Mask = 0x2\n  DependencyReset = $TEX_TexSlot3\n}\n\
                Property\n{\n  Name = %GLOW\n  Mask = 0x4\n}\n";
    let m = GenMasks::from_ext_files([("Shaders/Fam.ext", text)]);
    let rules: Vec<(&str, &str, bool)> = m
        .family("Fam")
        .unwrap()
        .dependencies()
        .iter()
        .map(|d| (d.flag.as_str(), d.texture.as_str(), d.set))
        .collect();
    assert_eq!(rules, [("NORMAL_MAP", "Normal", true), ("NORMAL_MAP", "Normal", false), ("POM", "TexSlot3", false)]);
}

/// The game's `.ext` files do not space their lines alike: Illum has
/// `Name =  %OCEAN_SWAY` (two spaces; also Organic and Vegetation), and the
/// template file ends a line with a `//` comment. Each such property has its
/// bit (WOR-1194: `%OCEAN_SWAY` had none, so no Illum shader matched).
#[test]
fn properties_with_other_spacing_or_a_comment_are_read() {
    let text = "Property\n{\n  Name =  %OCEAN_SWAY\r\n  Mask = 0x8\r\n}\n\
                Property\n{\n\tName\t=\t%PAINT_MASK\n\tMask\t= 0x80\n}\n\
                Property\n{\n  Name = %OPTION_A\t\t// name used in shader code\n  Mask = 0x1\t\t// a power of 2\n}\n";
    let m = GenMasks::from_ext_files([("Shaders/Fam.ext", text)]);
    let fam = m.family("Fam").unwrap();
    assert_eq!(fam.bit("OCEAN_SWAY"), Some(0x8));
    assert_eq!(fam.bit("PAINT_MASK"), Some(0x80));
    assert_eq!(fam.bit("OPTION_A"), Some(0x1));
}

/// A property whose `Name` has no `%` is not a generation flag: it has no
/// bit, and it does not lend its `Mask` to a flag named before it in the same
/// property (WOR-1194 review). Synthetic names.
#[test]
fn a_name_without_a_percent_sign_has_no_bit() {
    let text = "Property\n{\n  Name = PLAIN\n  Mask = 0x2\n}\n\
                Property\n{\n  Name = %FIRST\n  Name = PLAIN\n  Mask = 0x4\n}\n\
                Property\n{\n  Name = %KEPT\n  Mask = 0x1\n}\n";
    let m = GenMasks::from_ext_files([("Shaders/Fam.ext", text)]);
    let fam = m.family("Fam").unwrap();
    assert_eq!(fam.bit("PLAIN"), None);
    assert_eq!(fam.bit("FIRST"), None);
    assert_eq!(fam.bit("KEPT"), Some(0x1));
}
