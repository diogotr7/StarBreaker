//! The link file the app writes into an installed Blender add-on (WOR-1674,
//! plan old step C5): `app_link.json` with the `starbreaker` program that
//! came with the app and the `Data.p4k` the app has open. The add-on copies
//! each path into its preference when that preference is empty
//! (`blender_addon/starbreaker_addon/character/app_link.py`).
//!
//! [`write_link`] writes it; [`bundled_program`] finds the program beside
//! the app's own executable, where the installer puts the Tauri `externalBin`
//! sidecar (WOR-1748, `app/src-tauri/tauri.sidecar.conf.json`);
//! [`stable_program`] copies it out of an AppImage's temporary mount. A path
//! that is not known is left out.

use std::path::{Path, PathBuf};

/// The link file's name in the add-on folder (as `app_link.LINK_FILE`).
pub const LINK_FILE: &str = "app_link.json";

/// The sidecar's file name: the `starbreaker` CLI as the installer ships it.
/// Not `starbreaker`: Windows ignores case, and the bundled app is
/// `StarBreaker.exe` (`productName`), so the two would be one file.
pub const SIDECAR: &str = if cfg!(windows) { "starbreaker-cli.exe" } else { "starbreaker-cli" };

/// The `starbreaker` program beside `exe` (the app's executable), if there.
pub fn bundled_program(exe: &Path) -> Option<PathBuf> {
    let program = exe.with_file_name(SIDECAR);
    program.is_file().then_some(program)
}

/// A path to `program` that stays after the app closes. An AppImage runs from
/// a temporary mount (`appimage` is set), so the program is copied into
/// `stable_dir` (through a temporary name, so a copy Blender is running is
/// replaced, not written into); otherwise `program` itself.
pub fn stable_program(program: &Path, appimage: bool, stable_dir: &Path) -> std::io::Result<PathBuf> {
    if !appimage {
        return Ok(program.to_path_buf());
    }
    std::fs::create_dir_all(stable_dir)?;
    let copy = stable_dir.join(SIDECAR);
    let partial = stable_dir.join(format!("{SIDECAR}.partial"));
    std::fs::copy(program, &partial)?;
    std::fs::rename(&partial, &copy)?;
    Ok(copy)
}

/// Write the link file into `addon_dir`. Returns the names written.
pub fn write_link(addon_dir: &Path, program: Option<&Path>, data_p4k: Option<&Path>) -> std::io::Result<Vec<&'static str>> {
    let mut link = serde_json::Map::new();
    for (key, path) in [("starbreaker_program", program), ("data_p4k", data_p4k)] {
        if let Some(path) = path {
            link.insert(key.into(), path.display().to_string().into());
        }
    }
    let names = ["starbreaker_program", "data_p4k"].into_iter().filter(|k| link.contains_key(*k)).collect();
    std::fs::write(addon_dir.join(LINK_FILE), serde_json::to_vec_pretty(&link).expect("serialize link"))?;
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_link_names_the_known_paths_only() {
        let dir = std::env::temp_dir().join(format!("sb-wor1674-link-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let written = write_link(&dir, None, Some(Path::new("/synthetic/Data.p4k"))).unwrap();
        assert_eq!(written, ["data_p4k"]);
        let link: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join(LINK_FILE)).unwrap()).unwrap();
        assert_eq!(link, serde_json::json!({"data_p4k": "/synthetic/Data.p4k"}));
        let exe = dir.join("app-synthetic");
        assert_eq!(bundled_program(&exe), None, "no program beside the app");
        let program = exe.with_file_name(SIDECAR);
        std::fs::write(&program, b"synthetic").unwrap();
        assert_eq!(bundled_program(&exe), Some(program.clone()));
        write_link(&dir, Some(&program), None).unwrap();
        let link: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join(LINK_FILE)).unwrap()).unwrap();
        assert_eq!(link["starbreaker_program"], program.display().to_string());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_appimage_program_is_copied_out_of_its_mount() {
        let dir = std::env::temp_dir().join(format!("sb-wor1748-stable-{}", std::process::id()));
        let mount = dir.join("mount");
        std::fs::create_dir_all(&mount).unwrap();
        let program = mount.join(SIDECAR);
        std::fs::write(&program, b"synthetic v1").unwrap();
        let stable = dir.join("stable");
        assert_eq!(stable_program(&program, false, &stable).unwrap(), program, "an installed program stays put");
        assert!(!stable.exists());
        let copy = stable_program(&program, true, &stable).unwrap();
        assert_eq!(copy, stable.join(SIDECAR));
        assert_eq!(std::fs::read(&copy).unwrap(), b"synthetic v1");
        std::fs::write(&program, b"synthetic v2").unwrap();
        stable_program(&program, true, &stable).unwrap();
        assert_eq!(std::fs::read(&copy).unwrap(), b"synthetic v2", "a new app version replaces the copy");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
