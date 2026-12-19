//! Expand object-like macros in public-parameter initializers. Expansion
//! uses the definitions active at the declaration and rejects macro cycles;
//! the defaults reader still decides which numeric forms it can parse.

use std::collections::{HashMap, HashSet};

pub(super) fn expand(text: &str, defines: &HashMap<String, String>) -> Option<String> {
    expand_inner(text, defines, &mut HashSet::new())
}

fn expand_inner(text: &str, defines: &HashMap<String, String>, visiting: &mut HashSet<String>) -> Option<String> {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let number = c.is_ascii_digit() || (c == '.' && chars.peek().is_some_and(char::is_ascii_digit));
        if !c.is_ascii_alphanumeric() && c != '_' && !number {
            out.push(c);
            continue;
        }
        let mut word = String::from(c);
        while let Some(&next) = chars.peek().filter(|c| c.is_ascii_alphanumeric() || **c == '_' || (number && **c == '.')) {
            word.push(next);
            chars.next();
        }
        // A number's exponent or suffix is part of its token, not a macro.
        if !number && let Some(value) = defines.get(&word) {
            if !visiting.insert(word.clone()) {
                return None;
            }
            out.push_str(&expand_inner(value, defines, visiting)?);
            visiting.remove(&word);
        } else {
            out.push_str(&word);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macro_names_do_not_replace_numeric_suffixes() {
        let defines = HashMap::from([("f".into(), "19".into()), ("e".into(), "23".into())]);
        assert_eq!(expand("1.f, 2e-3, .5f", &defines).as_deref(), Some("1.f, 2e-3, .5f"));
    }
}
