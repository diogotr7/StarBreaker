//! Extracts DataCore records to files below the output folder only, and queries them by property path.

use std::path::PathBuf;

use clap::{Subcommand, ValueEnum};
use indicatif::{ProgressBar, ProgressStyle};
use rayon::prelude::*;
use starbreaker_common::export_path;
use starbreaker_datacore::database::Database;
use starbreaker_datacore::query::value::Value;

use crate::common::{load_dcb, load_dcb_bytes, matches_filter};
use crate::error::{CliError, Result};

#[derive(Clone, ValueEnum)]
pub enum DcbFormat {
    Json,
    Xml,
    Unp4k,
}

#[derive(Subcommand)]
pub enum DcbCommand {
    /// Extract DataCore records to individual files
    Extract {
        /// Path to Data.p4k
        #[arg(long, env = "SC_DATA_P4K")]
        p4k: Option<PathBuf>,
        /// Path to Game2.dcb (alternative to --p4k)
        #[arg(long)]
        dcb: Option<PathBuf>,
        /// Output directory
        #[arg(short, long)]
        output: PathBuf,
        /// Output format
        #[arg(long, value_enum, default_value = "xml")]
        format: DcbFormat,
        /// Filter record names by glob
        #[arg(long)]
        filter: Option<String>,
        /// Also export non-main records (types like ResourceType only exist as
        /// non-main records); written as <stem>.<record-name>.<guid>.<ext>
        #[arg(long)]
        all: bool,
        /// With --format unp4k: also write classic unforge's combined
        /// document, <output>/Game2.xml (named after the .dcb): every record,
        /// main and non-main, under one <DataForge> root. Large (the whole
        /// DataCore, ~3 GB).
        #[arg(long)]
        combined: bool,
    },
    /// Query DataCore records by property path
    Query {
        /// Path to Data.p4k
        #[arg(long, env = "SC_DATA_P4K")]
        p4k: Option<PathBuf>,
        /// Path to Game2.dcb (alternative to --p4k)
        #[arg(long)]
        dcb: Option<PathBuf>,
        /// Property path (e.g. EntityClassDefinition.Components[SGeometryResourceParams].Geometry.Geometry.Geometry.path)
        #[arg(long_help = QUERY_HELP)]
        path: String,
        /// Filter record names by glob
        #[arg(long)]
        filter: Option<String>,
    },
}

const QUERY_HELP: &str = "\
Dot-separated property path starting with the record type name.

If only a type name is given, matching records are dumped as JSON.
If properties are included, only those values are extracted.

Use [TypeFilter] for polymorphic arrays (e.g. Components[SGeometryResourceParams]).

Examples:
  EntityClassDefinition
  EntityClassDefinition.Components[SGeometryResourceParams].Geometry.Geometry.Geometry.path
  AmmoParams.damage[DamageInfo].DamagePhysical";

impl DcbCommand {
    pub fn run(self) -> Result<()> {
        match self {
            Self::Extract {
                p4k,
                dcb,
                output,
                format,
                filter,
                all,
                combined,
            } => extract(p4k, dcb, output, format, filter, all, combined),
            Self::Query {
                p4k,
                dcb,
                path,
                filter,
            } => query(p4k, dcb, path, filter),
        }
    }
}

