//! `starbreaker planet` — the planets and moons of the game data.
//!
//! `planet list` prints the star systems as a tree: the star, its planets, their moons. `planet info <body>`
//! prints what the reader (`starbreaker_3d::planet`) keeps of one body as JSON.
//! `planet export <body>` writes a Blender package of one star, planet or moon. With `--at` and `--width` it is a package
//! with the real ground of one area, and with `--objects` also its rocks, trees and plants.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use clap::{Subcommand, ValueEnum};
use starbreaker_3d::planet::{
    AreaCost, Body, OBJECTS_NOTE, ObjectChoice, ObjectCount, Planet, StarSystem, area_scene_path, export_planet, export_planet_area, export_star, find_place, find_planet,
    find_star, plan_area, plan_objects, planet_scene_path, planet_tree, star_scene_path,
};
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
        /// Export one area with its real ground, around this place: a name of the star map such as "New Babbage", or
        /// `latitude,longitude` in degrees such as 36.21,-146.98
        #[arg(long, requires = "width", allow_hyphen_values = true)]
        at: Option<String>,
        /// Width of the area in kilometres
        #[arg(long, requires = "at")]
        width: Option<f64>,
        /// Metres from one point of the ground to the next. Without it, the finest detail that fits
        #[arg(long, requires = "at")]
        detail: Option<f64>,
        /// The season of the plants in the middle of the area, 0 to 1 over a year. Far from the camera they are in the colour of the ground, so the ground has
        /// the season of the export
        #[arg(long, requires = "at", default_value_t = 0.0, value_parser = parse_season)]
        season: f64,
        #[arg(long, requires = "at", value_enum, value_delimiter = ',', value_name = "KINDS", help = OBJECTS_HELP, long_help = objects_long_help())]
        objects: Vec<ObjectSwitch>,
        /// Width in kilometres of the square with grass, small stones and saplings in the middle of the area; 0 for none. Without it, the
        /// whole area
        #[arg(long, requires = "objects", value_name = "KM")]
        ground_cover_width: Option<f64>,
        /// Path to Data.p4k
        #[arg(long, env = "SC_DATA_P4K")]
        p4k: Option<PathBuf>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ObjectSwitch {
    /// Also icebergs, piles of snow and junk
    Rocks,
    Trees,
    /// Bushes, grass and other plants that are no trees
    Plants,
}

const OBJECTS_HELP: &str = "Add the objects that the game has in the area: rocks,trees,plants or some of these. Without it, only the ground";

fn objects_long_help() -> String {
    format!("{OBJECTS_HELP}\n\nEach object stands where the game has it. Too many objects are an error that says which width fits.\n\n{OBJECTS_NOTE}")
}

fn parse_season(text: &str) -> std::result::Result<f64, String> {
    let season: f64 = text.parse().map_err(|_| format!("{text} is not a number"))?;
    if (0.0..=1.0).contains(&season) { Ok(season) } else { Err(format!("{season} is not from 0 to 1")) }
}

/// The choice of the switches. The width is in kilometres.
fn object_choice(switches: &[ObjectSwitch], ground_cover_width: Option<f64>) -> ObjectChoice {
    let has = |switch| switches.contains(&switch);
    ObjectChoice {
        rocks: has(ObjectSwitch::Rocks),
        trees: has(ObjectSwitch::Trees),
        plants: has(ObjectSwitch::Plants),
        ground_cover_width: ground_cover_width.map(|width| width * 1000.0),
    }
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
            Self::Export { body, output, at, width, detail, season, objects, ground_cover_width, p4k } => {
                let (p4k, dcb_bytes) = load_dcb_bytes(p4k.as_deref(), None)?;
                let p4k = p4k.ok_or_else(|| CliError::MissingRequirement("P4k required for planet export".into()))?;
                let db = Database::from_bytes(&dcb_bytes)?;
                let opts = ExportOpts::default();
                let (id, scene) = if let Some(star) = find_star(&p4k, &db, &body)? {
                    if at.is_some() {
                        return Err(CliError::InvalidInput(format!("{}: a star has no ground, so it has no area", star.id)));
                    }
                    let scene = star_scene_path(&star);
                    with_decomposed_export(&output, &scene, &opts, &p4k, |_, _| Ok(export_star(&p4k, &star)?))?;
                    (star.id, scene)
                } else {
                    let planet = find_planet(&p4k, &body)?;
                    let area = match at.zip(width) {
                        Some((at, width)) => {
                            let centre = find_place(&p4k, &db, &planet, &at)?;
                            let (area, cost) = plan_area(&p4k, &planet, centre, width * 1000.0, detail)?;
                            eprintln!("{}", cost_line(&cost));
                            if let Some(reason) = cost.blocked {
                                return Err(CliError::InvalidInput(reason));
                            }
                            Some(area)
                        }
                        None => None,
                    };
                    let plan = match &area {
                        Some(area) if !objects.is_empty() => {
                            let plan = plan_objects(&p4k, &planet, area, object_choice(&objects, ground_cover_width), &AtomicBool::new(false))?;
                            if let Some(reason) = &plan.count().blocked {
                                return Err(CliError::InvalidInput(reason.clone()));
                            }
                            eprintln!("{}", objects_line(plan.count()));
                            Some(plan)
                        }
                        _ => None,
                    };
                    let scene = area.as_ref().map_or_else(|| planet_scene_path(&planet), |area| area_scene_path(&planet, area));
                    with_decomposed_export(&output, &scene, &opts, &p4k, |root, _| Ok(match &area {
                        Some(area) => export_planet_area(&p4k, &db, &planet, area, season, plan.as_ref().map(|plan| (plan, root)))?,
                        None => export_planet(&p4k, &db, &planet)?,
                    }))?;
                    (planet.id, scene)
                };
                eprintln!("Written {id} to {}", output.join(scene).display());
                Ok(())
            }
        }
    }
}

