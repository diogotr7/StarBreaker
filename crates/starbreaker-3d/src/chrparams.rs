//! Reader for `.chrparams` (Cry character params) — a CryXmlB file that maps
//! animation event names (e.g. `landing_gear_extend`) to clip filenames inside
//! a tracks-database (`.dba`).
//!
//! ## Structure
//! ```xml
//! <Params>
//!   <AnimationList>
//!     <Animation name="#filepath" path="Animations/Spaceships/Ships/RSI/Scorpius"/>
//!     <Animation name="$TracksDatabase" path="Animations/Spaceships/Ships/RSI/Scorpius.dba"/>
//!     <Animation name="landing_gear_extend" path="rsi_Scorpius_lg_deploy_r.caf"/>
//!     <Animation name="landing_gear_compress" path="rsi_Scorpius_lg_compress_r.caf"/>
//!   </AnimationList>
//! </Params>
//! ```
//!
//! - `#filepath` is a running directive: it sets the directory that the
//!   `path` of every entry declared after it is relative to, until the next
//!   `#filepath`. A file may carry several (typically a second one scoping a
//!   trailing wildcard rule), so the prefix is applied while reading — see
//!   [`ChrParams::from_entries`] — and never kept as one per-file value.
//! - `$TracksDatabase` / `$AnimEventDatabase` carry full engine paths to the
//!   `.dba` holding the keyframe data and to the `.animevents` file.
//! - All other entries map an event name (the key the engine binds to game
//!   logic) to a `.caf` path, which names one clip of the tracks database.
//! - Directive names compare case-insensitively (`#filePath`, `#Filepath`
//!   occur in shipped files).
//! - Wildcard entries (`<Animation name="*" path="*/*.caf"/>`) are search
//!   rules, not events: [`ChrParams::wildcard_rules`] keeps their paths under
//!   the `#filepath` in effect, and [`ChrParams::tracks_databases`] every
//!   `$TracksDatabase` (a character's list has several, most with
//!   wildcards). [`wildcard_match`] tests an archive path against one, with
//!   the engine's rule: a `*` directory matches any depth, none included.
//!
//! The rules were checked against every `.chrparams` / `.dba` pair of a
//! shipped archive: the path built this way names a clip of the declared
//! tracks database wherever any reading of the entry does.

use std::collections::{BTreeMap, HashMap, HashSet};

use starbreaker_cryxml::CryXml;

use crate::animation::matching::caf_path_key;
use crate::error::Error;

/// Parsed `.chrparams` document.
#[derive(Debug, Default, Clone)]
pub struct ChrParams {
    /// `$TracksDatabase` path (engine-relative, e.g. `Animations/.../Scorpius.dba`),
    /// or `None` if the chrparams uses standalone `.caf` files only.
    pub tracks_database: Option<String>,
    /// `$AnimEventDatabase` path (`.animevents`) when present.
    pub anim_event_database: Option<String>,
    /// Every `$TracksDatabase` path in declaration order (may hold
    /// wildcards, see [`wildcard_match`]).
    pub tracks_databases: Vec<String>,
    /// The paths of the wildcard entries (name with `*` or `?`), under the
    /// `#filepath` in effect, in declaration order
    /// (`Animations/Characters/Human/male_v7/*/*.caf`).
    pub wildcard_rules: Vec<String>,
    /// Animation event name → full engine `.caf` path (the declared `path`
    /// under the `#filepath` in effect at its declaration).
    /// Keeps the first declaration unless exactly one distinct path belongs
    /// exclusively to this alias.
    pub animations: BTreeMap<String, String>,
    /// Animation event name → all declared `.caf` paths (resolved like
    /// `animations`) in declaration order.
    ///
    /// Keeps every declaration, including paths shared with other aliases,
    /// so animation event metadata can still be matched to every variant.
    pub animation_paths: BTreeMap<String, Vec<String>>,
}

impl ChrParams {
    /// Parse a CryXmlB `.chrparams` blob.
    pub fn from_bytes(data: &[u8]) -> Result<Self, Error> {
        let xml = starbreaker_cryxml::from_bytes(data)
            .map_err(|e| Error::Other(format!("CryXml parse: {e:?}")))?;

        let mut entries: Vec<(&str, &str)> = Vec::new();
        Self::collect_entries(&xml, xml.root(), &mut entries);
        Ok(Self::from_entries(entries))
    }