fn extract(
    p4k_path: Option<PathBuf>,
    dcb_path: Option<PathBuf>,
    output: PathBuf,
    format: DcbFormat,
    filter: Option<String>,
    all: bool,
    combined: bool,
) -> Result<()> {
    if combined && !matches!(format, DcbFormat::Unp4k) {
        return Err(CliError::InvalidInput("--combined writes unforge's combined document: it needs --format unp4k".into()));
    }
    let (_p4k, dcb_bytes, dcb_stem) = load_dcb(p4k_path.as_deref(), dcb_path.as_deref())?;
    let db = Database::from_bytes(&dcb_bytes)?;

    eprintln!("DataCore loaded.");

    let ext = match format {
        DcbFormat::Json => "json",
        DcbFormat::Xml | DcbFormat::Unp4k => "xml",
    };

    // By default only export main records (matching C#'s behavior), using the
    // file path from the DataCore as the output directory structure. With
    // --all, non-main records (earlier records sharing a file name) are
    // exported too under de-duplicated names.
    let records: Vec<_> = db
        .records()
        .iter()
        .filter(|r| {
            if !all && !db.is_main_record(r) {
                return false;
            }
            let file_name = db.resolve_string(r.file_name_offset);
            matches_filter(file_name, filter.as_deref(), None)
        })
        .collect();

    eprintln!("Exporting {} records as {ext}...", records.len());

    let pb = ProgressBar::new(records.len() as u64);
    pb.set_style(
        ProgressStyle::default_bar()
            .template("[{bar:40}] {pos}/{len} ({elapsed}, ETA {eta})")?,
    );

    std::fs::create_dir_all(&output)?;

    records.par_iter().for_each(|record| {
        let file_name = db.resolve_string(record.file_name_offset);
        // Change extension to match output format (C# uses Path.ChangeExtension)
        let stem = match file_name.rfind('.') {
            Some(dot) => &file_name[..dot],
            None => file_name,
        };
        // Non-main records share their file name with the main record, so
        // suffix record name + guid to keep every output file unique.
        let out_name = if db.is_main_record(record) {
            format!("{stem}.{ext}")
        } else {
            let rec_name: String = db
                .resolve_string2(record.name_offset)
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' })
                .collect();
            format!("{stem}.{rec_name}.{}.{ext}", record.id)
        };

        let result = match format {
            DcbFormat::Json => starbreaker_datacore::export::to_json(&db, record),
            DcbFormat::Unp4k => starbreaker_datacore::export::to_unp4k_xml(&db, record),
            DcbFormat::Xml => starbreaker_datacore::export::to_xml(&db, record),
        };

        match result {
            Ok(data) => {
                if let Err(e) = export_path::write(&output, &out_name, &data) {
                    eprintln!("Error writing {out_name}: {e}");
                }
            }
            Err(e) => eprintln!("Error exporting {file_name}: {e}"),
        }
        pb.inc(1);
    });

    pb.finish_and_clear();

    if combined {
        // Every record (non-main too), in record-table order, as classic unforge wrote it.
        let all_records: Vec<_> = db
            .records()
            .iter()
            .filter(|r| matches_filter(db.resolve_string(r.file_name_offset), filter.as_deref(), None))
            .collect();
        let path = export_path::file(&output, &format!("{dcb_stem}.xml"), false)?;
        eprintln!("Writing {} records to {}...", all_records.len(), path.display());
        let file = std::fs::File::create(&path)
            .map_err(|e| CliError::IoPath { source: e, path: path.display().to_string() })?;
        let mut writer = std::io::BufWriter::new(file);
        starbreaker_datacore::export::write_unp4k_combined(&db, &all_records, &mut writer)?;
        std::io::Write::flush(&mut writer)?;
    }

    eprintln!("Done.");
    Ok(())
}

fn query(
    p4k_path: Option<PathBuf>,
    dcb_path: Option<PathBuf>,
    path: String,
    filter: Option<String>,
) -> Result<()> {
    let (_p4k, dcb_bytes) = load_dcb_bytes(p4k_path.as_deref(), dcb_path.as_deref())?;
    let db = Database::from_bytes(&dcb_bytes)?;

    // Split off the type name (first segment before any dot).
    let type_name = path.split('.').next().unwrap();
    let has_properties = path.len() > type_name.len();

    // Resolve the struct type.
    if db.struct_index_by_name(type_name).is_none() {
        return Err(CliError::NotFound(format!("unknown record type: {type_name}")));
    }

    // Collect matching records.
    let records: Vec<_> = db
        .records_by_type_name(type_name)
        .filter(|r| {
            if !db.is_main_record(r) {
                return false;
            }
            let name = db.resolve_string2(r.name_offset);
            matches_filter(name, filter.as_deref(), None)
        })
        .collect();

    if records.is_empty() {
        let msg = if let Some(f) = &filter {
            format!("no {type_name} records matching filter: {f}")
        } else {
            format!("no main records of type {type_name}")
        };
        return Err(CliError::NotFound(msg));
    }

    eprintln!("{} record(s) matched.", records.len());

    if !has_properties {
        // No property path — dump full records as JSON.
        let stdout = std::io::stdout();
        for record in &records {
            let name = db.resolve_string2(record.name_offset);
            eprintln!("--- {name}");
            let mut lock = stdout.lock();
            starbreaker_datacore::export::write_json(&db, record, &mut lock)
                .map_err(|e| CliError::InvalidInput(format!("export error: {e}")))?;
            use std::io::Write;
            writeln!(lock)?;
        }
    } else {
        // Compile the property path and query each record.
        let compiled = db
            .compile_rooted::<Value>(&path)
            .map_err(|e| CliError::InvalidInput(format!("path error: {e}")))?;

        for record in &records {
            let name = db.resolve_string2(record.name_offset);
            match db.query::<Value>(&compiled, record) {
                Ok(values) if values.is_empty() => {}
                Ok(values) => {
                    for value in &values {
                        let json = value_to_json(value);
                        match json {
                            serde_json::Value::String(s) => println!("{name}\t{s}"),
                            serde_json::Value::Null => {}
                            other => println!("{name}\t{other}"),
                        }
                    }
                }
                Err(_) => {} // Path doesn't apply to this record (type filter mismatch, etc.)
            }
        }
    }

    Ok(())
}

