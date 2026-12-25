//! The palettes of one package, and the palette of a surface: [`Palettes`].
//!
//! [`Palettes::resolve`] is the port of `resolved_palette_id` in the add-on's `palette.py`, with
//! the search for a palette with a similar name. It takes the paint of the ship as an input, so
//! the same rule serves the equipped paint and each other one.

use serde_json::{Map, Value};

/// The game's neutral palette. A package from before the `no_palette_default` role can hold it
/// with no role. It is no ship's paint, so it never matches by a similar name.
const NEUTRAL_PALETTE: &str = "palette/default";
/// The record for a surface with no palette.
const NO_PALETTE_ROLE: &str = "no_palette_default";
/// Records that are no paint: found by their exact ID only.
const EXACT_ID_ONLY_ROLES: [&str; 2] = ["material_default", NO_PALETTE_ROLE];

/// The records of `palettes.json`, in its order.
#[derive(Default)]
pub(super) struct Palettes {
    records: Vec<(String, Map<String, Value>)>,
    /// The palette of the package root: the paint that the ship has in the export.
    equipped: Option<String>,
}

impl Palettes {
    /// `manifest`: `palettes.json`. `equipped`: `root_entity.palette_id` of `scene.json`.
    pub(super) fn read(manifest: &Value, equipped: Option<&str>) -> Option<Self> {
        let records = manifest.get("palettes")?.as_array()?.iter().filter_map(|palette| {
            let palette = palette.as_object()?;
            Some((palette.get("id")?.as_str()?.to_string(), palette.clone()))
        });
        Some(Self { records: records.collect(), equipped: equipped.filter(|id| !id.is_empty()).map(str::to_string) })
    }

    pub(super) fn equipped(&self) -> Option<&str> {
        self.equipped.as_deref()
    }

    pub(super) fn get(&self, id: &str) -> Option<&Map<String, Value>> {
        self.find(id).map(|(_, record)| record)
    }

    fn find(&self, id: &str) -> Option<(&str, &Map<String, Value>)> {
        self.records.iter().find(|(palette, _)| palette == id).map(|(id, record)| (&**id, record))
    }

    /// The palette of a surface that asks for `request`, on a ship with the paint `paint`.
    /// `None`: the package has no palette for it.
    pub(super) fn resolve(&self, request: Option<&str>, paint: Option<&str>) -> Option<&str> {
        for request in [request, paint].into_iter().flatten().filter(|id| !id.is_empty()) {
            for candidate in candidates(request) {
                let exact = self.find(&candidate).filter(|(_, record)| candidate == request || !is_exact_id_only(record));
                if let Some((id, _)) = exact {
                    return Some(id);
                }
                if let Some(alias) = self.similar(&candidate) {
                    return Some(alias);
                }
            }
        }
        self.default()
    }

    /// The ship's own palette, else the game's palette for "no palette" (`default_palette_id`).
    fn default(&self) -> Option<&str> {
        let own = self.equipped().and_then(|id| self.find(id)).filter(|(_, record)| !is_exact_id_only(record));
        own.map(|(id, _)| id).or_else(|| {
            let default = self.records.iter().find(|(_, record)| role(record) == Some(NO_PALETTE_ROLE));
            default.map(|(id, _)| &**id)
        })
    }

    /// The palette whose name is most similar to `candidate` (`_resolve_palette_alias`).
    fn similar(&self, candidate: &str) -> Option<&str> {
        let paints = self.records.iter().filter(|(id, record)| id != NEUTRAL_PALETTE && !is_exact_id_only(record));
        paints.filter_map(|(id, record)| similarity(candidate, id, record)).max().map(|(_, _, _, id)| id)
    }
}

fn role(record: &Map<String, Value>) -> Option<&str> {
    record.get("role").and_then(Value::as_str)
}

fn is_exact_id_only(record: &Map<String, Value>) -> bool {
    role(record).is_some_and(|role| EXACT_ID_ONLY_ROLES.contains(&role))
}

/// The IDs that a request can mean, in order (`_palette_id_candidates`).
fn candidates(request: &str) -> Vec<String> {
    let mut ids = vec![request.to_string()];
    if let Some(suffix) = request.strip_prefix("paint/") {
        ids.push(format!("palette/{suffix}"));
        if let Some(name) = suffix.strip_prefix("paint_") {
            ids.push(format!("palette/{name}"));
        }
    }
    ids
}

/// The words of an ID after its first `/` (`_palette_identifier_tokens`).
fn words(id: &str) -> Vec<String> {
    let name = id.split_once('/').map_or(id, |(_, name)| name).to_lowercase();
    name.split('_').filter(|word| !word.is_empty()).map(str::to_string).collect()
}

/// How well the palette fits, highest best: the number of equal words, then the fewest words
/// that differ, then the shortest name, then the ID (`_palette_alias_match_score`).
fn similarity<'p>(candidate: &str, id: &'p str, record: &Map<String, Value>) -> Option<(usize, isize, isize, &'p str)> {
    let wanted = words(candidate);
    if wanted.len() < 2 {
        return None;
    }
    let source_name = record.get("source_name").and_then(Value::as_str);
    let names = [Some(id), source_name].into_iter().flatten().map(words).filter(|name| !name.is_empty());
    names
        .filter_map(|name| {
            let (smaller, larger) = if wanted.len() <= name.len() { (&wanted, &name) } else { (&name, &wanted) };
            let mut rest = larger.iter();
            let in_order = smaller.iter().all(|word| rest.any(|other| other == word));
            in_order.then(|| (smaller.len(), -(wanted.len().abs_diff(name.len()) as isize), -(name.len() as isize), id))
        })
        .max()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `blender_addon/tests/test_palette_resolution_parity.py` checks that these are the add-on's answers.
    #[test]
    fn a_request_gets_the_palette_that_the_add_on_gives_it() {
        let cases: Value = serde_json::from_str(include_str!("../../../tests/fixtures/palette_resolution.json")).unwrap();
        let mut seen = 0;
        for (name, package) in cases["packages"].as_object().unwrap() {
            let palettes = Palettes::read(package, package["equipped"].as_str()).unwrap();
            for case in package["cases"].as_array().unwrap() {
                let [request, paint, wanted] = [&case[0], &case[1], &case[2]].map(Value::as_str);
                assert_eq!(palettes.resolve(request, paint), wanted, "{name}: {case}");
                seen += 1;
            }
        }
        assert!(seen > 10);
    }
}