    /// Build the document from its `<Animation name path>` entries in
    /// declaration order. Order matters: each event path is resolved against
    /// the `#filepath` declared most recently before it.
    pub fn from_entries<'a>(entries: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut out = ChrParams::default();
        let mut filepath: Option<&str> = None;
        for (name, path) in entries {
            if name.eq_ignore_ascii_case("#filepath") {
                filepath = Some(path);
            } else if name.eq_ignore_ascii_case("$TracksDatabase") {
                out.tracks_database = Some(path.to_string());
                out.tracks_databases.push(path.to_string());
            } else if name.eq_ignore_ascii_case("$AnimEventDatabase") {
                out.anim_event_database = Some(path.to_string());
            } else if name.contains(['*', '?']) {
                // Wildcard names declare search rules, not playable events.
                out.wildcard_rules.push(resolve_under(filepath, path));
            } else {
                out.record_animation_path(name, &resolve_under(filepath, path));
            }
        }
        out.resolve_duplicate_aliases();
        out
    }

    /// Repair duplicate aliases that also name another alias's clip.
    fn resolve_duplicate_aliases(&mut self) {
        if !self.animation_paths.values().any(|paths| paths.len() > 1) {
            return;
        }

        // A path claimed by several distinct aliases has no exclusive owner.
        let mut owners: HashMap<String, Option<&str>> = HashMap::new();
        for (alias, paths) in &self.animation_paths {
            for path in paths {
                let owner = owners.entry(caf_path_key(path)).or_insert(Some(alias));
                if *owner != Some(alias) {
                    *owner = None;
                }
            }
        }

        for (alias, paths) in self.animation_paths.iter().filter(|(_, paths)| paths.len() > 1) {
            let mut seen = HashSet::new();
            let mut exclusive = paths.iter().filter(|path| {
                let key = caf_path_key(path);
                owners.get(&key) == Some(&Some(alias.as_str())) && seen.insert(key)
            });
            if let (Some(chosen), None) = (exclusive.next(), exclusive.next()) {
                let selected = self.animations.get_mut(alias).expect("recorded alias");
                if selected != chosen {
                    log::debug!(
                        "Duplicate animation alias {alias:?}: selected {chosen:?} instead of {selected:?}"
                    );
                    selected.clone_from(chosen);
                }
            }
        }
    }

    fn collect_entries<'a>(
        xml: &'a CryXml,
        node: &'a starbreaker_cryxml::CryXmlNode,
        out: &mut Vec<(&'a str, &'a str)>,
    ) {
        if xml.node_tag(node).eq_ignore_ascii_case("Animation") {
            let mut name: Option<&str> = None;
            let mut path: Option<&str> = None;
            for (k, v) in xml.node_attributes(node) {
                match k {
                    "name" => name = Some(v),
                    "path" => path = Some(v),
                    _ => {}
                }
            }
            if let (Some(name), Some(path)) = (name, path) {
                out.push((name, path));
            }
        }
        for child in xml.node_children(node) {
            Self::collect_entries(xml, child, out);
        }
    }

    fn record_animation_path(&mut self, name: &str, path: &str) {
        let key = name.to_string();
        let value = path.to_string();
        self.animation_paths
            .entry(key.clone())
            .or_default()
            .push(value.clone());
        self.animations.entry(key).or_insert(value);
    }
}

/// `path` under the `#filepath` directory in effect, joined by exactly one separator, or as
/// given when no (or an empty)
/// `#filepath` is in effect.
fn resolve_under(filepath: Option<&str>, path: &str) -> String {
    match filepath {
        Some(dir) => match dir.trim_end_matches(['/', '\\']) {
            "" => path.to_string(),
            dir => format!("{dir}/{}", path.trim_start_matches(['/', '\\'])),
        },
        None => path.to_string(),
    }
}

