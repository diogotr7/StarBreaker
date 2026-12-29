//! Lists a P4k archive and extracts it, with optional conversion, below the output folder only.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use clap::{Subcommand, ValueEnum};
use starbreaker_common::export_path;
use starbreaker_p4k::{MappedP4k, P4kArchive, P4kEntry};

use crate::common::{load_p4k, matches_filter};
use crate::error::Result;

const FILTER_HELP: &str = "\
Glob pattern to filter entries by path.

Paths inside the P4k look like Data/Objects/ships/aurora/texture.dds.

  *   matches within a single directory (no slashes)
  **  matches across any number of directories

Examples:
  **/*.xml                        all .xml files anywhere
  **/*.dds                        all .dds files anywhere
  Data/Objects/ships/aurora/*.dds  .dds files directly in that folder
  Data/Objects/ships/aurora/**     everything under aurora/ (all depths)
  **/ships/**                     everything under any ships/ directory
  **/*aurora*                     any file with 'aurora' in the name";

const CONVERT_HELP: &str = "\
Convert files during extraction (repeatable).

Available converters:
  cryxml     CryXmlB binary → readable XML (e.g. .mtl, .chrparams, .xml)
  dds-png    DDS textures → PNG (merges split mips, drops .dds.N siblings)
  dds-merge  DDS split mips → single merged DDS (keeps DDS format)
  all        enable all converters

Examples:
  --convert cryxml                  only decode binary XML
  --convert dds-png                 only convert textures to PNG
  --convert cryxml --convert dds-png  decode XML + convert textures
  --convert all                     everything

Typical workflows:
  # Extract all Gladius files, converting XML and textures:
  starbreaker p4k extract -o out --filter '**/AEGS/Gladius/**' --convert all

  # Extract only .mtl material files as readable XML:
  starbreaker p4k extract -o out --filter '**/*.mtl' --convert cryxml

  # Get merged DDS textures (for modding tools that need DDS):
  starbreaker p4k extract -o out --filter '**/*.dds' --convert dds-merge";

#[derive(Clone, ValueEnum)]
pub(crate) enum Converter {
    /// CryXmlB → readable XML
    Cryxml,
    /// DDS → PNG (merges split mips)
    DdsPng,
    /// DDS split mips → single merged DDS
    DdsMerge,
    /// Enable all converters
    All,
}

/// Resolved set of active converters.
#[derive(Default)]
struct ConvertFlags {
    cryxml: bool,
    dds_png: bool,
    dds_merge: bool,
}

impl ConvertFlags {
    fn from_list(converters: &[Converter]) -> Self {
        let mut flags = Self::default();
        for c in converters {
            match c {
                Converter::Cryxml => flags.cryxml = true,
                Converter::DdsPng => flags.dds_png = true,
                Converter::DdsMerge => flags.dds_merge = true,
                Converter::All => {
                    flags.cryxml = true;
                    flags.dds_png = true;
                    flags.dds_merge = true;
                }
            }
        }
        flags
    }

    fn any(&self) -> bool {
        self.cryxml || self.dds_png || self.dds_merge
    }

    fn any_dds(&self) -> bool {
        self.dds_png || self.dds_merge
    }

    fn summary(&self) -> String {
        let mut parts = Vec::new();
        if self.cryxml { parts.push("CryXML→XML"); }
        if self.dds_png { parts.push("DDS→PNG"); }
        if self.dds_merge { parts.push("DDS→merged DDS"); }
        parts.join(", ")
    }
}

#[derive(Subcommand)]
pub enum P4kCommand {
    /// Extract files from a P4k archive
    Extract {
        /// Path to Data.p4k
        #[arg(long, env = "SC_DATA_P4K")]
        p4k: Option<PathBuf>,
        /// Output directory
        #[arg(short, long)]
        output: PathBuf,
        /// Glob pattern filter (see examples with --help)
        #[arg(long, group = "filter_mode", long_help = FILTER_HELP)]
        filter: Option<String>,
        /// Regex pattern filter
        #[arg(long, group = "filter_mode")]
        regex: Option<String>,
        /// Max threads (1 = sequential, default = all cores)
        #[arg(long)]
        max_threads: Option<usize>,
        /// Convert files during extraction (repeatable, see --help)
        #[arg(long, value_enum, long_help = CONVERT_HELP)]
        convert: Vec<Converter>,
    },
    /// List files in a P4k archive
    List {
        /// Path to Data.p4k
        #[arg(long, env = "SC_DATA_P4K")]
        p4k: Option<PathBuf>,
        /// Glob pattern filter (see examples with --help)
        #[arg(long, group = "filter_mode", long_help = FILTER_HELP)]
        filter: Option<String>,
        /// Regex pattern filter
        #[arg(long, group = "filter_mode")]
        regex: Option<String>,
    },
}

