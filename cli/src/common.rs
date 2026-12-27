//! Shared archive loading, export options and CLI path filtering.
use std::path::Path;

use starbreaker_p4k::MappedP4k;

use crate::error::Result;

/// Open P4k from explicit path or auto-discover. Either error names the file.
pub fn load_p4k(p4k_path: Option<&Path>) -> Result<MappedP4k> {
    match p4k_path {
        Some(path) => MappedP4k::open(path).map_err(|source| {
            starbreaker_p4k::discover::OpenError::Open { path: path.to_path_buf(), source }.into()
        }),
        None => Ok(starbreaker_p4k::open_p4k()?),
    }
}

/// Load DCB bytes from explicit file or extract from P4k.
/// When dcb_path is provided, P4k is optional.
pub fn load_dcb_bytes(
    p4k_path: Option<&Path>,
    dcb_path: Option<&Path>,
) -> Result<(Option<MappedP4k>, Vec<u8>)> {
    let (p4k, bytes, _) = load_dcb(p4k_path, dcb_path)?;
    Ok((p4k, bytes))
}

/// [`load_dcb_bytes`], plus the file stem of the `.dcb` read (`Game2`, or
/// `Game` for older builds).
pub fn load_dcb(
    p4k_path: Option<&Path>,
    dcb_path: Option<&Path>,
) -> Result<(Option<MappedP4k>, Vec<u8>, String)> {
    if let Some(dcb) = dcb_path {
        let bytes = std::fs::read(dcb)
            .map_err(|e| crate::error::CliError::IoPath { source: e, path: dcb.display().to_string() })?;
        let p4k = load_p4k(p4k_path).ok();
        let stem = dcb
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .ok_or_else(|| crate::error::CliError::InvalidInput(format!("{}: not a .dcb file path", dcb.display())))?;
        return Ok((p4k, bytes, stem));
    }
    let p4k = load_p4k(p4k_path)?;
    let (bytes, stem) = match p4k.read_file("Data\\Game2.dcb") {
        Ok(bytes) => (bytes, "Game2"),
        Err(_) => (p4k.read_file("Data\\Game.dcb")?, "Game"),
    };
    Ok((Some(p4k), bytes, stem.to_owned()))
}

/// Shared glTF export options.
#[derive(clap::Args, Debug)]
pub struct ExportOpts {
    #[arg(long)]
    pub geometry_tag: Option<String>,
    /// Export kind: bundled or decomposed
    #[arg(long, default_value = "bundled")]
    pub kind: String,
    /// Decomposed mesh format (bundled exports always use GLB).
    #[arg(long, value_enum, default_value = "blend")]
    pub format: DecomposedFormat,
    /// Material detail: none, colors, textures, all
    #[arg(long, default_value = "textures")]
    pub materials: String,
    /// Texture mip level (0=full, 2=1/4 res, 4=1/16 res)
    #[arg(long, default_value = "2")]
    pub mip: u32,
    /// LOD level (0=highest detail, 1+=lower)
    #[arg(long, default_value = "1")]
    pub lod: u32,
    /// Worker threads for parallel export phases (0=auto/all cores, 1=sequential)
    #[arg(long, default_value = "0")]
    pub threads: usize,
    /// Skip attached items (weapons, thrusters, landing gear)
    #[arg(long)]
    pub no_attachments: bool,
    /// Skip interior geometry from socpak containers
    #[arg(long)]
    pub no_interior: bool,
    /// Skip lights from interior containers
    #[arg(long)]
    pub no_lights: bool,
    /// Skip writing existing decomposed mesh and texture assets under Data/
    #[arg(long)]
    pub skip_existing_assets: bool,
    /// Include NoDraw faces and sidecar entries in decomposed exports
    #[arg(long)]
    pub include_nodraw: bool,
    /// Include shield helper meshes and shield attachments in exports
    #[arg(long)]
    pub include_shields: bool,
    /// Write only UI outputs and required sidecars in decomposed exports.
    /// This preserves UI PNG parity with full export while reducing output churn.
    #[arg(long)]
    pub ui_only_files: bool,
    /// Decomposed exports: write textures as the game's DDS blocks (TextureContainer::Dds) instead of PNG.
    #[arg(long)]
    pub dds: bool,
}

