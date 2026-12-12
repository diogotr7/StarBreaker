//! `starbreaker character build`: the character builder's one command (plan
//! section 3.4). It makes a character from a `.chf` (`--chf`) or the game's
//! default file (`--gender`), dressed in armour pieces of the export root's
//! catalogue (`--wear`) and carrying items on ports (`--attach`), in an export root that the Blender add-on shares:
//! missing files only, atomic writes, one lock for each export root
//! (`starbreaker_3d::character::build`). `--json` prints one result object
//! on stdout, errors included ([`build_result`]).

use std::path::{Path, PathBuf};

use clap::Subcommand;
use serde_json::json;
use starbreaker_3d::character::Gender;
use starbreaker_3d::character::build::{BuildError, BuildOutcome, CharacterRequest, WriteReport, build_character, worn_classes};
use starbreaker_3d::character::carry_build::AttachRequest;
use starbreaker_3d::character::choices::{ChoiceSet, ChoiceSetKind};

use crate::common::load_dcb_bytes;
use crate::error::{CliError, Result};

#[derive(Subcommand)]
pub enum CharacterCommand {
    /// Make a character package in an export root, if it is not there yet.
    ///
    /// Writes `Packages/<package>_LOD0_TEX<mip>/scene.json` and the missing
    /// `Data/...` files, with shader graphs. A file that exists is never
    /// written again. The package records its options; a second call with
    /// the same options writes nothing, one with other options is an error.
    Build {
        /// Export root directory (shared with other packages)
        output: PathBuf,
        /// Package name: ASCII letters, digits, `_` and `-`
        #[arg(long)]
        package: String,
        /// The character file (`.chf`). Not with `--gender`.
        #[arg(long)]
        chf: Option<PathBuf>,
        /// `male` or `female`: the game's default character file. Not with `--chf`.
        #[arg(long)]
        gender: Option<String>,
        /// Path to Data.p4k [default: auto-discover]
        #[arg(long)]
        p4k: Option<PathBuf>,
        /// Texture mip to export (0 = full resolution)
        #[arg(long, default_value = "0")]
        texture_mip: u32,
        /// An armour piece or garment to wear: a class name of the catalogue
        /// (`character_catalogue.json`). Repeatable.
        #[arg(long)]
        wear: Vec<String>,
        /// The `--wear` pieces are the whole outfit: export an existing
        /// package again in it, also with no `--wear` (all armour off), so the
        /// result has its `outfit` block.
        #[arg(long)]
        outfit: bool,
        /// An item to carry: `<port>=<class>`, the port by its key in the
        /// result's `ports` (port path joined with `/`) or its name, the class
        /// from `character_items.json`. Repeatable.
        #[arg(long)]
        attach: Vec<AttachRequest>,
        /// The face choices the package holds besides the file's (hair,
        /// beard and brow styles, makeup and tattoo patterns): `file` (none),
        /// `selected` (the `--style` options) or `all` (every option of the sex)
        #[arg(long, default_value = "file")]
        choices: ChoiceSetKind,
        /// An option id for `--choices selected` (`hair_33`,
        /// `makeup_lips_01`; `character choices` lists them). Repeatable.
        #[arg(long)]
        style: Vec<String>,
        /// Print one JSON result object on stdout (errors too)
        #[arg(long)]
        json: bool,
    },
    /// Count the face choices that `build --choices` would write, and
    /// estimate their size, with no export. Prints JSON.
    Choices {
        /// The character file (`.chf`). Not with `--gender`.
        #[arg(long)]
        chf: Option<PathBuf>,
        /// `male` or `female`: the game's default character file. Not with `--chf`.
        #[arg(long)]
        gender: Option<String>,
        /// Path to Data.p4k [default: auto-discover]
        #[arg(long)]
        p4k: Option<PathBuf>,
        /// As `build --choices`.
        #[arg(long, default_value = "file")]
        choices: ChoiceSetKind,
        /// As `build --style`. Repeatable.
        #[arg(long)]
        style: Vec<String>,
    },
}

/// The choice set of `--choices` and `--style` (option ids sorted, once each).
fn choice_set(kind: ChoiceSetKind, style: &[String]) -> ChoiceSet {
    let mut styles: Vec<String> = style.iter().map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).collect();
    styles.sort();
    styles.dedup();
    ChoiceSet { set: kind, styles }
}

