//! Path-aware glob matching for the archive and DataCore CLI filters.
//! `PathGlob::new` expands brace alternatives once, and `PathGlob::matches`
//! retries whole-path misses using `matches_parts` for standalone globstars.

use std::borrow::Cow;

use crate::error::{CliError, Result};

/// Bound the extra work done for each candidate path after a legacy miss.
const MAX_PATH_CHOICES: usize = 1024;

/// A normalized glob with additional component matching for standalone `**`.
pub(crate) struct PathGlob {
    pattern: String,
    negated: bool,
    choices: Vec<PathChoice>,
}

enum PathChoice {
    Whole(String),
    Recursive(Vec<String>),
}

impl PathGlob {
    pub(crate) fn new(pattern: &str) -> Result<Self> {
        let normalized = pattern.replace('\\', "/");
        let plain = normalized.trim_start_matches('!');
        let negated = (normalized.len() - plain.len()) % 2 != 0;
        let choices = if plain.contains("**") {
            path_choices(plain)?
                .into_iter()
                .filter_map(|choice| {
                    if choice.split('/').any(|part| part == "**") {
                        Some(PathChoice::Recursive(
                            choice.split('/').map(literal_bang).collect(),
                        ))
                    } else if choice != plain {
                        Some(PathChoice::Whole(literal_bang(&choice)))
                    } else {
                        None
                    }
                })
                .collect()
        } else {
            Vec::new()
        };
        Ok(Self {
            pattern: normalized,
            negated,
            choices,
        })
    }

    pub(crate) fn matches(&self, name: &str) -> bool {
        let name = if name.contains('\\') {
            Cow::Owned(name.replace('\\', "/"))
        } else {
            Cow::Borrowed(name)
        };
        // Keep the whole-path matcher's syntax, including attached globstars.
        // Retry only when it has not found the underlying positive match.
        let legacy = glob_match::glob_match(&self.pattern, &name);
        if self.choices.is_empty() || legacy != self.negated {
            return legacy;
        }

        let parts: Vec<_> = name.split('/').collect();
        self.choices.iter().any(|choice| match choice {
            PathChoice::Whole(pattern) => glob_match::glob_match(pattern, &name),
            PathChoice::Recursive(pattern) => matches_parts(pattern, &parts),
        }) != self.negated
    }
}

/// A bang exposed by splitting or expanding a pattern is a literal.
fn literal_bang(pattern: &str) -> String {
    if pattern.starts_with('!') {
        format!(r"\{pattern}")
    } else {
        pattern.to_owned()
    }
}

/// Expand complete brace groups, bounding the work before allocating each split.
fn path_choices(pattern: &str) -> Result<Vec<String>> {
    let mut pending = vec![pattern.to_owned()];
    let mut choices = Vec::new();
    while let Some(pattern) = pending.pop() {
        if let Some((before, alternatives, after)) = brace_group(&pattern) {
            if choices.len() + pending.len() + alternatives.len() > MAX_PATH_CHOICES {
                return Err(CliError::InvalidInput(format!(
                    "filter containing ** expands to more than {MAX_PATH_CHOICES} brace alternatives; use smaller filters"
                )));
            }
            pending.extend(
                alternatives
                    .into_iter()
                    .map(|part| format!("{before}{part}{after}")),
            );
        } else {
            choices.push(pattern);
        }
    }
    Ok(choices)
}

fn brace_group(pattern: &str) -> Option<(&str, Vec<&str>, &str)> {
    let (mut depth, mut open, mut start) = (0, 0, 0);
    let mut alternatives = Vec::new();
    let mut in_class = false;
    for (at, ch) in pattern.char_indices() {
        if ch == '/' {
            // A class cannot carry over to another component.
            in_class = false;
        } else if ch == '[' {
            in_class = true;
        } else if ch == ']' {
            in_class = false;
        } else if !in_class {
            match ch {
                '{' => {
                    if depth == 0 {
                        open = at;
                        start = at + 1;
                    }
                    depth += 1;
                }
                ',' if depth == 1 => {
                    alternatives.push(&pattern[start..at]);
                    start = at + 1;
                }
                '}' if depth == 1 => {
                    alternatives.push(&pattern[start..at]);
                    return Some((&pattern[..open], alternatives, &pattern[at + 1..]));
                }
                '}' if depth > 1 => depth -= 1,
                _ => {}
            }
        }
    }
    None
}