/// Whether the archive path `path` matches the chrparams search pattern
/// `pattern` (both engine paths; `/` or `\\`, any case, no `Data/` prefix).
/// A directory component that is exactly `*` matches any number of
/// directories, none included (`dir/*/*.dba` is every `.dba` under `dir`, at
/// any depth); elsewhere `*` matches any run of characters and `?` one,
/// within one path component.
pub fn wildcard_match(pattern: &str, path: &str) -> bool {
    let lower = |s: &str| s.replace('\\', "/").to_ascii_lowercase();
    let (pattern, path) = (lower(pattern), lower(path));
    let p: Vec<&str> = pattern.split('/').filter(|s| !s.is_empty()).collect();
    let s: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    match_components(&p, &s)
}

fn match_components(pattern: &[&str], path: &[&str]) -> bool {
    match pattern.split_first() {
        None => path.is_empty(),
        Some((&"*", rest)) if !rest.is_empty() => (0..=path.len()).any(|skip| match_components(rest, &path[skip..])),
        Some((first, rest)) => path
            .split_first()
            .is_some_and(|(name, tail)| match_name(first.as_bytes(), name.as_bytes()) && match_components(rest, tail)),
    }
}

/// `*` / `?` glob of one path component.
fn match_name(pattern: &[u8], name: &[u8]) -> bool {
    match pattern.split_first() {
        None => name.is_empty(),
        Some((b'*', rest)) => (0..=name.len()).any(|skip| match_name(rest, &name[skip..])),
        Some((b'?', rest)) => !name.is_empty() && match_name(rest, &name[1..]),
        Some((c, rest)) => name.first() == Some(c) && match_name(rest, &name[1..]),
    }
}

