//! Path conversion shared by archive-backed resource selection and export.

/// Resolve a DataCore resource path to its archive member path.
///
/// DataCore: `objects/ships/aegs/file.skin` (forward slashes, no prefix)
/// P4k:      `Data\Objects\Ships\AEGS\file.skin` (backslashes, `Data\` prefix)
///
/// Case mismatch is handled by `entry_case_insensitive` on the P4k side.
/// A slash in front (`/Objects/...`) names the root of the game data.
pub fn datacore_path_to_p4k(path: &str) -> String {
    let path = path.trim_start_matches(['/', '\\']);
    // Some DataCore paths already include a "Data/" prefix — strip it to avoid "Data\Data\".
    let clean = path
        .strip_prefix("Data/")
        .or_else(|| path.strip_prefix("data/"))
        .or_else(|| path.strip_prefix("Data\\"))
        .or_else(|| path.strip_prefix("data\\"))
        .unwrap_or(path);
    let clean = clean.replace('/', "\\");
    // A material names an engine asset from the engine folder
    // (`engineassets/textures/...`). The game data has engine assets only
    // under `Engine\EngineAssets\`, not under `Data\`.
    let first = clean.split('\\').next().unwrap_or_default();
    if first.eq_ignore_ascii_case("Engine") {
        clean
    } else if first.eq_ignore_ascii_case("EngineAssets") {
        format!("Engine\\{clean}")
    } else {
        format!("Data\\{clean}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Some geometry of the game names its material `/Objects/...`: from the root of the game data (WOR-4758).
    #[test]
    fn a_path_from_the_root_is_the_path_with_no_slash_in_front() {
        for (path, archive) in [
            ("/Objects/rock/a.mtl", "Data\\Objects\\rock\\a.mtl"),
            ("\\Objects\\rock\\a.mtl", "Data\\Objects\\rock\\a.mtl"),
            ("/Data/Objects/rock/a.mtl", "Data\\Objects\\rock\\a.mtl"),
            ("/engineassets/a.dds", "Engine\\engineassets\\a.dds"),
        ] {
            assert_eq!(datacore_path_to_p4k(path), archive);
        }
    }
}
