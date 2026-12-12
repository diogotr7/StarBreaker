//! The link file the app writes into an installed Blender add-on (WOR-1674,
//! plan old step C5): `app_link.json` with the `starbreaker` program that
//! came with the app and the `Data.p4k` the app has open. The add-on copies
//! each path into its preference when that preference is empty
//! (`blender_addon/starbreaker_addon/character/app_link.py`).
//!
//! [`write_link`] writes it; [`bundled_program`] finds the program beside
//! the app's own executable. A path that is not known is left out.

use std::path::{Path, PathBuf};

/// The link file's name in the add-on folder (as `app_link.LINK_FILE`).
pub const LINK_FILE: &str = "app_link.json";

/// The `starbreaker` program beside `exe` (the app's executable), if there.
pub fn bundled_program(exe: &Path) -> Option<PathBuf> {
    let name = if cfg!(windows) { "starbreaker.exe" } else { "starbreaker" };
    let program = exe.with_file_name(name);
    program.is_file().then_some(program)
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
        let program = exe.with_file_name(if cfg!(windows) { "starbreaker.exe" } else { "starbreaker" });
        std::fs::write(&program, b"synthetic").unwrap();
        assert_eq!(bundled_program(&exe), Some(program.clone()));
        write_link(&dir, Some(&program), None).unwrap();
        let link: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join(LINK_FILE)).unwrap()).unwrap();
        assert_eq!(link["starbreaker_program"], program.display().to_string());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
