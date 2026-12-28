//! The app's ship and socpak exports against the CLI's: the same files with the same bytes.
//!
//! The app gives the exporter no output root (`app_export_options`), so its shader graphs stay in memory; the
//! CLI gives one. Heavy: each test runs two exports, only when `SB_APP_EXPORT_COMPARE` (a scratch folder) and
//! `STARBREAKER_CLI` are set, with `SB_APP_EXPORT_ENTITY` (a record name) or `SB_APP_EXPORT_SOCPAK` (text that
//! only one container path has, and that is its file name with no extension: it names the CLI's package).
//!
//! Two differences are known. The export stamp records the output root, which only the CLI has. And the app's
//! socpak export has no animations (`export_socpaks`), so that test compares a second export that has them;
//! the first one, `app-socpak`, is what a user of the app gets.

use super::*;
use crate::character_export::compare_with_cli::files;

const LOD: u32 = 0;
const MIP: u32 = 4;

struct Setup {
    work: PathBuf,
    cli: PathBuf,
    name: String,
    p4k_path: PathBuf,
    p4k: MappedP4k,
    dcb: Vec<u8>,
}

fn setup(name_variable: &str) -> Option<Setup> {
    let var = |name: &str| std::env::var(name).ok();
    let (Some(work), Some(cli), Some(name)) = (var("SB_APP_EXPORT_COMPARE"), var("STARBREAKER_CLI"), var(name_variable)) else {
        eprintln!("skip: set SB_APP_EXPORT_COMPARE, STARBREAKER_CLI and {name_variable}");
        return None;
    };
    let p4k_path = starbreaker_common::discover::find_p4k().expect("Data.p4k").path;
    let p4k = MappedP4k::open(&p4k_path).unwrap();
    let dcb = p4k.read_file(r"Data\Game2.dcb").unwrap();
    Some(Setup { work: work.into(), cli: cli.into(), name, p4k_path, p4k, dcb })
}

fn options() -> starbreaker_3d::ExportOptions {
    starbreaker_3d::ExportOptions {
        kind: starbreaker_3d::ExportKind::Decomposed,
        format: starbreaker_3d::ExportFormat::Blend,
        material_mode: starbreaker_3d::MaterialMode::All,
        include_lights: true,
        include_nodraw: false,
        include_interior: true,
        texture_mip: MIP,
        lod_level: LOD,
        ..app_export_options()
    }
}

/// The files of an export root. The output root goes out of the export stamp: only the CLI has one.
fn files_without_output_root(root: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    let mut found = files(root);
    for (_, bytes) in found.iter_mut().filter(|(name, _)| name.ends_with("/.export_stamp.json")) {
        let mut stamp: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        stamp["options"]["stream_output_root"] = serde_json::Value::Null;
        *bytes = serde_json::to_vec(&stamp).unwrap();
    }
    found
}

/// Run the CLI's `<command> export <name>` and compare its export root with the app's.
fn assert_same_as_cli(setup: &Setup, command: &str, app_root: &Path) {
    let cli_root = setup.work.join(format!("cli-{command}"));
    let status = std::process::Command::new(&setup.cli)
        .args([command, "export", &setup.name])
        .arg(&cli_root)
        .args(["--kind", "decomposed", "--materials", "all"])
        .args(["--lod", &LOD.to_string(), "--mip", &MIP.to_string()])
        .arg("--p4k")
        .arg(&setup.p4k_path)
        .status()
        .unwrap();
    assert!(status.success(), "{command} export");
    let (app, mut cli) = (files_without_output_root(app_root), files_without_output_root(&cli_root));
    cli.remove(".starbreaker-export.lock");
    let only = |a: &std::collections::BTreeMap<String, Vec<u8>>, b: &std::collections::BTreeMap<String, Vec<u8>>| {
        a.keys().filter(|name| !b.contains_key(*name)).cloned().collect::<Vec<_>>()
    };
    let (only_app, only_cli) = (only(&app, &cli), only(&cli, &app));
    let differ: Vec<&String> = app.iter().filter(|(name, bytes)| cli.get(*name).is_some_and(|other| other != *bytes)).map(|(name, _)| name).collect();
    eprintln!("{command}: {} app files, only app {only_app:?}, only CLI {only_cli:?}, differ {differ:?}", app.len());
    assert!(only_app.is_empty() && only_cli.is_empty() && differ.is_empty(), "the app export is not the CLI export");
}

#[test]
fn the_app_entity_export_is_the_cli_export() {
    let Some(setup) = setup("SB_APP_EXPORT_ENTITY") else { return };
    let db = starbreaker_datacore::database::Database::from_bytes(&setup.dcb).unwrap();
    let entity = db.struct_id("EntityClassDefinition").unwrap();
    let record = db
        .records_of_type(entity)
        .find(|record| export_entity_name(db.resolve_string2(record.name_offset)).eq_ignore_ascii_case(&setup.name))
        .expect("the entity");
    let root = setup.work.join("app-entity");
    let opts = starbreaker_3d::ExportOptions {
        include_attachments: true,
        include_animations: true,
        apply_default_animation_pose: false,
        ..options()
    };
    export_single(
        &db,
        &setup.p4k,
        &record.id,
        &root,
        &opts,
        &sanitize_export_name(&setup.name),
        true,
        None,
        None,
        &HashMap::new(),
        &HashMap::new(),
        &Mutex::new(HashMap::new()),
    )
    .unwrap();
    assert_same_as_cli(&setup, "entity", &root);
}

/// `export_socpaks` needs a running app, so this makes its exporter call and writes the files as it does.
#[test]
fn the_app_socpak_export_is_the_cli_export() {
    let Some(setup) = setup("SB_APP_EXPORT_SOCPAK") else { return };
    let db = starbreaker_datacore::database::Database::from_bytes(&setup.dcb).unwrap();
    let wanted = setup.name.to_lowercase();
    let paths: Vec<String> = setup
        .p4k
        .entries()
        .iter()
        .filter(|entry| entry.name.to_lowercase().contains(&wanted) && entry.name.to_lowercase().ends_with(".socpak"))
        .map(|entry| entry.name.clone())
        .collect();
    assert_eq!(paths.len(), 1, "one container: {paths:?}");
    let export = |folder: &str, include_animations: bool| {
        let root = setup.work.join(folder);
        let opts = starbreaker_3d::ExportOptions {
            include_attachments: false,
            include_animations,
            apply_default_animation_pose: false,
            ..options()
        };
        let export = starbreaker_3d::socpaks_to_decomposed_blend_reusing_assets(
            &db,
            &setup.p4k,
            &paths,
            &socpak_export_name(&paths[0]),
            &opts,
            None,
            Some(&|_: &str| None),
            &mut |_| {},
        )
        .unwrap();
        for file in &export.files {
            let path = root.join(&file.relative_path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            write_decomposed_file(file, &path, true, None, &setup.p4k).unwrap();
        }
        root
    };
    export("app-socpak", false);
    assert_same_as_cli(&setup, "socpak", &export("app-socpak-animations", true));
}
