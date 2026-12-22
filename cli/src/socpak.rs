//! Exports matched object containers as a bundled GLB or a shared-root package.

use std::path::PathBuf;

use clap::Subcommand;
use starbreaker_datacore::database::Database;

use crate::common::{load_dcb_bytes, ExportOpts};
use crate::decomposed_output::with_decomposed_export;
use crate::entity::{
    collect_existing_decomposed_assets, read_reusable_decomposed_asset, sanitize_export_name,
};
use crate::error::{CliError, Result};

#[derive(Subcommand)]
pub enum SocpakCommand {
    /// Export socpak interior containers to GLB or decomposed Blender package
    Export {
        /// P4k path substring for socpak files (case-insensitive)
        pattern: String,
        /// Output .glb path for bundled export, or output directory for decomposed Blender export
        output: Option<PathBuf>,
        /// Path to Data.p4k
        #[arg(long, env = "SC_DATA_P4K")]
        p4k: Option<PathBuf>,
        #[command(flatten)]
        opts: ExportOpts,
    },
}

impl SocpakCommand {
    pub fn run(self) -> Result<()> {
        match self {
            Self::Export {
                pattern,
                output,
                p4k,
                opts,
            } => export(pattern, output, p4k, opts),
        }
    }
}

fn export(
    pattern: String,
    output: Option<PathBuf>,
    p4k_path: Option<PathBuf>,
    opts: ExportOpts,
) -> Result<()> {
    let (p4k, dcb_bytes) = load_dcb_bytes(p4k_path.as_deref(), None)?;
    let p4k = p4k.ok_or_else(|| CliError::MissingRequirement("P4k required for socpak export".into()))?;
    let db = Database::from_bytes(&dcb_bytes)?;

    let search_lower = pattern.to_lowercase();
    let socpak_paths: Vec<String> = p4k
        .entries()
        .iter()
        .filter(|e| {
            let name = e.name.to_lowercase();
            name.contains(&search_lower) && name.ends_with(".socpak")
        })
        .map(|e| e.name.clone())
        .collect();

    if socpak_paths.is_empty() {
        return Err(CliError::NotFound(format!("no .socpak files matching '{pattern}'")));
    }

    eprintln!("Found {} socpak files", socpak_paths.len());
    let export_opts = starbreaker_3d::ExportOptions::from(&opts);
    match export_opts.kind {
        starbreaker_3d::ExportKind::Bundled => {
            let glb = starbreaker_3d::socpaks_to_glb(&db, &p4k, &socpak_paths, &export_opts)?;
            let output = output.unwrap_or_else(|| PathBuf::from(format!("{pattern}.glb")));
            std::fs::write(&output, &glb)
                .map_err(|e| CliError::IoPath { source: e, path: output.display().to_string() })?;
            eprintln!("Written {} bytes to {}", glb.len(), output.display());
        }
        starbreaker_3d::ExportKind::Decomposed => {
            let export_name = sanitize_export_name(&pattern);
            let output = output.unwrap_or_else(|| PathBuf::from(format!("{export_name}_socpak_export")));
            let mut export_opts = export_opts;
            export_opts.decomposed_output_root = Some(output.clone());
            let scene_path = starbreaker_3d::package_scene_path(&export_name, &export_opts);
            with_decomposed_export(&output, &scene_path, &opts, &p4k, |root, _| {
                let existing = opts.skip_existing_assets
                    .then(|| collect_existing_decomposed_assets(root, &p4k))
                    .transpose()?;
                let load_existing = |path: &str| {
                    read_reusable_decomposed_asset(root, existing.as_ref()?, path)
                };
                Ok(starbreaker_3d::socpaks_to_decomposed_blend_reusing_assets(
                    &db,
                    &p4k,
                    &socpak_paths,
                    &export_name,
                    &export_opts,
                    existing.as_ref(),
                    Some(&load_existing),
                    &mut |_| {},
                )?)
            })?;
            eprintln!("Written decomposed socpak Blender package to {}", output.display());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use starbreaker_3d::{DecomposedExport, ExportedFile, ExportedFileKind as Kind};
    use std::fs;

    #[test]
    fn ui_only_flag_keeps_socpak_world_and_stamp() {
        #[derive(Parser)]
        struct Options {
            #[command(flatten)]
            export: ExportOpts,
        }
        let opts = Options::parse_from(["test", "--ui-only-files"]).export;
        let temp = tempfile::tempdir().unwrap();
        let archive = temp.path().join("source.p4k");
        let mut eocd = [0; 22];
        eocd[..4].copy_from_slice(b"PK\x05\x06");
        fs::write(&archive, eocd).unwrap();
        let p4k = starbreaker_p4k::MappedP4k::open(archive).unwrap();
        let root = temp.path().join("output");
        let scene = "Packages/Sky/scene.json";
        let world = "Data/sky.world.exr";
        let stamp = "Packages/Sky/.export_stamp.json";
        let manifest = br#"{"world":{"kind":"skybox","environment":"Data/sky.world.exr"}}"#;

        with_decomposed_export(&root, scene, &opts, &p4k, |_, _| {
            Ok(DecomposedExport {
                files: [
                    (scene, Kind::PackageManifest, manifest.as_slice()),
                    (world, Kind::TextureAsset, b"sky pixels"),
                    (stamp, Kind::PackageManifest, b"{}"),
                ]
                .into_iter()
                .map(|(path, kind, bytes)| ExportedFile {
                    relative_path: path.into(),
                    bytes: bytes.to_vec(),
                    kind,
                })
                .collect(),
                streamed_paths: Default::default(),
            })
        })
        .unwrap();

        assert_eq!(fs::read(root.join(scene)).unwrap(), manifest);
        assert_eq!(fs::read(root.join(world)).unwrap(), b"sky pixels");
        assert_eq!(fs::read(root.join(stamp)).unwrap(), b"{}");
    }
}