/// Version of the [`build_result`] form.
const RESULT_VERSION: u32 = 5;

/// The JSON result of `character build` (contract:
/// `docs/decomposed-export-contract.md`, "Character build", "Result").
fn build_result(output: &Path, package: &str, outcome: &std::result::Result<BuildOutcome, BuildError>) -> serde_json::Value {
    let empty = || json!([]);
    let (scene, created, build, files, outfit, worn, not_worn, slots, errors) = match outcome {
        Ok(o) => (
            json!(o.scene),
            o.created,
            json!(o.record),
            json!(o.files),
            json!(o.outfit),
            json!(o.outfit.as_ref().map(worn_classes).unwrap_or_default()),
            json!(o.not_worn),
            json!(o.slots),
            empty(),
        ),
        Err(e) => (json!(null), false, json!(null), json!(WriteReport::default()), json!(null), empty(), empty(), empty(), json!([e])),
    };
    let (ports, attached, not_attached) = match outcome {
        Ok(o) => (json!(o.ports), json!(o.attached), json!(o.not_attached)),
        Err(_) => (empty(), empty(), empty()),
    };
    json!({
        "schema": "starbreaker.character_build",
        "version": RESULT_VERSION,
        "ok": outcome.is_ok(),
        "export_root": output.display().to_string(),
        "package": package,
        "scene": scene,
        "created": created,
        "build": build,
        "files": files,
        "outfit": outfit,
        "worn": worn,
        "attached": attached,
        "not_worn": not_worn,
        "not_attached": not_attached,
        "slots": slots,
        "ports": ports,
        "errors": errors,
    })
}

/// A package name that names one package directory and one character
/// folder without surprises (the exporter drops what follows a `.`).
fn check_package_name(name: &str) -> std::result::Result<(), BuildError> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return Err(BuildError::new(
            "invalid_input",
            format!("--package {name:?}: use ASCII letters, digits, `_` and `-` only"),
        ));
    }
    Ok(())
}

/// The `.chf` of the request: the user's file, or the game's default file
/// of `gender`. Returns (source kind, file as given, bytes).
fn source_chf(
    p4k: &starbreaker_p4k::MappedP4k,
    chf: Option<&Path>,
    gender: Option<&str>,
) -> std::result::Result<(&'static str, String, Vec<u8>), BuildError> {
    source_chf_args(chf, gender)?;
    match (chf, gender) {
        (Some(path), _) => {
            let bytes = std::fs::read(path).map_err(|e| BuildError::new("invalid_input", format!("{}: {e}", path.display())))?;
            Ok(("chf", path.display().to_string(), bytes))
        }
        (None, Some(gender)) => {
            let gender: Gender = gender.parse().map_err(|e: String| BuildError::new("invalid_input", e))?;
            let (file, bytes) = starbreaker_3d::character::default_wearer_chf_file(p4k, gender)
                .map_err(|e| BuildError::new("game_data", e.to_string()))?;
            Ok(("default", file, bytes))
        }
        (None, None) => unreachable!("checked by source_chf_args"),
    }
}

impl CharacterCommand {
    pub fn run(self) -> Result<()> {
        let (output, package, chf, gender, p4k, texture_mip, wear, outfit, attach, choices, json) = match self {
            Self::Build { output, package, chf, gender, p4k, texture_mip, wear, outfit, attach, choices, style, json } => {
                (output, package, chf, gender, p4k, texture_mip, wear, outfit, attach, choice_set(choices, &style), json)
            }
            Self::Choices { chf, gender, p4k, choices, style } => {
                let value = match count_choices(chf.as_deref(), gender.as_deref(), p4k.as_deref(), &choice_set(choices, &style)) {
                    Ok(estimate) => json!({"schema": "starbreaker.character_choices", "version": 1, "ok": true, "estimate": estimate, "errors": []}),
                    Err(e) => json!({"schema": "starbreaker.character_choices", "version": 1, "ok": false, "estimate": null, "errors": [e]}),
                };
                println!("{}", serde_json::to_string_pretty(&value).expect("serialize choices"));
                if value["ok"] != true {
                    std::process::exit(1);
                }
                return Ok(());
            }
        };
        let outcome = build(&output, &package, chf.as_deref(), gender.as_deref(), p4k.as_deref(), texture_mip, &wear, outfit, &attach, choices);
        if json {
            let result = build_result(&output, &package, &outcome);
            println!("{}", serde_json::to_string_pretty(&result).expect("serialize build result"));
        }
        match outcome {
            Ok(outcome) => {
                if !json {
                    let verb = if outcome.created { "made" } else { "exists" };
                    eprintln!(
                        "{}: {verb} ({} files written, {} kept)",
                        outcome.scene,
                        outcome.files.written.len(),
                        outcome.files.kept.len()
                    );
                    for n in &outcome.not_worn {
                        eprintln!("not worn: {}: {}", n.class, n.cause);
                    }
                    for n in &outcome.not_attached {
                        eprintln!("not attached: {}={}: {}", n.port, n.class, n.cause);
                    }
                }
                Ok(())
            }
            // With --json the error is in the result already; exit 1 only.
            Err(_) if json => std::process::exit(1),
            Err(error) => Err(CliError::InvalidInput(error.to_string())),
        }
    }
}

