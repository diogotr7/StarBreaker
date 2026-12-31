//! The app's ship, socpak and planet exports against the CLI's: the same files with the same bytes.
//!
//! The app gives the exporter no output root (`app_export_options`), so its shader graphs stay in memory; the
//! CLI gives one. Heavy: each test runs two exports, only when `SB_APP_EXPORT_COMPARE` (a scratch folder) and
//! `STARBREAKER_CLI` are set, with `SB_APP_EXPORT_ENTITY` (a record name), `SB_APP_EXPORT_SOCPAK` (text that
//! only one container path has, and that is its file name with no extension: it names the CLI's package) or
//! `SB_APP_EXPORT_BODIES` (ids of stars, planets and moons with commas between them) or `SB_APP_EXPORT_AREA`
//! (`<body>,<latitude>,<longitude>,<width in km>,<detail in m>`, and `,<ground cover in km>` for all its objects).
//!
//! One difference is known: the export stamp records the output root, which only the CLI has.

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

/// The CLI options that match [`options`].
fn cli_options() -> [String; 8] {
    ["--kind", "decomposed", "--materials", "all", "--lod", &LOD.to_string(), "--mip", &MIP.to_string()].map(str::to_owned)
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

/// Run the CLI's `<command> export <name>` for each of `names` and compare its export root with the app's.
fn assert_same_as_cli(setup: &Setup, command: &str, names: &[&str], options: &[&str], app_root: &Path) {
    let cli_root = setup.work.join(format!("cli-{command}"));
    for name in names {
        let status = std::process::Command::new(&setup.cli)
            .args([command, "export", name])
            .arg(&cli_root)
            .args(options)
            .arg("--p4k")
            .arg(&setup.p4k_path)
            .status()
            .unwrap();
        assert!(status.success(), "{command} export {name}");
    }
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
    assert_same_as_cli(&setup, "entity", &[&setup.name], &cli_options().each_ref().map(String::as_str), &root);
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
    let root = setup.work.join("app-socpak");
    let request = SocpakExportRequest {
        socpak_paths: paths.clone(),
        output_dir: root.display().to_string(),
        lod: LOD,
        mip: MIP,
        material_mode: "all".into(),
        include_lights: true,
        overwrite_existing_assets: true,
        include_nodraw: false,
        socpak_path_filter: None,
    };
    let export = starbreaker_3d::socpaks_to_decomposed_blend_reusing_assets(
        &db,
        &setup.p4k,
        &paths,
        &socpak_export_name(&paths[0]),
        &socpak_export_options(&request),
        None,
        Some(&|_: &str| None),
        &mut |_| {},
    )
    .unwrap();
    std::fs::create_dir_all(&root).unwrap();
    for file in &export.files {
        write_decomposed_file(file, &root, true, None, &setup.p4k).unwrap();
    }
    assert_same_as_cli(&setup, "socpak", &[&setup.name], &cli_options().each_ref().map(String::as_str), &root);
}

#[test]
fn the_app_planet_export_is_the_cli_export() {
    let Some(setup) = setup("SB_APP_EXPORT_BODIES") else { return };
    let db = starbreaker_datacore::database::Database::from_bytes(&setup.dcb).unwrap();
    let ids: Vec<&str> = setup.name.split(',').collect();
    let root = setup.work.join("app-planet");
    let bodies: Vec<_> = ids.iter().map(|id| crate::planet_commands::BodyExport { id: (*id).to_owned(), area: None }).collect();
    let done = crate::planet_commands::export_bodies(&setup.p4k, &db, &bodies, &root, &AtomicBool::new(false), &|_| {});
    assert_eq!((done.exported, done.errors), (ids.iter().map(|id| (*id).to_owned()).collect(), Vec::new()));
    assert_same_as_cli(&setup, "planet", &ids, &[], &root);
}

#[test]
fn the_app_area_export_is_the_cli_export() {
    let Some(setup) = setup("SB_APP_EXPORT_AREA") else { return };
    let db = starbreaker_datacore::database::Database::from_bytes(&setup.dcb).unwrap();
    let parts: Vec<_> = setup.name.split(',').collect();
    let [id, latitude, longitude, width, detail] = parts[..5].try_into().unwrap();
    let cover = parts.get(5).copied();
    let number = |text: &str| text.parse::<f64>().unwrap();
    let objects = cover.map_or_else(Default::default, |cover| {
        starbreaker_3d::planet::ObjectChoice { rocks: true, trees: true, plants: true, ground_cover_width: Some(number(cover) * 1000.0) }
    });
    let area = crate::planet_area_commands::AreaChoice {
        latitude: number(latitude), longitude: number(longitude), width: number(width) * 1000.0, detail: Some(number(detail)), objects,
    };
    let bodies = [crate::planet_commands::BodyExport { id: id.to_owned(), area: Some(area) }];
    let root = setup.work.join("app-area");
    let done = crate::planet_commands::export_bodies(&setup.p4k, &db, &bodies, &root, &AtomicBool::new(false), &|_| {});
    assert_eq!((done.exported, done.errors), (vec![id.to_owned()], Vec::new()));
    let place = format!("--at={latitude},{longitude}");
    let mut options = vec![place.as_str(), "--width", width, "--detail", detail];
    if let Some(cover) = cover {
        options.extend(["--objects", "rocks,trees,plants", "--ground-cover-width", cover]);
    }
    assert_same_as_cli(&setup, "planet", &[id], &options, &root);
}