/// Parse a `.animevents` file and extract per-animation hint labels.
///
/// Returns a map keyed by lowercase animation path (e.g.
/// `animations/.../canopy_open.caf`) with associated labels from attributes
/// such as `bone="..."` and `parameter="..."`.
pub fn parse_animevents_targets(data: &[u8]) -> Result<HashMap<String, Vec<String>>, Error> {
    let xml = starbreaker_cryxml::from_bytes(data)
        .map_err(|e| Error::Other(format!("CryXml parse: {e:?}")))?;

    let mut out: HashMap<String, Vec<String>> = HashMap::new();

    fn walk(
        xml: &CryXml,
        node: &starbreaker_cryxml::CryXmlNode,
        current_animation: Option<&str>,
        out: &mut HashMap<String, Vec<String>>,
    ) {
        let tag = xml.node_tag(node);
        let mut local_animation = current_animation;

        if tag.eq_ignore_ascii_case("animation") {
            let mut anim_name: Option<&str> = None;
            for (k, v) in xml.node_attributes(node) {
                if (k.eq_ignore_ascii_case("animation") || k.eq_ignore_ascii_case("name"))
                    && v.to_ascii_lowercase().ends_with(".caf")
                {
                    anim_name = Some(v);
                    break;
                }
            }
            if let Some(a) = anim_name {
                local_animation = Some(a);
            }
        }

        if let Some(anim_path) = local_animation {
            let key = anim_path.to_ascii_lowercase();
            for (k, v) in xml.node_attributes(node) {
                if (k.eq_ignore_ascii_case("bone") || k.eq_ignore_ascii_case("parameter"))
                    && !v.trim().is_empty()
                {
                    let entry = out.entry(key.clone()).or_default();
                    if !entry.iter().any(|existing| existing.eq_ignore_ascii_case(v)) {
                        entry.push(v.to_string());
                    }
                }
            }
        }

        for child in xml.node_children(node) {
            walk(xml, child, local_animation, out);
        }
    }

    walk(&xml, xml.root(), None, &mut out);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_scorpius_right_chrparams_if_available() {
        let path = "/tmp/sb_skin/Data/Objects/Spaceships/Ships/RSI/LandingGear/Scorpius/RSI_Scorpius_Landinggear_Right_CHR.chrparams";
        let Ok(bytes) = std::fs::read(path) else {
            eprintln!("SKIP: fixture not available: {path}");
            return;
        };
        let cp = ChrParams::from_bytes(&bytes).expect("parse");
        assert_eq!(
            cp.tracks_database.as_deref(),
            Some("Animations/Spaceships/Ships/RSI/Scorpius.dba")
        );
        assert!(cp.animations.contains_key("landing_gear_extend"));
        let resolved = cp.animations.get("landing_gear_extend").unwrap();
        assert!(resolved.ends_with("rsi_Scorpius_lg_deploy_r.caf"));
    }

    #[test]
    fn preserves_duplicate_animation_event_paths() {
        let parsed = ChrParams::from_entries([
            ("door_open", "synthetic/door_open_a.caf"),
            ("door_open", "synthetic/door_open_b.caf"),
        ]);

        assert_eq!(
            parsed.animations.get("door_open"),
            Some(&"synthetic/door_open_a.caf".to_string())
        );
        assert_eq!(
            parsed.animation_paths.get("door_open"),
            Some(&vec![
                "synthetic/door_open_a.caf".to_string(),
                "synthetic/door_open_b.caf".to_string()
            ])
        );
    }

    #[test]
    fn duplicate_alias_uses_the_only_path_unclaimed_by_other_aliases() {
        let shared = ("compress", "gear/compress.caf");
        let duplicates = [
            ("deploy", "Gear\\Compress.caf"),
            ("deploy", "gear/deploy.caf"),
            ("deploy", "GEAR\\DEPLOY.CAF"),
            ("*", "gear/deploy.caf"),
        ];
        for entries in [
            [shared].into_iter().chain(duplicates).collect::<Vec<_>>(),
            duplicates.into_iter().chain([shared]).collect(),
        ] {
            let parsed = ChrParams::from_entries(entries);
            assert_eq!(parsed.animations["deploy"], "gear/deploy.caf");
            assert_eq!(parsed.animations["compress"], shared.1);
            assert_eq!(parsed.animation_paths["deploy"].len(), 3);
        }
    }

    #[test]
    fn duplicate_alias_preserves_first_when_already_correct_or_ambiguous() {
        let first = ("deploy", "a.caf");
        let second = ("deploy", "b.caf");
        for other in [
            [("compress", "b.caf"), ("compress", "b.caf")],
            [("compress", "a.caf"), ("compress", "b.caf")],
            [("compress", "c.caf"), ("compress", "d.caf")],
        ] {
            let parsed = ChrParams::from_entries([first, second].into_iter().chain(other));
            assert_eq!(parsed.animations["deploy"], first.1);
            assert_eq!(parsed.animations["compress"], other[0].1);
        }
    }

    /// `#filepath` is a running directive: it applies to the entries declared
    /// after it, until the next `#filepath`. A later directive (here the one
    /// that scopes a wildcard rule) must not re-home the earlier events.
    #[test]
    fn filepath_applies_only_to_the_entries_that_follow_it() {
        let parsed = ChrParams::from_entries([
            ("#filepath", "Animations/Synthetic/ShipA"),
            ("$TracksDatabase", "Animations/Synthetic/ShipA.dba"),
            ("hatch_open", "hatch_open.caf"),
            ("#filepath", "Animations/Synthetic/Shared"),
            ("*", "*/*.caf"),
            ("hatch_close", "hatch_close.caf"),
        ]);

        assert_eq!(
            parsed.animations.get("hatch_open").map(String::as_str),
            Some("Animations/Synthetic/ShipA/hatch_open.caf")
        );
        assert_eq!(
            parsed.animations.get("hatch_close").map(String::as_str),
            Some("Animations/Synthetic/Shared/hatch_close.caf")
        );
        assert_eq!(
            parsed.animation_paths.get("hatch_open"),
            Some(&vec!["Animations/Synthetic/ShipA/hatch_open.caf".to_string()])
        );
    }

    /// Directive names are matched without regard to case (`#filePath`,
    /// `#Filepath` both occur in shipped files) and never become events.
    #[test]
    fn directive_names_are_case_insensitive() {
        let parsed = ChrParams::from_entries([
            ("#filePath", "animations/synthetic/turret"),
            ("$tracksdatabase", "animations/synthetic/turret.dba"),
            ("$ANIMEVENTDATABASE", "animations/synthetic/turret.animevents"),
            ("recoil", "turret_recoil.caf"),
        ]);

        assert_eq!(
            parsed.animations.get("recoil").map(String::as_str),
            Some("animations/synthetic/turret/turret_recoil.caf")
        );
        assert_eq!(parsed.animations.len(), 1, "directives are not events");
        assert_eq!(
            parsed.tracks_database.as_deref(),
            Some("animations/synthetic/turret.dba")
        );
        assert_eq!(
            parsed.anim_event_database.as_deref(),
            Some("animations/synthetic/turret.animevents")
        );
    }

    /// A `path` with sub-directories is still relative to the `#filepath` in
    /// effect; only entries declared before any `#filepath` are used as given.
    #[test]
    fn filepath_prefixes_paths_with_subdirectories() {
        let parsed = ChrParams::from_entries([
            ("panel_open", "Animations/Synthetic/Loose/panel_open.caf"),
            ("#filepath", "Animations/Synthetic/ShipB/"),
            ("gear_extend", "exterior/gear_extend.caf"),
        ]);

        assert_eq!(
            parsed.animations.get("panel_open").map(String::as_str),
            Some("Animations/Synthetic/Loose/panel_open.caf")
        );
        assert_eq!(
            parsed.animations.get("gear_extend").map(String::as_str),
            Some("Animations/Synthetic/ShipB/exterior/gear_extend.caf")
        );
    }

    /// A character's list: several `$TracksDatabase` patterns, and wildcard
    /// rules kept under their `#filepath` (not as events).
    #[test]
    fn wildcard_entries_are_rules_under_their_filepath() {
        let parsed = ChrParams::from_entries([
            ("$TracksDatabase", "Animations/Synthetic/Rig/*/*.dba"),
            ("$TracksDatabase", "Animations/Synthetic/Rig/persistent.dba"),
            ("#filepath", "Animations/Synthetic/Rig"),
            ("*", "*/*.caf"),
            ("*", "*/*.bspace"),
            ("#filepath", "Animations/Synthetic/Extra/"),
            ("*", "*/*.caf"),
        ]);
        assert_eq!(parsed.tracks_databases, ["Animations/Synthetic/Rig/*/*.dba", "Animations/Synthetic/Rig/persistent.dba"]);
        assert_eq!(
            parsed.wildcard_rules,
            ["Animations/Synthetic/Rig/*/*.caf", "Animations/Synthetic/Rig/*/*.bspace", "Animations/Synthetic/Extra/*/*.caf"]
        );
        assert!(parsed.animations.is_empty(), "wildcards are not events");
    }

    /// CryEngine: a `*` directory is any depth, the directory itself included.
    #[test]
    fn a_star_directory_matches_any_depth() {
        let rule = "Animations/Synthetic/Rig/*/*.dba";
        for path in [
            "Animations/Synthetic/Rig/top.dba",
            "animations/synthetic/rig/a/one.dba",
            "Animations\\Synthetic\\Rig\\a\\b\\c\\deep.DBA",
        ] {
            assert!(wildcard_match(rule, path), "{path}");
        }
        for path in [
            "Animations/Synthetic/Rig.dba",
            "Animations/Synthetic/Other/a/one.dba",
            "Animations/Synthetic/Rig/a/one.caf",
            "Animations/Synthetic/Rigs/one.dba",
        ] {
            assert!(!wildcard_match(rule, path), "{path}");
        }
        assert!(wildcard_match("a/b/x?_*.caf", "A/B/x1_walk.caf"));
        assert!(!wildcard_match("a/b/x?_*.caf", "a/b/x12_walk.caf"));
        assert!(!wildcard_match("a/*.caf", "a/b/walk.caf"), "a `*` in a name stays in its component");
        assert!(wildcard_match("a/one.caf", "A/ONE.caf"), "no wildcard: the path itself, any case");
    }

    #[test]
    fn filepath_and_path_join_with_exactly_one_separator() {
        let parsed = ChrParams::from_entries([
            ("#filepath", "Animations/Synthetic/ShipC\\"),
            ("door_open", "/door_open.caf"),
            ("door_close", "\\interior\\door_close.caf"),
            ("#filepath", ""),
            ("hatch_open", "Animations/Synthetic/ShipD/hatch_open.caf"),
        ]);

        assert_eq!(
            parsed.animations.get("door_open").map(String::as_str),
            Some("Animations/Synthetic/ShipC/door_open.caf")
        );
        assert_eq!(
            parsed.animations.get("door_close").map(String::as_str),
            Some("Animations/Synthetic/ShipC/interior\\door_close.caf")
        );
        assert_eq!(
            parsed.animations.get("hatch_open").map(String::as_str),
            Some("Animations/Synthetic/ShipD/hatch_open.caf")
        );
    }
}