#[derive(clap::ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecomposedFormat { Glb, Blend }

impl From<&ExportOpts> for starbreaker_3d::ExportOptions {
    fn from(opts: &ExportOpts) -> Self {
        let kind = match opts.kind.to_lowercase().as_str() {
            "decomposed" => starbreaker_3d::ExportKind::Decomposed,
            _ => starbreaker_3d::ExportKind::Bundled,
        };
        let material_mode = match opts.materials.to_lowercase().as_str() {
            "none" => starbreaker_3d::MaterialMode::None,
            "colors" => starbreaker_3d::MaterialMode::Colors,
            "textures" => starbreaker_3d::MaterialMode::Textures,
            "all" => starbreaker_3d::MaterialMode::All,
            other => {
                eprintln!("Unknown material mode '{other}', using 'textures'");
                starbreaker_3d::MaterialMode::Textures
            }
        };
        let format = match kind {
            starbreaker_3d::ExportKind::Decomposed => match opts.format {
                DecomposedFormat::Glb => starbreaker_3d::ExportFormat::Glb,
                DecomposedFormat::Blend => starbreaker_3d::ExportFormat::Blend,
            },
            starbreaker_3d::ExportKind::Bundled => starbreaker_3d::ExportFormat::Glb,
        };
        starbreaker_3d::ExportOptions {
            kind,
            format,
            material_mode,
            include_attachments: !opts.no_attachments,
            include_interior: !opts.no_interior,
            include_lights: !opts.no_lights,
            include_nodraw: opts.include_nodraw,
            include_shields: opts.include_shields,
            texture_mip: opts.mip,
            lod_level: opts.lod,
            threads: opts.threads,
            include_animations: matches!(kind, starbreaker_3d::ExportKind::Decomposed),
            apply_default_animation_pose: !matches!(kind, starbreaker_3d::ExportKind::Decomposed),
            default_animation_tags: vec!["landing_gear_extend".to_string()],
            decomposed_package_subdir: opts.geometry_tag.as_ref().map(|tag| crate::entity::sanitize_export_name(tag)),
            world_socpak: None,
            ui_only_files: opts.ui_only_files,
            socpak_path_filter: None,
            geometry_tag: opts.geometry_tag.clone(),
            texture_container: if opts.dds { starbreaker_3d::TextureContainer::Dds } else { starbreaker_3d::TextureContainer::Png },
            include_physics: false,
            stream_output_root: None,
            // WOR-2508: every decomposed export translates its shaders. A material
            // sidecar is shared in Data/ and always written again (WOR-2489), and the
            // add-on refuses a material with no graph record: a graphless export
            // would strip the records that another package's import needs.
            shader_graphs: true,
            reuse_existing_sidecars: false,
        }
    }
}

