//! `starbreaker planet` — the planets and moons of the game data.
//!
//! `planet list` prints the star systems as a tree: the star, its planets, their moons. `planet info <body>`
//! prints what the reader (`starbreaker_3d::planet`) keeps of one body as JSON.
//! `planet export <body>` writes a Blender package of one star, planet or moon.

use std::path::PathBuf;

use clap::Subcommand;
use starbreaker_3d::planet::{Body, Planet, StarSystem, export_planet, export_star, find_planet, find_star, planet_scene_path, planet_tree, star_scene_path};
use starbreaker_datacore::database::Database;

use crate::common::{ExportOpts, load_dcb_bytes, load_p4k};
use crate::decomposed_output::with_decomposed_export;
use crate::error::{CliError, Result};

#[derive(Subcommand)]
pub enum PlanetCommand {
    /// List every star, planet and moon as a tree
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
    /// Write a Blender package of one star, planet or moon: its surface from space, its sun and its sky
    Export {
        /// Body id from `planet list`, such as stanton2b or stantonstar (case-insensitive)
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
                let (p4k, dcb_bytes) = load_dcb_bytes(p4k.as_deref(), None)?;
                let p4k = p4k.ok_or_else(|| CliError::MissingRequirement("P4k required for planet list".into()))?;
                let systems = planet_tree(&p4k, &Database::from_bytes(&dcb_bytes)?)?;
                if systems.is_empty() {
                    return Err(CliError::NotFound("no planets in the game data".into()));
                }
                let (table, errors) = tree_table(&systems);
                print!("{table}");
                for error in &errors {
                    eprintln!("error: {error}");
                }
                if !errors.is_empty() {
                    return Err(CliError::InvalidInput(format!("{} containers could not be read", errors.len())));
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
                let opts = ExportOpts::default();
                let (id, scene) = if let Some(star) = find_star(&p4k, &db, &body)? {
                    let scene = star_scene_path(&star);
                    with_decomposed_export(&output, &scene, &opts, &p4k, |_, _| Ok(export_star(&p4k, &star)?))?;
                    (star.id, scene)
                } else {
                    let planet = find_planet(&p4k, &body)?;
                    let scene = planet_scene_path(&planet);
                    with_decomposed_export(&output, &scene, &opts, &p4k, |_, _| Ok(export_planet(&p4k, &db, &planet)?))?;
                    (planet.id, scene)
                };
                eprintln!("Written {id} to {}", output.join(scene).display());
                Ok(())
            }
        }
    }
}

type Row = [String; 9];

/// The tree as a table with aligned columns, and the error of every body that does not read.
fn tree_table(systems: &[StarSystem]) -> (String, Vec<String>) {
    let mut rows = vec![["body", "name", "kind", "tech", "surface", "radius_km", "ocean", "clouds", "note"].map(str::to_owned)];
    let mut errors = Vec::new();
    for system in systems {
        let mut row = Row::default();
        row[0].clone_from(&system.id);
        rows.push(row);
        add_rows(&system.bodies, 1, &mut rows, &mut errors);
    }
    let width = |column: usize| rows.iter().map(|row| row[column].chars().count()).max().unwrap_or(0);
    let widths: Vec<usize> = (0..rows[0].len()).map(width).collect();
    let mut table = String::new();
    for row in &rows {
        let cells: Vec<String> = row.iter().zip(&widths).map(|(cell, width)| format!("{cell:<width$}")).collect();
        table.push_str(cells.join("  ").trim_end());
        table.push('\n');
    }
    (table, errors)
}

fn add_rows(bodies: &[Body], depth: usize, rows: &mut Vec<Row>, errors: &mut Vec<String>) {
    for body in bodies {
        let mut row = Row::default();
        row[0] = format!("{}{}", "  ".repeat(depth), body.id);
        row[1].clone_from(&body.name);
        row[2] = body.kind.map_or_else(|| "-".to_owned(), |kind| kind.to_string());
        match &body.planet {
            Some(Ok(planet)) => row[3..8].clone_from_slice(&planet_cells(planet)),
            Some(Err(error)) => {
                row[8] = "does not read".to_owned();
                errors.push(error.to_string());
            }
            None => {}
        }
        if !body.placed && row[8].is_empty() {
            row[8] = "cannot be exported: no system file places it, so it has no sun".to_owned();
        }
        rows.push(row);
        add_rows(&body.children, depth + 1, rows, errors);
    }
}

/// Tech, surface, radius, ocean and clouds.
fn planet_cells(planet: &Planet) -> [String; 5] {
    let ocean = match &planet.ocean {
        None => "no",
        Some(ocean) if ocean.frozen => "frozen",
        Some(_) => "yes",
    };
    let clouds = planet.cloud_layer.is_some() || planet.volume_clouds.is_some();
    [
        format!("{:?}", planet.tech),
        if planet.gas_giant { "gas" } else { "rock" }.to_owned(),
        (planet.radius / 1000.0).to_string(),
        ocean.to_owned(),
        if clouds { "yes" } else { "no" }.to_owned(),
    ]
}