impl P4kCommand {
    pub fn run(self) -> Result<()> {
        match self {
            Self::Extract {
                p4k,
                output,
                filter,
                regex,
                max_threads,
                convert,
            } => {
                let flags = ConvertFlags::from_list(&convert);
                extract(p4k, output, filter, regex, max_threads, flags)
            }
            Self::List { p4k, filter, regex } => list(p4k, filter, regex),
        }
    }
}

fn extract(
    p4k_path: Option<PathBuf>,
    output: PathBuf,
    filter: Option<String>,
    regex_pattern: Option<String>,
    max_threads: Option<usize>,
    conv: ConvertFlags,
) -> Result<()> {
    let p4k = load_p4k(p4k_path.as_deref())?;
    let p4k_file_path = p4k.path().to_path_buf();

    let re = regex_pattern
        .as_deref()
        .map(regex::Regex::new)
        .transpose()?;

    let has_filter = filter.is_some() || re.is_some();

    let mut entries: Vec<P4kEntry> = p4k
        .entries()
        .iter()
        .filter(|e| matches_filter(&e.name, filter.as_deref(), re.as_ref()))
        .filter(|e| e.uncompressed_size > 0)
        .cloned()
        .collect();

    if entries.is_empty() && has_filter {
        let pat = filter.as_deref().unwrap_or("<regex>");
        eprintln!("No files matched filter: {pat}");
        suggest_filter(filter.as_deref(), p4k.entries());
        return Ok(());
    }

    // When converting DDS, skip split sibling files (.dds.1, .dds.2, .dds.a, etc.)
    // — they'll be merged into the base .dds during conversion.
    if conv.any_dds() {
        entries.retain(|e| !is_dds_sibling(&e.name));
    }

    eprintln!("Extracting {} files...", entries.len());
    if conv.any() {
        eprintln!("[CONVERT] {}", conv.summary());
    }

    eprint!("Pre-creating directories... ");
    let dirs = P4kArchive::unique_directories(&entries);
    std::fs::create_dir_all(&output)?;
    for dir in &dirs {
        if let Err(e) = export_path::directory(&output, &dir.replace('\\', "/"), true) {
            eprintln!("[ERR] create dir {dir}: {e}");
        }
    }
    eprintln!("{} directories created.", dirs.len());

    // Sort by offset like C# does.
    entries.sort_by_key(|e| e.offset);

    let total_bytes = AtomicU64::new(0);
    let files_done = AtomicU64::new(0);
    let error_count = AtomicU64::new(0);
    let converted_count = AtomicU64::new(0);
    let total_files = entries.len() as u64;
    let start = std::time::Instant::now();
    let report_interval = 10_000u64;

    let num_threads = max_threads.unwrap_or(0); // 0 = rayon default (all cores)
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(num_threads)
        .build()?;

    eprintln!(
        "[START] {} threads",
        if num_threads == 0 { "all cores".to_string() } else { num_threads.to_string() }
    );

    // Per-thread P4k file handles. On Windows, multiple threads sharing a
    // single File handle still serialize on a per-file-object lock inside
    // ReadFile, even with positional reads. Per-thread handles avoid that
    // contention; positional reads (read_from_file_at) keep the syscall
    // savings of the random-read path.
    thread_local! {
        static P4K_FILE: std::cell::RefCell<Option<File>> = const { std::cell::RefCell::new(None) };
    }

    use rayon::prelude::*;

    pool.install(|| entries.par_iter().for_each(|entry| {
        let result = P4K_FILE.with(|cell| {
            let mut slot = cell.borrow_mut();
            if slot.is_none() {
                match File::open(&p4k_file_path) {
                    Ok(f) => *slot = Some(f),
                    Err(e) => return Err(starbreaker_p4k::P4kError::Io(e)),
                }
            }
            let file = slot.as_ref().expect("File handle just initialized");
            P4kArchive::read_from_file_at(file, entry)
        });

        match result {
            Ok(data) => {
                total_bytes.fetch_add(data.len() as u64, Ordering::Relaxed);

                if conv.any() {
                    if !convert_and_write(
                        entry, &data, &output, &conv, Some(&p4k),
                        &error_count, &converted_count,
                    ) {
                        // Not convertible — write raw.
                        if let Err(e) = write_entry(&output, &entry.name, &data) {
                            error_count.fetch_add(1, Ordering::Relaxed);
                            eprintln!("\n[ERR] Write {}: {e}", entry.name);
                        }
                    }
                } else {
                    if let Err(e) = write_entry(&output, &entry.name, &data) {
                        error_count.fetch_add(1, Ordering::Relaxed);
                        eprintln!("\n[ERR] Write {}: {e}", entry.name);
                    }
                }
            }
            Err(e) => {
                error_count.fetch_add(1, Ordering::Relaxed);
                eprintln!("\n[ERR] Read {}: {e}", entry.name);
            }
        }

        let done = files_done.fetch_add(1, Ordering::Relaxed) + 1;
        if done % report_interval == 0 {
            let elapsed = start.elapsed().as_secs_f64();
            let mb = total_bytes.load(Ordering::Relaxed) as f64 / (1024.0 * 1024.0);
            let errors = error_count.load(Ordering::Relaxed);
            eprintln!(
                "[PROGRESS] {done}/{total_files} files | {:.1}s | {:.0} MB | {:.0} MB/s | {errors} errors",
                elapsed, mb, mb / elapsed
            );
        }
    }));

    let elapsed = start.elapsed();
    let total_mb = total_bytes.load(Ordering::Relaxed) as f64 / (1024.0 * 1024.0);
    let secs = elapsed.as_secs_f64();
    let done = files_done.load(Ordering::Relaxed);
    let errors = error_count.load(Ordering::Relaxed);
    let converted = converted_count.load(Ordering::Relaxed);

    eprintln!("[DONE] Extracted {done}/{total_files} files in {:.1}s", secs);
    eprintln!(
        "[DONE] Total: {:.1} MB | Avg throughput: {:.1} MB/s",
        total_mb,
        total_mb / secs
    );
    if converted > 0 {
        eprintln!("[DONE] {converted} files converted");
    }
    if errors > 0 {
        eprintln!("[DONE] {errors} errors encountered");
    }

    Ok(())
}