/// Filter entries by a precomputed glob or regex.
pub fn matches_filter(
    name: &str,
    filter: Option<&crate::path_glob::PathGlob>,
    regex: Option<&regex::Regex>,
) -> bool {
    if let Some(glob) = filter {
        return glob.matches(name);
    }
    if let Some(re) = regex {
        return re.is_match(name);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches_filter(name: &str, filter: Option<&str>, regex: Option<&regex::Regex>) -> bool {
        let glob = filter.map(crate::path_glob::PathGlob::new).transpose().unwrap();
        super::matches_filter(name, glob.as_ref(), regex)
    }

    #[test]
    fn decomposed_format_is_explicit_and_defaults_to_blend() {
        use clap::Parser;
        #[derive(Parser)]
        struct Args {
            #[command(flatten)]
            opts: ExportOpts,
        }
        let default = Args::try_parse_from(["test", "--kind", "decomposed"]).unwrap();
        assert_eq!(starbreaker_3d::ExportOptions::from(&default.opts).format,
            starbreaker_3d::ExportFormat::Blend);
        let glb = Args::try_parse_from(["test", "--kind", "decomposed", "--format", "glb"]).unwrap();
        assert_eq!(starbreaker_3d::ExportOptions::from(&glb.opts).format,
            starbreaker_3d::ExportFormat::Glb);
        assert!(Args::try_parse_from(["test", "--format", "invalid"]).is_err());
        // WOR-2508: no export writes a material sidecar without graph records.
        assert!(starbreaker_3d::ExportOptions::from(&default.opts).shader_graphs);
        assert!(starbreaker_3d::ExportOptions::from(&glb.opts).shader_graphs);
    }

    // Synthetic names exercise the same directory-prefix ambiguity as archive paths.
    #[test]
    fn recursive_globs_continue_past_a_partial_directory_match() {
        let name = r"Data\assets\demo_7\parts\sample_normal.dds";
        for pattern in [
            "**/*_normal.dds",
            "Data/**/demo_*/**/*_normal.dds",
            "**/*_{color,normal}.dds",
            "Data/{levels,assets/{plain,demo_7}}/**/*_normal.dds",
        ] {
            assert!(matches_filter(name, Some(pattern), None), "{pattern}");
        }
        for pattern in [
            "Data/*_normal.dds",
            "**/demo_7/*_normal.dds",
            "!**/*_normal.dds",
            "**/*_normal.dds/**",
        ] {
            assert!(!matches_filter(name, Some(pattern), None), "{pattern}");
        }
    }

    #[test]
    fn path_filters_keep_legacy_matches() {
        let cases = [
            ("**.xml", "map.xml"),
            ("Data/**.dds", "Data/paint.dds"),
            ("**aurora**", "aurora/parts/detail/mesh.cgf"),
            ("Data/part**", "Data/parts/deep/paint.dds"),
            ("**/*.xml", "Data/levels/one/map.xml"),
            ("Data/{levels,assets/current}/**", "Data/assets/current/detail.dds"),
            ("Data/[a-z]/**", "Data/a/one/map.xml"),
            ("!**/*.xml", "Data/levels/one/map.dds"),
        ];
        let lost: Vec<_> = cases
            .into_iter()
            .filter(|(pattern, name)| {
                assert!(glob_match::glob_match(pattern, name), "{pattern:?} on {name:?}");
                !matches_filter(name, Some(pattern), None)
            })
            .collect();
        assert!(lost.is_empty(), "legacy matches lost: {lost:?}");
    }

    #[test]
    fn recursive_filter_recovers_a_missed_path() {
        let pattern = "**/*_x";
        let name = "a_b/c_x";
        assert!(!glob_match::glob_match(pattern, name));
        assert!(matches_filter(name, Some(pattern), None));
    }


    // Typical P4k entry paths (backslash-separated, rooted at Data\).
    const XML_DEEP: &str = r"Data\Libs\Subsumption\Missions\mission.xml";
    const XML_SHALLOW: &str = r"Data\game.xml";
    const DDS_DEEP: &str = r"Data\Objects\ships\aurora\texture.dds";
    const DDS_SIBLING: &str = r"Data\Objects\ships\aurora\texture.dds.1";
    const CGF_DEEP: &str = r"Data\Objects\ships\aurora\model.cgf";

    // -----------------------------------------------------------------------
    // matches_filter — glob: extension wildcards
    // -----------------------------------------------------------------------

    #[test]
    fn glob_star_xml_only_matches_root_level() {
        // `*` does NOT cross path separators, so `*.xml` only matches names
        // with no directory component. This is correct glob semantics.
        assert!(!matches_filter(XML_DEEP, Some("*.xml"), None));
        assert!(!matches_filter(XML_SHALLOW, Some("*.xml"), None));
    }

    #[test]
    fn glob_star_dds_only_matches_root_level() {
        assert!(!matches_filter(DDS_DEEP, Some("*.dds"), None));
    }

    #[test]
    fn glob_doublestar_xml_matches_all_depths() {
        // `**/*.xml` matches .xml files at any depth.
        assert!(matches_filter(XML_DEEP, Some("**/*.xml"), None));
        assert!(matches_filter(XML_SHALLOW, Some("**/*.xml"), None));
    }

    #[test]
    fn glob_doublestar_dds_matches_all_depths() {
        assert!(matches_filter(DDS_DEEP, Some("**/*.dds"), None));
    }

    #[test]
    fn glob_doublestar_dds_excludes_siblings() {
        // `.dds.1` is NOT a `.dds` file.
        assert!(!matches_filter(DDS_SIBLING, Some("**/*.dds"), None));
    }

    // -----------------------------------------------------------------------
    // matches_filter — glob: backslash patterns work (normalized)
    // -----------------------------------------------------------------------

    #[test]
    fn glob_backslash_doublestar_works() {
        // Users on Windows may type backslashes — should work identically.
        assert!(matches_filter(XML_DEEP, Some(r"**\*.xml"), None));
        assert!(matches_filter(XML_SHALLOW, Some(r"**\*.xml"), None));
        assert!(matches_filter(DDS_DEEP, Some(r"**\*.dds"), None));
    }

    // -----------------------------------------------------------------------
    // matches_filter — glob: exact paths & prefixes
    // -----------------------------------------------------------------------

    #[test]
    fn glob_exact_path_with_backslashes() {
        assert!(matches_filter(
            XML_DEEP,
            Some(r"Data\Libs\Subsumption\Missions\mission.xml"),
            None,
        ));
    }

    #[test]
    fn glob_exact_path_with_forward_slashes() {
        assert!(matches_filter(
            XML_DEEP,
            Some("Data/Libs/Subsumption/Missions/mission.xml"),
            None,
        ));
    }

    #[test]
    fn glob_prefix_doublestar_backslash() {
        assert!(matches_filter(XML_DEEP, Some(r"Data\Libs\**"), None));
        assert!(!matches_filter(DDS_DEEP, Some(r"Data\Libs\**"), None));
    }

    #[test]
    fn glob_prefix_doublestar_forward_slash() {
        assert!(matches_filter(XML_DEEP, Some("Data/Libs/**"), None));
        assert!(!matches_filter(DDS_DEEP, Some("Data/Libs/**"), None));
    }

    #[test]
    fn glob_partial_directory_wildcard() {
        // Match all files under any ships subdirectory.
        assert!(matches_filter(DDS_DEEP, Some("**/ships/**"), None));
        assert!(matches_filter(CGF_DEEP, Some("**/ships/**"), None));
        assert!(!matches_filter(XML_DEEP, Some("**/ships/**"), None));
    }

    // -----------------------------------------------------------------------
    // matches_filter — regex mode
    // -----------------------------------------------------------------------

    #[test]
    fn regex_xml_suffix() {
        let re = regex::Regex::new(r"\.xml$").unwrap();
        assert!(matches_filter(XML_DEEP, None, Some(&re)));
        assert!(matches_filter(XML_SHALLOW, None, Some(&re)));
        assert!(!matches_filter(DDS_DEEP, None, Some(&re)));
    }

    #[test]
    fn regex_dds_suffix_excludes_siblings() {
        let re = regex::Regex::new(r"\.dds$").unwrap();
        assert!(matches_filter(DDS_DEEP, None, Some(&re)));
        assert!(!matches_filter(DDS_SIBLING, None, Some(&re)));
    }

    // -----------------------------------------------------------------------
    // matches_filter — no filter
    // -----------------------------------------------------------------------

    #[test]
    fn no_filter_matches_everything() {
        assert!(matches_filter(XML_DEEP, None, None));
        assert!(matches_filter(DDS_DEEP, None, None));
        assert!(matches_filter(CGF_DEEP, None, None));
    }
}