fn value_to_json(value: &Value) -> serde_json::Value {
    match value {
        Value::Null => serde_json::Value::Null,
        Value::Bool(b) => serde_json::Value::Bool(*b),
        Value::Int8(n) => serde_json::json!(n),
        Value::Int16(n) => serde_json::json!(n),
        Value::Int32(n) => serde_json::json!(n),
        Value::Int64(n) => serde_json::json!(n),
        Value::UInt8(n) => serde_json::json!(n),
        Value::UInt16(n) => serde_json::json!(n),
        Value::UInt32(n) => serde_json::json!(n),
        Value::UInt64(n) => serde_json::json!(n),
        Value::Float(n) => serde_json::json!(n),
        Value::Double(n) => serde_json::json!(n),
        Value::String(s) => serde_json::Value::String(s.to_string()),
        Value::Guid(g) => serde_json::Value::String(format!("{g:?}")),
        Value::Enum(s) => serde_json::Value::String(s.to_string()),
        Value::Locale(s) => serde_json::Value::String(s.to_string()),
        Value::Array(arr) => serde_json::Value::Array(arr.iter().map(value_to_json).collect()),
        Value::Object { type_name, fields, .. } => {
            let mut map = serde_json::Map::new();
            map.insert("__type".to_string(), serde_json::Value::String(type_name.to_string()));
            for (k, v) in fields {
                map.insert(k.to_string(), value_to_json(v));
            }
            serde_json::Value::Object(map)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use starbreaker_datacore::dcb_builder::DcbBuilder;
    use starbreaker_datacore::types::{CigGuid, DataMapping, Record, StringId2, StructDefinition};
    use std::fs;
    use std::path::Path;

    /// Extract a DataCore with one empty record per file name to `dir/out`.
    fn run(dir: &Path, file_names: &[&str], combined: bool) -> Result<()> {
        let mut dcb = DcbBuilder::new();
        let name_offset = dcb.add_string2("Empty");
        dcb.struct_defs.push(StructDefinition {
            name_offset,
            parent_type_index: -1,
            attribute_count: 0,
            first_attribute_index: 0,
            struct_size: 0,
        });
        dcb.data_mappings.push(DataMapping { struct_count: 1, struct_index: 0 });
        for (index, file_name) in file_names.iter().enumerate() {
            let file_name_offset = dcb.add_string1(file_name);
            dcb.records.push(Record {
                name_offset,
                file_name_offset,
                tag_offset: StringId2(-1),
                struct_index: 0,
                id: CigGuid::from_bytes([index as u8 + 1; 16]),
                instance_index: 0,
                struct_size: 0,
            });
        }
        let path = dir.join("Game2.dcb");
        fs::write(&path, dcb.build()).unwrap();
        // No archive at this path: the .dcb is enough, and the test must not find an installed game.
        extract(Some(dir.join("none.p4k")), Some(path), dir.join("out"), DcbFormat::Unp4k, None, false, combined)
    }

    #[test]
    fn extract_refuses_a_parent_folder_in_a_name() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        run(dir, &["libs/../../outside.xml", "../new/outside.xml", "libs/inside.xml"], false).unwrap();
        let mut names: Vec<_> = fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(names, ["Game2.dcb", "out"]);
        assert!(dir.join("out/libs/inside.xml").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn extract_does_not_write_through_a_link() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let (out, target) = (dir.join("out"), dir.join("target"));
        fs::create_dir(&out).unwrap();
        fs::create_dir(&target).unwrap();
        fs::write(target.join("a.xml"), b"old").unwrap();
        symlink(target.join("a.xml"), out.join("a.xml")).unwrap();
        symlink(target.join("a.xml"), out.join("Game2.xml")).unwrap();
        symlink(&target, out.join("folder")).unwrap();
        let names = ["a.xml", "folder/a.xml", "folder/new/b.xml"];
        run(dir, &names, false).unwrap();
        assert!(run(dir, &names, true).is_err());
        assert_eq!(fs::read(target.join("a.xml")).unwrap(), b"old");
        assert_eq!(fs::read_dir(&target).unwrap().count(), 1);
    }
}