/// Write an archive entry at its archive path below `output`.
fn write_entry(output: &Path, name: &str, data: &[u8]) -> std::io::Result<()> {
    export_path::write(output, &name.replace('\\', "/"), data)
}

// ---------------------------------------------------------------------------
// Conversion helpers
// ---------------------------------------------------------------------------

/// Returns true if this P4k entry name is a DDS split sibling (not the base file).
/// Sibling suffixes: `.dds.1` through `.dds.8`, `.dds.a`, `.dds.1a` through `.dds.8a`.
fn is_dds_sibling(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    // Match `.dds.` followed by a digit, optionally followed by `a`
    // or `.dds.a` (alpha-only sibling).
    if let Some(pos) = lower.rfind(".dds.") {
        let suffix = &lower[pos + 5..]; // after ".dds."
        matches!(suffix, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8"
            | "1a" | "2a" | "3a" | "4a" | "5a" | "6a" | "7a" | "8a" | "a")
    } else {
        false
    }
}

/// Returns true if the entry is a base `.dds` file (not a sibling).
fn is_base_dds(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".dds")
}

/// P4k-backed sibling reader for DDS split file merging.
struct P4kSiblingReader<'a> {
    p4k: &'a MappedP4k,
    base_path: String,
}

impl starbreaker_dds::ReadSibling for P4kSiblingReader<'_> {
    fn read_sibling(&self, suffix: &str) -> Option<Vec<u8>> {
        let path = format!("{}{suffix}", self.base_path);
        self.p4k
            .entry_case_insensitive(&path)
            .and_then(|entry| self.p4k.read(entry).ok())
    }
}

