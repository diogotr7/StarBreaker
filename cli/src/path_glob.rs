//! Path-aware glob matching for the archive and DataCore CLI filters.

/// A compiled glob. Ordinary patterns stay within one path component.
pub(crate) struct PathGlob {
    negated: bool,
    choices: Vec<Vec<String>>,
}

impl PathGlob {
    pub(crate) fn new(pattern: &str) -> Self {
        let normalized = pattern.replace('\\', "/");
        let plain = normalized.trim_start_matches('!');
        let choices = brace_choices(plain)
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
        Self {
            negated: (normalized.len() - plain.len()) % 2 != 0,
            choices,
        }
    }

    pub(crate) fn matches(&self, name: &str) -> bool {
        let parts: Vec<_> = name.split(['/', '\\']).collect();
        self.choices
            .iter()
            .any(|choice| matches_parts(choice, &parts))
            != self.negated
    }
}

/// Expand choices before splitting the path; a choice may span directories.
fn brace_choices(pattern: &str) -> Vec<String> {
    let (mut depth, mut open, mut start) = (0, 0, 0);
    let mut alternatives = Vec::new();
    let mut in_class = false;
    for (at, ch) in pattern.char_indices() {
        if ch == '[' {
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
                    return alternatives
                        .iter()
                        .flat_map(|part| {
                            brace_choices(&format!(
                                "{}{part}{}",
                                &pattern[..open],
                                &pattern[at + 1..]
                            ))
                        })
                        .collect();
                }
                '}' if depth > 1 => depth -= 1,
                _ => {}
            }
        }
    }
    vec![pattern.to_owned()]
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
