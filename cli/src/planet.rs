//! `starbreaker planet` — the planets and moons of the game data.
//!
//! `planet list` prints one tab-separated row per body. `planet info <body>`
//! prints what the reader (`starbreaker_3d::planet`) keeps of one body as JSON.
//! `planet export <body>` writes a Blender package of one rock body.

use std::path::PathBuf;

use clap::Subcommand;
use starbreaker_3d::planet::{Planet, all_planets, export_planet, find_planet, planet_scene_path};
use starbreaker_datacore::database::Database;

use crate::common::{ExportOpts, load_dcb_bytes, load_p4k};
use crate::decomposed_output::with_decomposed_export;
use crate::error::{CliError, Result};

#[derive(Subcommand)]
pub enum PlanetCommand {
    /// List every planet and moon
    List {
        /// Path to Data.p4k
        #[arg(long, env = "SC_DATA_P4K")]
        p4k: Option<PathBuf>,
    },
    /// Print the data of one planet or moon as JSON
    Info {
        /// Body id from `planet list`, such as stanton2b (case-insensitive)
        body: String,
        /// Path to Data.p4k
        #[arg(long, env = "SC_DATA_P4K")]
        p4k: Option<PathBuf>,
    },
    /// Write a Blender package of one rock body: its surface from space, its sun and its sky
    Export {
        /// Body id from `planet list`, such as stanton2b (case-insensitive)
        body: String,
        /// The export root: gets `Packages/<body>/` and the images below `Data/`
        output: PathBuf,
        /// Path to Data.p4k
        #[arg(long, env = "SC_DATA_P4K")]
        p4k: Option<PathBuf>,
    },
}

impl PlanetCommand {
    pub fn run(self) -> Result<()> {
        match self {
            Self::List { p4k } => {
                let bodies = all_planets(&load_p4k(p4k.as_deref())?);
                if bodies.is_empty() {
                    return Err(CliError::NotFound("no planets in the game data".into()));
                }
                println!("system\tbody\ttech\tkind\tradius_km\tocean\tclouds");
                let mut broken = 0;
                for body in bodies {
                    match body.planet {
                        Ok(planet) => println!("{}", row(&planet)),
                        Err(error) => {
                            broken += 1;
                            eprintln!("error: {error}");
                        }
                    }
                }
                if broken > 0 {
                    return Err(CliError::InvalidInput(format!("{broken} containers could not be read")));
                }
                Ok(())
            }
            Self::Info { body, p4k } => {
                let planet = find_planet(&load_p4k(p4k.as_deref())?, &body)?;
                println!("{}", serde_json::to_string_pretty(&planet)?);
                Ok(())
            }
            Self::Export { body, output, p4k } => {
                let (p4k, dcb_bytes) = load_dcb_bytes(p4k.as_deref(), None)?;
                let p4k = p4k.ok_or_else(|| CliError::MissingRequirement("P4k required for planet export".into()))?;
                let db = Database::from_bytes(&dcb_bytes)?;
                let planet = find_planet(&p4k, &body)?;
                let scene = planet_scene_path(&planet);
                with_decomposed_export(&output, &scene, &ExportOpts::default(), &p4k, |_, _| Ok(export_planet(&p4k, &db, &planet)?))?;
                eprintln!("Written {} to {}", planet.id, output.join(scene).display());
                Ok(())
            }
        }
    }
}

fn row(planet: &Planet) -> String {
    let ocean = match &planet.ocean {
        None => "no",
        Some(ocean) if ocean.frozen => "frozen",
        Some(_) => "yes",
    };
    let clouds = planet.cloud_layer.is_some() || planet.volume_clouds.is_some();
    format!(
        "{}\t{}\t{:?}\t{}\t{}\t{ocean}\t{}",
        planet.system,
        planet.id,
        planet.tech,
        if planet.gas_giant { "gas" } else { "rock" },
        planet.radius / 1000.0,
        if clouds { "yes" } else { "no" },
    )
}