/// Try to convert `data` in place. Returns `true` if a conversion was performed
/// (even if it failed — errors are counted but the file is skipped).
fn convert_and_write(
    entry: &P4kEntry,
    data: &[u8],
    output: &Path,
    conv: &ConvertFlags,
    p4k: Option<&MappedP4k>,
    error_count: &AtomicU64,
    converted_count: &AtomicU64,
) -> bool {
    // CryXML → XML
    if conv.cryxml && starbreaker_cryxml::is_cryxmlb(data) {
        match starbreaker_cryxml::from_bytes(data) {
            Ok(cryxml) => {
                let xml = format!("{cryxml}");
                if let Err(e) = write_entry(output, &entry.name, xml.as_bytes()) {
                    error_count.fetch_add(1, Ordering::Relaxed);
                    eprintln!("\n[ERR] Write (cryxml→xml) {}: {e}", entry.name);
                } else {
                    converted_count.fetch_add(1, Ordering::Relaxed);
                }
            }
            Err(e) => {
                error_count.fetch_add(1, Ordering::Relaxed);
                eprintln!("\n[ERR] Convert (cryxml→xml) {}: {e}", entry.name);
            }
        }
        return true;
    }

    // DDS conversions — parse once, write whichever outputs are requested.
    if (conv.dds_png || conv.dds_merge) && is_base_dds(&entry.name) {
        match parse_dds_with_siblings(data, &entry.name, p4k) {
            Ok(dds) => {
                if conv.dds_png {
                    let rel = entry.name.replace('\\', "/");
                    let png_rel = format!("{}.png", &rel[..rel.len() - 4]);
                    let saved = export_path::file(output, &png_rel, true)
                        .map_err(starbreaker_dds::DdsError::from)
                        .and_then(|path| dds.save_png(&path, 0));
                    match saved {
                        Ok(()) => { converted_count.fetch_add(1, Ordering::Relaxed); }
                        Err(e) => {
                            error_count.fetch_add(1, Ordering::Relaxed);
                            eprintln!("\n[ERR] Convert (dds→png) {}: {e}", entry.name);
                        }
                    }
                }
                if conv.dds_merge {
                    match write_entry(output, &entry.name, &dds.to_dds()) {
                        Ok(()) => { converted_count.fetch_add(1, Ordering::Relaxed); }
                        Err(e) => {
                            error_count.fetch_add(1, Ordering::Relaxed);
                            eprintln!("\n[ERR] Write (dds merge) {}: {e}", entry.name);
                        }
                    }
                }
            }
            Err(e) => {
                error_count.fetch_add(1, Ordering::Relaxed);
                eprintln!("\n[ERR] Parse DDS {}: {e}", entry.name);
            }
        }
        return true;
    }

    false
}

fn parse_dds_with_siblings(
    data: &[u8],
    name: &str,
    p4k: Option<&MappedP4k>,
) -> std::result::Result<starbreaker_dds::DdsFile, starbreaker_dds::DdsError> {
    if let Some(p4k) = p4k {
        let reader = P4kSiblingReader {
            p4k,
            base_path: name.to_string(),
        };
        starbreaker_dds::DdsFile::from_split(data, &reader)
    } else {
        starbreaker_dds::DdsFile::from_bytes(data)
    }
}

fn list(
    p4k_path: Option<PathBuf>,
    filter: Option<String>,
    regex_pattern: Option<String>,
) -> Result<()> {
    let p4k = load_p4k(p4k_path.as_deref())?;
    let re = regex_pattern
        .as_deref()
        .map(regex::Regex::new)
        .transpose()?;

    let has_filter = filter.is_some() || re.is_some();
    let mut count = 0u64;

    for entry in p4k.entries() {
        if matches_filter(&entry.name, filter.as_deref(), re.as_ref()) {
            println!("{}\t{}", entry.name, entry.uncompressed_size);
            count += 1;
        }
    }

    if count == 0 && has_filter {
        let pat = filter.as_deref().unwrap_or("<regex>");
        eprintln!("No files matched filter: {pat}");
        suggest_filter(filter.as_deref(), p4k.entries());
    }

    Ok(())
}