/// Match whole components, retrying from the latest recursive wildcard on a miss.
fn matches_parts(pattern: &[String], name: &[&str]) -> bool {
    let (mut part, mut component) = (0, 0);
    let mut retry = None;
    while component < name.len() {
        match pattern.get(part) {
            Some(glob) if glob == "**" => {
                part += 1;
                if part == pattern.len() {
                    return true;
                }
                retry = Some((part, component));
            }
            Some(glob) if glob_match::glob_match(glob, name[component]) => {
                part += 1;
                component += 1;
            }
            _ => {
                let Some((after_star, previous_component)) = retry else {
                    return false;
                };
                part = after_star;
                component = previous_component + 1;
                retry = Some((part, component));
            }
        }
    }
    part == pattern.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::matches_filter;

    #[test]
    fn brace_globstars_match_on_either_side_of_negation() {
        let cases = [
            (
                "{**/*_x,other/path}",
                "alpha/alpha/c_x",
                "other/path",
                "a_b/c_y",
            ),
            (
                "Data/{assets/**,levels/one}/*_x",
                "Data/assets/alpha/alpha/c_x",
                "Data/levels/one/c_x",
                "Data/levels/two/c_x",
            ),
            (
                "Data/{a/b/,}**/*_x",
                "Data/a/b/alpha/alpha/c_x",
                "Data/a_b/c_x",
                "Elsewhere/a_b/c_x",
            ),
            ("{**,other}/*_x", "alpha/alpha/c_x", "other/c_x", "a_b/c_y"),
            (
                "Data/{assets/{**,flat},levels/one}/*_x",
                "Data/assets/a_b/c_x",
                "Data/assets/flat/c_x",
                "Data/levels/two/c_x",
            ),
        ];
        let mut mismatches = Vec::new();
        for (pattern, recursive_hit, other_hit, miss) in cases {
            for negated in [false, true] {
                let pattern = if negated {
                    format!("!{pattern}")
                } else {
                    pattern.to_owned()
                };
                let glob = PathGlob::new(&pattern).unwrap();
                for (name, positive) in [(recursive_hit, true), (other_hit, true), (miss, false)] {
                    if matches_filter(name, Some(&glob), None) != (positive != negated) {
                        mismatches.push((pattern.clone(), name));
                    }
                }
            }
        }
        assert!(mismatches.is_empty(), "unexpected results: {mismatches:?}");
    }

    #[test]
    fn a_globstar_in_braces_counts_toward_the_expansion_limit() {
        let alternatives: Vec<_> = (0..1024).map(|i| format!("dir{i}")).collect();
        let allowed =
            PathGlob::new(&format!("{{**,{}}}/*_x", alternatives[..1023].join(","))).unwrap();
        assert!(matches_filter("a_b/c_x", Some(&allowed), None));
    }

    #[test]
    fn too_many_brace_alternatives_are_rejected_even_when_negated() {
        let alternatives: Vec<_> = (0..1024).map(|i| format!("dir{i}")).collect();
        for prefix in ["", "!"] {
            let pattern = format!("{prefix}{{**,{}}}/*_x", alternatives.join(","));
            let error = PathGlob::new(&pattern).err().expect("1025 alternatives");
            assert!(error.to_string().contains("1024"), "{error}");
        }
    }

    #[test]
    fn braces_without_globstars_keep_legacy_matching_above_32_choices() {
        let choices: Vec<_> = (0..40).map(|i| format!("dir{i}")).collect();
        let pattern = format!("Data/{{{}}}/*_x", choices.join(","));
        let glob = PathGlob::new(&pattern).unwrap();
        for name in ["Data/dir39/c_x", "Data/dir40/c_x", "Data/dir39/a_b/c_x"] {
            assert_eq!(
                matches_filter(name, Some(&glob), None),
                glob_match::glob_match(&pattern, name),
                "{name}"
            );
        }
        assert!(matches_filter("Data/dir39/c_x", Some(&glob), None));
    }

    #[test]
    fn a_product_of_many_small_groups_is_bounded() {
        let pattern = format!("**/{}", "{a,b}".repeat(30));
        let error = PathGlob::new(&pattern)
            .err()
            .expect("too many alternatives");
        assert!(error.to_string().contains("1024"), "{error}");
    }

    #[test]
    fn braces_inside_and_across_components_are_expanded() {
        let pattern = "**/{a/b,c/d}/{p,q}*_x";
        assert_eq!(
            path_choices(pattern).unwrap(),
            ["**/c/d/q*_x", "**/c/d/p*_x", "**/a/b/q*_x", "**/a/b/p*_x"],
        );
    }

    #[test]
    fn too_many_spanning_choices_give_a_filter_error() {
        let pattern = format!("**/{}", "{a/b,c/d}/".repeat(11));
        let error = PathGlob::new(&pattern).err().unwrap().to_string();
        assert!(
            error.contains("more than 1024 brace alternatives"),
            "{error}"
        );
    }

    #[test]
    fn an_unclosed_class_leaves_later_braces_visible() {
        assert_eq!(
            brace_group("**/[open/{a/b,c/d}.xml"),
            Some(("**/[open/", vec!["a/b", "c/d"], ".xml")),
        );
    }
}