fn build(
    output: &Path,
    package: &str,
    chf: Option<&Path>,
    gender: Option<&str>,
    p4k_path: Option<&Path>,
    texture_mip: u32,
    wear: &[String],
    outfit: bool,
    attach: &[AttachRequest],
    choices: ChoiceSet,
) -> std::result::Result<BuildOutcome, BuildError> {
    check_package_name(package)?;
    // Before the game data loads (2 s).
    source_chf_args(chf, gender)?;
    if let Some(gender) = gender {
        gender.parse::<Gender>().map_err(|e| BuildError::new("invalid_input", e))?;
    }
    let game_data = |e: CliError| BuildError::new("game_data", e.to_string());
    let (p4k, dcb_bytes) = load_dcb_bytes(p4k_path, None).map_err(game_data)?;
    let p4k = p4k.ok_or_else(|| BuildError::new("game_data", "Data.p4k is required"))?;
    let db = starbreaker_datacore::Database::from_bytes(&dcb_bytes).map_err(|e| BuildError::new("game_data", e.to_string()))?;
    let (source_kind, source_file, chf_bytes) = source_chf(&p4k, chf, gender)?;
    let request = CharacterRequest {
        package,
        source_kind,
        source_file: &source_file,
        chf_bytes: &chf_bytes,
        texture_mip,
        wear,
        outfit,
        attach,
        choices,
    };
    build_character(&p4k, &db, output, &request)
}

/// `character choices`: the estimate of a choice set for a character.
fn count_choices(
    chf: Option<&Path>,
    gender: Option<&str>,
    p4k_path: Option<&Path>,
    set: &ChoiceSet,
) -> std::result::Result<starbreaker_3d::character::choices_estimate::ChoiceEstimate, BuildError> {
    use starbreaker_3d::character::{catalogue, choices, choices_estimate, customization};
    source_chf_args(chf, gender)?;
    let game_data = |e: CliError| BuildError::new("game_data", e.to_string());
    let (p4k, dcb_bytes) = load_dcb_bytes(p4k_path, None).map_err(game_data)?;
    let p4k = p4k.ok_or_else(|| BuildError::new("game_data", "Data.p4k is required"))?;
    let db = starbreaker_datacore::Database::from_bytes(&dcb_bytes).map_err(|e| BuildError::new("game_data", e.to_string()))?;
    let (_, source_file, bytes) = source_chf(&p4k, chf, gender)?;
    let bad_chf = |e: String| BuildError::new("invalid_input", format!("{source_file}: {e}"));
    let parsed = starbreaker_chf::ChfFile::from_chf(&bytes).map_err(|e| bad_chf(e.to_string()))?.parse().map_err(|e| bad_chf(e.to_string()))?;
    let localization = catalogue::localization(&p4k);
    let exported = customization::with_linked_parameters(customization::exported_parameters(&db), &customization::customizable_materials(&db));
    let found = choices::customizer_choices(&db, &customization::exported_texture_slots(&db), &exported, &localization);
    let gender = starbreaker_3d::character::gender_tag(parsed.dna.gender_hash);
    Ok(choices_estimate::estimate(&p4k, &db, &found, &parsed.itemport, gender, set, &localization))
}

