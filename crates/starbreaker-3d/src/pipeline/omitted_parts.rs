//! Interior parts the export leaves out by name: `is_omitted_part`.
//!
//! An exception to the no-hard-coding rule, for a part the game does not show
//! although its files place it like any other. A part joins `OMITTED_PARTS` only
//! after a search for the game's own rule failed, with the reason beside it. If
//! the rule is found, use the rule and delete the entry.

use super::datacore_path_to_p4k;

/// Full `Data.p4k` paths.
const OMITTED_PARTS: &[&str] = &[
    // The game shows a flat floor with hatches behind the seat of the Mustang Gamma,
    // Delta and Omega. This engine block is the only part of the interior container
    // `base_int_body_main`, and it stands on that floor inside the cabin. Its draw
    // flags are those of the cockpit, and its place agrees with the mounting points.
    // No rule that hides it was found (WOR-3681; choice of WOR-3693).
    r"Data\Objects\Spaceships\Ships\CNOU\Mustang\CNOU_Mustang_Cockpit_Engine.cgf",
];

/// Whether the export leaves out the interior geometry `cgf_path`.
pub(super) fn is_omitted_part(cgf_path: &str) -> bool {
    let path = datacore_path_to_p4k(cgf_path);
    OMITTED_PARTS.iter().any(|part| part.eq_ignore_ascii_case(&path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_listed_part_is_omitted() {
        let folder = "objects/spaceships/ships/cnou/mustang";
        assert!(is_omitted_part(&format!("{folder}/cnou_mustang_cockpit_engine.cgf")));
        assert!(!is_omitted_part(&format!("{folder}/cnou_mustang_cockpit.cgf")));
        assert!(!is_omitted_part("objects/other/cnou_mustang_cockpit_engine.cgf"));
    }

    /// Live data (skips without `Data.p4k`): the archive has each listed part, and
    /// the Mustang container that places the engine exports without it.
    #[test]
    fn live_mustang_cabin_has_no_engine_block() {
        let Ok(p4k) = starbreaker_p4k::open_p4k() else { return };
        for part in OMITTED_PARTS {
            assert!(p4k.entry_case_insensitive(part).is_some(), "not in the archive: {part}");
        }
        let dcb = p4k.read_file(r"Data\Game2.dcb").unwrap();
        let db = starbreaker_datacore::database::Database::from_bytes(&dcb).unwrap();
        let identity = glam::Mat4::IDENTITY.to_cols_array_2d();
        let path = r"ObjectContainers\Ships\CNOU\Mustang\base_int_body_main.socpak";
        let payload =
            crate::socpak::load_interior_from_socpak(&p4k, path, identity, identity, &[]).unwrap();
        let is_engine = |path: &str| path.to_ascii_lowercase().contains("cockpit_engine");
        assert!(payload.meshes.iter().any(|mesh| is_engine(&mesh.cgf_path)));
        let mut lights = crate::socpak::light_component::LightResolver::new(&db);
        let loaded =
            super::super::build_interiors_from_payloads(&db, &p4k, &[payload], false, 0, &mut lights);
        let left: Vec<_> = loaded.unique_cgfs.iter().map(|entry| &entry.cgf_path).collect();
        assert!(!left.iter().any(|path| is_engine(path)), "{left:?}");
        assert!(loaded.containers.iter().all(|container| container.placements.is_empty()));
    }
}
