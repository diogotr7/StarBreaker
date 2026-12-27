//! Path-aware glob matching for the archive and DataCore CLI filters.

use std::borrow::Cow;

use crate::error::{CliError, Result};

/// Bound the extra work done for each candidate path after a legacy miss.
const MAX_PATH_CHOICES: usize = 32;

/// A normalized glob with additional component matching for standalone `**`.
pub(crate) struct PathGlob {
    pattern: String,
    negated: bool,
    choices: Vec<Vec<String>>,
}

impl PathGlob {
    pub(crate) fn new(pattern: &str) -> Result<Self> {
        let normalized = pattern.replace('\\', "/");
        let plain = normalized.trim_start_matches('!');
        let negated = (normalized.len() - plain.len()) % 2 != 0;
        let choices = if plain.split('/').any(|part| part == "**") {
            path_choices(plain)?
        } else {
            Vec::new()
        };
        let choices = choices
            .into_iter()
            .map(|choice| {
                choice
                    .split('/')
                    .map(|part| {
                        // Only the beginning of the whole path can negate it.
                        if part.starts_with('!') {
                            format!(r"\{part}")
                        } else {
                            part.to_owned()
                        }
                    })
                    .collect()
            })
            .collect();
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
        self.choices
            .iter()
            .any(|choice| matches_parts(choice, &parts))
            != self.negated
    }
}

/// Split only brace groups that span components. Leave their local counterparts
/// to the component matcher, and bound the work before allocating each split.
fn path_choices(pattern: &str) -> Result<Vec<String>> {
    let mut pending = vec![pattern.to_owned()];
    let mut choices = Vec::new();
    while let Some(pattern) = pending.pop() {
        if let Some((before, alternatives, after)) = spanning_brace(&pattern) {
            if choices.len() + pending.len() + alternatives.len() > MAX_PATH_CHOICES {
                return Err(CliError::InvalidInput(format!(
                    "filter has more than {MAX_PATH_CHOICES} path alternatives from brace groups that span directories; use smaller filters"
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

fn spanning_brace(pattern: &str) -> Option<(&str, Vec<&str>, &str)> {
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
                    if pattern[open + 1..at].contains('/') {
                        alternatives.push(&pattern[start..at]);
                        return Some((&pattern[..open], alternatives, &pattern[at + 1..]));
                    }
                    depth = 0;
                    alternatives.clear();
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

    #[test]
    fn component_braces_do_not_multiply_path_choices() {
        let pattern = format!("**/{}", "{a,b}".repeat(30));
        let glob = PathGlob::new(&pattern).unwrap();
        assert_eq!(glob.choices.len(), 1);
        assert!(glob.matches(&format!("dir/{}", "a".repeat(30))));
    }

    #[test]
    fn only_braces_spanning_a_slash_are_expanded() {
        let pattern = "**/{a/b,c/d}/{p,q}*_x";
        assert_eq!(
            path_choices(pattern).unwrap(),
            ["**/c/d/{p,q}*_x", "**/a/b/{p,q}*_x"],
        );
    }

    #[test]
    fn too_many_spanning_choices_give_a_filter_error() {
        let pattern = format!("**/{}", "{a/b,c/d}/".repeat(6));
        let error = PathGlob::new(&pattern).err().unwrap().to_string();
        assert!(error.contains("more than 32 path alternatives"), "{error}");
    }

    #[test]
    fn an_unclosed_class_leaves_later_braces_visible() {
        assert_eq!(
            spanning_brace("**/[open/{a/b,c/d}.xml"),
            Some(("**/[open/", vec!["a/b", "c/d"], ".xml")),
        );
    }
}