/// The argument errors of [`source_chf`] that need no game data.
fn source_chf_args(chf: Option<&Path>, gender: Option<&str>) -> std::result::Result<(), BuildError> {
    match (chf, gender) {
        (Some(_), Some(_)) => Err(BuildError::new("invalid_input", "give --chf or --gender, not both")),
        (None, None) => Err(BuildError::new("invalid_input", "give --chf <file> or --gender male|female")),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Cli {
        #[command(subcommand)]
        command: CharacterCommand,
    }

    #[test]
    fn build_parses_the_plan_form() {
        let cli = Cli::try_parse_from([
            "t", "build", "root", "--package", "Me", "--chf", "me.chf", "--wear", "a", "--wear", "b", "--outfit", "--json",
            "--attach", "body/back=gun", "--attach", "pen = pen_a",
        ])
        .unwrap();
        let CharacterCommand::Build { output, package, chf, gender, json, texture_mip, wear, outfit, attach, choices, .. } = cli.command
        else {
            panic!("build")
        };
        assert_eq!(choices, ChoiceSetKind::File, "the file's choices only by default");
        assert_eq!(wear, ["a", "b"]);
        let pair = |port: &str, class: &str| AttachRequest { port: port.into(), class: class.into() };
        assert_eq!(attach, [pair("body/back", "gun"), pair("pen", "pen_a")]);
        assert!(Cli::try_parse_from(["t", "build", "root", "--package", "Me", "--gender", "male", "--attach", "back"]).is_err());
        assert!(outfit);
        assert_eq!(output, PathBuf::from("root"));
        assert_eq!(package, "Me");
        assert_eq!(chf, Some(PathBuf::from("me.chf")));
        assert_eq!(gender, None);
        assert!(json);
        assert_eq!(texture_mip, 0);
        // The package name is required.
        assert!(Cli::try_parse_from(["t", "build", "root", "--gender", "male"]).is_err());
    }

    #[test]
    fn argument_errors_are_build_errors_with_no_game_data() {
        // These fail before Data.p4k is opened (the p4k path does not exist).
        let missing = Path::new("no-such.p4k");
        let err = build(Path::new("r"), "Me", None, None, Some(missing), 0, &[], false, &[], ChoiceSet::default()).unwrap_err();
        assert_eq!(err.code, "invalid_input");
        let err = build(Path::new("r"), "Me", Some(Path::new("a.chf")), Some("male"), Some(missing), 0, &[], false, &[], ChoiceSet::default()).unwrap_err();
        assert_eq!(err.code, "invalid_input");
        let err = build(Path::new("r"), "../x", None, Some("male"), Some(missing), 0, &[], false, &[], ChoiceSet::default()).unwrap_err();
        assert_eq!(err.code, "invalid_input");
        let err = build(Path::new("r"), "Me.v2", None, Some("male"), Some(missing), 0, &[], false, &[], ChoiceSet::default()).unwrap_err();
        assert_eq!(err.code, "invalid_input");
        let err = build(Path::new("r"), "Me", None, Some("other"), Some(missing), 0, &[], false, &[], ChoiceSet::default()).unwrap_err();
        assert_eq!(err.code, "invalid_input");
        // Valid arguments reach the game data.
        let err = build(Path::new("r"), "Me", None, Some("female"), Some(missing), 0, &[], false, &[], ChoiceSet::default()).unwrap_err();
        assert_eq!(err.code, "game_data");
        // Only the CLI knows the path, so the message names it.
        assert!(err.message.contains("no-such.p4k"), "{}", err.message);
    }

    #[test]
    fn the_result_form_carries_errors() {
        let value = build_result(Path::new("root"), "Me", &Err(BuildError::new("package_conflict", "synthetic")));
        assert_eq!(value["schema"], "starbreaker.character_build");
        assert_eq!(value["version"], RESULT_VERSION);
        assert_eq!(value["ok"], false);
        assert_eq!(value["errors"][0]["code"], "package_conflict");
        assert_eq!(value["errors"][0]["message"], "synthetic");
        for key in ["scene", "build", "outfit"] {
            assert!(value[key].is_null(), "{key}");
        }
        for key in ["worn", "attached", "not_worn", "not_attached", "slots", "ports"] {
            assert_eq!(value[key], serde_json::json!([]), "{key}");
        }
        assert_eq!(value["files"], serde_json::json!({"written": [], "kept": []}));
    }
}
