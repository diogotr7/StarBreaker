//! `starbreaker character serve`: `character build` with the game data loaded
//! once (WOR-2002). Loading `Data.p4k` and DataCore takes about 2 s of each
//! call; the Blender add-on keeps one `serve` process and sends it its outfit
//! changes.
//!
//! Protocol (contract: `docs/decomposed-export-contract.md`, "Character
//! serve"): one request per stdin line, `{"id": <any>, "args": [...]}`, where
//! `args` is a `character build` argument list from `build` on (no program
//! name, no `character`). One answer per request on one stdout line: the
//! `character build --json` result ([`super::character::build_result`]) with
//! the request's `id`. The process ends at the end of stdin.
//!
//! The answer is the fast outfit change only
//! (`CharacterRequest::fast_only`): a request that needs an export (a new
//! package, or a piece whose assets are not all in the export root) fails with
//! `needs_export` and exports nothing; the caller runs `character build` for
//! it, a process it can stop. A request runs to its end here, so a long export
//! in this process could not be cancelled. Requests run one at a time.

use std::io::{BufRead, Write};
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;

use clap::Parser;
use serde_json::Value;
use starbreaker_3d::character::build::BuildError;

use crate::character::{CharacterCommand, Loaded, build_loaded, build_result, choice_set};
use crate::common::load_dcb_bytes;
use crate::error::{CliError, Result};

/// The `args` of one request: a `character` subcommand line.
#[derive(Parser)]
#[command(no_binary_name = true)]
struct RequestArgs {
    #[command(subcommand)]
    command: CharacterCommand,
}

/// Run the request loop on stdin and stdout with the game data of `p4k_path`.
pub fn serve(p4k_path: Option<&Path>) -> Result<()> {
    let (p4k, dcb_bytes) = load_dcb_bytes(p4k_path, None)?;
    let p4k = p4k.ok_or_else(|| CliError::InvalidInput("Data.p4k is required".into()))?;
    let db = starbreaker_datacore::Database::from_bytes(&dcb_bytes)
        .map_err(|e| CliError::InvalidInput(format!("DataCore: {e}")))?;
    let loaded = Loaded { p4k: &p4k, db: &db };
    eprintln!("character serve: ready");
    let stdout = std::io::stdout();
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let answer = answer(&loaded, p4k_path, &line);
        let mut out = stdout.lock();
        writeln!(out, "{}", serde_json::to_string(&answer).expect("serialize answer"))?;
        out.flush()?;
    }
    Ok(())
}

/// The answer to one request line.
fn answer(loaded: &Loaded<'_>, p4k_path: Option<&Path>, line: &str) -> Value {
    let (id, command) = match parse_request(line, p4k_path) {
        Ok(parsed) => parsed,
        Err(refusal) => return refusal,
    };
    let CharacterCommand::Build { output, package, chf, gender, texture_mip, wear, outfit, attach, choices, style, .. } = command
    else {
        unreachable!("parse_request returns build requests only")
    };
    let outcome = build_loaded(
        loaded,
        &output,
        &package,
        chf.as_deref(),
        gender.as_deref(),
        texture_mip,
        &wear,
        outfit,
        &attach,
        choice_set(choices, &style),
        true,
    );
    with_id(build_result(&output, &package, &outcome), id)
}

/// The `id` and the `build` command of a request line, or the answer that
/// refuses it (`invalid_input`). Needs no game data.
fn parse_request(line: &str, p4k_path: Option<&Path>) -> std::result::Result<(Value, CharacterCommand), Value> {
    let refuse = |id: Value, message: String| {
        with_id(build_result(Path::new(""), "", &Err(BuildError::new("invalid_input", message))), id)
    };
    let request: Value = serde_json::from_str(line).map_err(|e| refuse(Value::Null, format!("request: {e}")))?;
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let args: Vec<String> = request
        .get("args")
        .and_then(|a| serde_json::from_value(a.clone()).ok())
        .ok_or_else(|| refuse(id.clone(), "request: `args` must be a list of strings".into()))?;
    let command = RequestArgs::try_parse_from(&args).map_err(|e| refuse(id.clone(), e.to_string()))?.command;
    match &command {
        CharacterCommand::Build { p4k, .. } if p4k.is_some() && p4k.as_deref() != p4k_path => {
            Err(refuse(id, "--p4k differs from the Data.p4k this process loaded".into()))
        }
        CharacterCommand::Build { .. } => Ok((id, command)),
        _ => Err(refuse(id, "only `build` requests are served".into())),
    }
}

fn with_id(mut result: Value, id: Value) -> Value {
    result["id"] = id;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_request_line_is_a_build_argument_list() {
        let line = json!({"id": "a1", "args": ["build", "--package=Me", "--gender=male", "--wear=a", "--outfit", "--json", "--", "root"]});
        let (id, command) = parse_request(&line.to_string(), None).unwrap();
        assert_eq!(id, json!("a1"));
        let CharacterCommand::Build { output, package, gender, wear, outfit, .. } = command else { panic!("build") };
        assert_eq!(output, PathBuf::from("root"));
        assert_eq!(package, "Me");
        assert_eq!(gender.as_deref(), Some("male"));
        assert_eq!(wear, ["a"]);
        assert!(outfit);
    }

    #[test]
    fn bad_lines_are_refused_with_their_id() {
        let code = |line: &str, p4k: Option<&Path>| {
            let refusal = parse_request(line, p4k).err().expect("refused");
            assert_eq!(refusal["ok"], false);
            assert_eq!(refusal["schema"], "starbreaker.character_build");
            (refusal["id"].clone(), refusal["errors"][0]["code"].clone())
        };
        let invalid = json!("invalid_input");
        assert_eq!(code("not json", None), (Value::Null, invalid.clone()));
        assert_eq!(code(r#"{"id": 3, "args": "build"}"#, None), (json!(3), invalid.clone()));
        assert_eq!(code(r#"{"id": 4, "args": ["build", "--no-such-flag"]}"#, None), (json!(4), invalid.clone()));
        assert_eq!(code(r#"{"id": 5, "args": ["choices", "--gender=male"]}"#, None), (json!(5), invalid.clone()));
        // The data a request names must be the data this process loaded.
        let other = r#"{"id": 6, "args": ["build", "--package=Me", "--gender=male", "--p4k=b.p4k", "--", "root"]}"#;
        assert_eq!(code(other, Some(Path::new("a.p4k"))), (json!(6), invalid));
        let same = r#"{"id": 6, "args": ["build", "--package=Me", "--gender=male", "--p4k=a.p4k", "--", "root"]}"#;
        assert!(parse_request(same, Some(Path::new("a.p4k"))).is_ok());
    }
}