/// What an area costs, before its export starts.
fn cost_line(cost: &AreaCost) -> String {
    format!(
        "A point each {:.2} m (the ground of the game has one each {:.2} m), {:.1} million points with the ground around the area. Blender needs about {:.1} GB of memory, the file about {:.2} GB of disk",
        cost.step, cost.finest_step, cost.points as f64 / 1e6, cost.memory as f64 / 1e9, cost.file as f64 / 1e9,
    )
}

/// How many objects an area gets, before its export starts.
fn objects_line(count: &ObjectCount) -> String {
    let kinds: Vec<String> = count.kinds.iter().map(|(kind, number)| format!("{number} {}", kind.to_lowercase())).collect();
    format!("{} objects: {}. Blender needs about {:.1} GB of memory for them", count.objects, kinds.join(", "), count.memory as f64 / 1e9)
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
        if row[8].is_empty() && let Some(reason) = body.export_block() {
            row[8] = format!("cannot be exported: {reason}");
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

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    #[derive(Parser)]
    struct Command {
        #[command(subcommand)]
        planet: PlanetCommand,
    }

    fn parse(options: &[&str]) -> std::result::Result<(Vec<ObjectSwitch>, Option<f64>), String> {
        let command = Command::try_parse_from([&["starbreaker", "export", "stanton4", "out"][..], options].concat()).map_err(|error| error.to_string())?;
        let PlanetCommand::Export { objects, ground_cover_width, .. } = command.planet else { panic!("it is an export") };
        Ok((objects, ground_cover_width))
    }

    #[test]
    fn objects_are_off_and_need_an_area() {
        let area = ["--at", "1,2", "--width", "10"];
        assert_eq!(parse(&area), Ok((Vec::new(), None)));
        let with = |more: &[&'static str]| parse(&[&area[..], more].concat());
        assert_eq!(with(&["--objects", "trees,rocks", "--ground-cover-width", "0.5"]), Ok((vec![ObjectSwitch::Trees, ObjectSwitch::Rocks], Some(0.5))));
        assert!(parse(&["--objects", "trees"]).unwrap_err().contains("--at"));
        assert!(with(&["--ground-cover-width", "1"]).unwrap_err().contains("--objects"));
        assert!(with(&["--objects", "animals"]).unwrap_err().contains("animals"));
    }

    #[test]
    fn the_season_is_a_part_of_a_year_and_0_without_the_option() {
        let season = |options: &[&str]| {
            let command = Command::try_parse_from([&["starbreaker", "export", "nyx1", "out"][..], options].concat()).map_err(|error| error.to_string())?;
            let PlanetCommand::Export { season, .. } = command.planet else { panic!("it is an export") };
            Ok::<_, String>(season)
        };
        let area = ["--at", "1,2", "--width", "10"];
        assert_eq!(season(&area), Ok(0.0));
        assert_eq!(season(&[&area[..], &["--season", "0.3"]].concat()), Ok(0.3));
        assert!(season(&[&area[..], &["--season", "1.5"]].concat()).unwrap_err().contains("not from 0 to 1"));
        assert!(season(&["--season", "0.3"]).unwrap_err().contains("--at"));
    }

    #[test]
    fn the_help_says_what_is_not_there() {
        let help = |option: &str| Command::try_parse_from(["starbreaker", "export", option]).err().unwrap().to_string();
        for line in OBJECTS_NOTE.lines() {
            assert!(help("--help").contains(line), "{}", help("--help"));
        }
        assert!(help("-h").contains(OBJECTS_HELP) && !help("-h").contains("Not in the package"), "{}", help("-h"));
    }

    #[test]
    fn the_switches_make_the_choice() {
        let choice = object_choice(&[ObjectSwitch::Trees, ObjectSwitch::Plants], Some(1.5));
        assert_eq!(choice, ObjectChoice { rocks: false, trees: true, plants: true, ground_cover_width: Some(1500.0) });
        assert_eq!(object_choice(&[ObjectSwitch::Rocks], None), ObjectChoice { rocks: true, ..Default::default() });
    }

    #[test]
    fn the_line_of_the_objects_has_each_kind() {
        let count = ObjectCount {
            kinds: [("Rocks", 5), ("Trees", 1_000_000)].into(), objects: 1_000_005, memory: 1_300_006_500, blocked: None, largest_width: None,
            largest_ground_cover_width: None,
        };
        assert_eq!(objects_line(&count), "1000005 objects: 5 rocks, 1000000 trees. Blender needs about 1.3 GB of memory for them");
    }
}
