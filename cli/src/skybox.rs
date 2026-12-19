//! `starbreaker skybox` — system sky operations.
//!
//! `skybox export <output_root>` finds every star system's sky in the P4k
//! (`starbreaker_3d::skybox::system_skyboxes`), bakes each into the shared
//! `Data/` tree of the export root and writes the `Data/skyboxes.json` index
//! (`starbreaker_3d::skybox::export_system_skyboxes`), with each system's star
//! light from DataCore. It writes one progress line per sky to stderr
//! (`skybox: <done>/<count> baking the <system> sky`), prints the index and
//! warns on stderr for each sky the bake refused (its index entry holds `error`).

use std::path::PathBuf;

use clap::Subcommand;

use starbreaker_datacore::database::Database;

use crate::common::load_dcb_bytes;
use crate::error::{CliError, Result};

/// Start of each stderr progress line: `skybox: <done>/<count> baking the <system> sky`
/// (`done` skies of `count` are baked). The Blender add-on reads it for its progress bar.
const PROGRESS_PREFIX: &str = "skybox:";

#[derive(Subcommand)]
pub enum SkyboxCommand {
    /// Bake every system sky into <output_root>/Data and write Data/skyboxes.json
    Export {
        /// Export root (the folder that holds `Data/` and `Packages/`)
        output: PathBuf,
        /// Path to Data.p4k
        #[arg(long, env = "SC_DATA_P4K")]
        p4k: Option<PathBuf>,
    },
}

impl SkyboxCommand {
    pub fn run(self) -> Result<()> {
        match self {
            Self::Export { output, p4k } => {
                let (p4k, dcb_bytes) = load_dcb_bytes(p4k.as_deref(), None)?;
                let p4k = p4k.ok_or_else(|| CliError::MissingRequirement("P4k required for skybox export".into()))?;
                let db = Database::from_bytes(&dcb_bytes)?;
                eprintln!("{PROGRESS_PREFIX} finding the system skies");
                let index = starbreaker_3d::skybox::export_system_skyboxes(&p4k, &db, &output, &mut |done, count, system| {
                    eprintln!("{PROGRESS_PREFIX} {done}/{count} baking the {system} sky");
                })?;
                for sky in index["skyboxes"].as_array().into_iter().flatten() {
                    if let (Some(system), Some(error)) = (sky["system"].as_str(), sky["error"].as_str()) {
                        eprintln!("warning: {system} sky not baked: {error}");
                    }
                }
                println!("{}", serde_json::to_string_pretty(&index)?);
                Ok(())
            }
        }
    }
}