/// Print helpful suggestions when a glob filter matched nothing.
fn suggest_filter(filter: Option<&str>, entries: &[P4kEntry]) {
    let Some(pattern) = filter else { return };

    // If the pattern looks like a bare extension glob (e.g. "*.xml"),
    // suggest the ** version.
    if pattern.starts_with("*.") && !pattern.contains('/') && !pattern.contains('\\') {
        eprintln!();
        eprintln!("Hint: * only matches within a single directory (no slashes).");
        eprintln!("      To match across directories, use **/{pattern}");
        return;
    }

    // If the pattern ends with dir/*.ext, they may have wanted dir/**/*.ext.
    let norm = pattern.replace('\\', "/");
    if let Some(pos) = norm.rfind('/') {
        let tail = &norm[pos + 1..];
        if tail.starts_with("*.") && !norm.contains("**") {
            let dir = &norm[..pos];
            eprintln!();
            eprintln!("Hint: {dir}/*.ext only matches files directly in {dir}/.");
            eprintln!("      To include subdirectories, use {dir}/**/{tail}");
            eprintln!("      To match everything under it,  use {dir}/**");
            return;
        }
    }

    // Generic fallback — show sample paths and examples.
    eprintln!();
    eprintln!("Hint: paths inside the P4k look like:");
    let mut shown = 0;
    for entry in entries.iter().take(20_000) {
        if shown >= 3 {
            break;
        }
        let depth = entry.name.matches('\\').count();
        if depth >= 2 {
            eprintln!("  {}", entry.name.replace('\\', "/"));
            shown += 1;
        }
    }
    eprintln!();
    eprintln!("Quick reference:");
    eprintln!("  *   matches within one directory    *.dds = files in the root only");
    eprintln!("  **  matches across directories      **/*.dds = .dds files anywhere");
    eprintln!();
    eprintln!("Examples:");
    eprintln!("  --filter '**/*.xml'                       all .xml files");
    eprintln!("  --filter 'Data/Objects/ships/aurora/*.dds' .dds directly in aurora/");
    eprintln!("  --filter 'Data/Objects/ships/aurora/**'    everything under aurora/");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A P4k v2 archive of stored members.
    fn archive(members: &[(&str, &[u8])]) -> Vec<u8> {
        let (mut bytes, mut directory, mut names) = (Vec::new(), Vec::new(), Vec::new());
        for &(name, payload) in members {
            let mut entry = [0; 204];
            for (field, value) in [(10, payload.len()), (18, payload.len()), (26, bytes.len()), (34, names.len())] {
                entry[field..field + 8].copy_from_slice(&(value as u64).to_le_bytes());
            }
            bytes.extend_from_slice(payload);
            directory.extend(entry);
            names.extend(name.bytes().chain([0]));
        }
        let mut footer = [0; 175];
        for (field, value) in [
            (0, members.len()),
            (16, bytes.len()),
            (24, directory.len()),
            (40, bytes.len() + directory.len()),
            (48, names.len()),
        ] {
            footer[field..field + 8].copy_from_slice(&(value as u64).to_le_bytes());
        }
        footer[169..171].copy_from_slice(&2u16.to_le_bytes());
        footer[171..175].copy_from_slice(&0x696A694Au32.to_le_bytes());
        [bytes, directory, names, footer.to_vec()].concat()
    }

    /// A 4x4 DXT1 texture with one mip.
    fn dds() -> Vec<u8> {
        let mut words = [0u32; 32];
        words[0] = u32::from_le_bytes(*b"DDS ");
        words[1] = 124;
        words[3] = 4; // height
        words[4] = 4; // width
        words[7] = 1; // mip count
        words[19] = 32; // pixel format size
        words[20] = 4; // FourCC flag
        words[21] = u32::from_le_bytes(*b"DXT1");
        let mut bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        bytes.extend([0; 8]);
        bytes
    }

    fn run(dir: &Path, members: &[(&str, &[u8])], convert: &[Converter]) {
        let p4k = dir.join("Data.p4k");
        fs::write(&p4k, archive(members)).unwrap();
        extract(Some(p4k), dir.join("out"), None, None, Some(1), ConvertFlags::from_list(convert)).unwrap();
    }

    #[test]
    fn extract_refuses_a_parent_folder_in_a_name() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let texture = dds();
        let members: [(&str, &[u8]); 4] = [
            ("Data/../../outside.txt", b"new"),
            ("../new/outside.txt", b"new"),
            ("../outside.dds", &texture),
            ("Data/inside.dds", &texture),
        ];
        let modes: [&[Converter]; 3] = [&[], &[Converter::DdsPng], &[Converter::DdsMerge]];
        for convert in modes {
            run(dir, &members, convert);
            let mut names: Vec<_> = fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().file_name()).collect();
            names.sort();
            assert_eq!(names, ["Data.p4k", "out"]);
        }
        assert!(dir.join("out/Data/inside.dds").is_file());
        assert!(dir.join("out/Data/inside.png").is_file());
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
        for name in ["a.txt", "a.dds", "a.png"] {
            fs::write(target.join(name), b"old").unwrap();
            symlink(target.join(name), out.join(name)).unwrap();
        }
        symlink(&target, out.join("folder")).unwrap();
        let texture = dds();
        let members: [(&str, &[u8]); 5] = [
            ("a.txt", b"new"),
            ("a.dds", &texture),
            ("folder/a.txt", b"new"),
            ("folder/a.dds", &texture),
            ("folder/new/b.txt", b"new"),
        ];
        let modes: [&[Converter]; 3] = [&[], &[Converter::DdsPng], &[Converter::DdsMerge]];
        for convert in modes {
            run(dir, &members, convert);
            for name in ["a.txt", "a.dds", "a.png"] {
                assert_eq!(fs::read(target.join(name)).unwrap(), b"old", "{name}");
            }
            assert_eq!(fs::read_dir(&target).unwrap().count(), 3);
        }
    }
}
