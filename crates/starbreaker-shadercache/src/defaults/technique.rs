//! The techniques of an effect and the render states of their passes:
//! `technique General <string Script = " TechniqueZ = ZPass; " …> { pass p0 {
//! PixelShader = …; CullMode = Back; } }`. They are read from the code that the
//! walk keeps active for the material's flags ([`super::techniques`]), so a
//! state under `#if %TRANSMITTANCE_LIGHTING` (Illum) follows the flags. Public
//! types: [`Technique`], [`TechniquePass`].

use std::collections::BTreeMap;

use super::is_ident;

/// One technique of an effect.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Technique {
    /// The tags of the technique's script, trimmed, in order
    /// (`TechniqueZ = ZPass`). No script: no tags.
    pub script: Vec<String>,
    /// The passes, in order.
    pub passes: Vec<TechniquePass>,
}

impl Technique {
    /// The value of the script tag `key` (`TechniqueZ` gives `ZPass`).
    pub fn script_value(&self, key: &str) -> Option<&str> {
        self.script.iter().find_map(|tag| {
            let (k, v) = tag.split_once('=')?;
            (k.trim() == key).then_some(v.trim())
        })
    }
}

/// One pass of a technique.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TechniquePass {
    pub name: String,
    /// Each `Key = Value;` of the pass, the value trimmed. The last
    /// assignment of a key wins: the `ShadowGenHair` pass of `Hair` sets
    /// `CullMode = Back` and later `CullMode = None`.
    pub states: BTreeMap<String, String>,
}

impl TechniquePass {
    /// The value of the state `key`, if the pass sets it.
    pub fn state(&self, key: &str) -> Option<&str> {
        self.states.get(key).map(String::as_str)
    }
}

/// True if `code[at..]` is the word `word` followed by whitespace.
fn word_at(code: &str, at: usize, word: &str) -> bool {
    code[at..].starts_with(word)
        && code[..at].chars().next_back().is_none_or(|c| !is_ident(c))
        && code[at + word.len()..].chars().next().is_some_and(char::is_whitespace)
}

/// The `}` that closes the `{` at `open`, skipping quoted text.
fn matching_brace(b: &[u8], open: usize) -> Option<usize> {
    let (mut quoted, mut depth) = (false, 0usize);
    for (k, &c) in b.iter().enumerate().skip(open) {
        match c {
            b'"' => quoted = !quoted,
            b'{' if !quoted => depth += 1,
            b'}' if !quoted => {
                depth -= 1;
                if depth == 0 {
                    return Some(k);
                }
            }
            _ => {}
        }
    }
    None
}

/// Each `<keyword> Name <head> { body }` block in `code`: the name, the head
/// (empty, or an annotation `< … >`) and the body. A keyword that is not
/// followed by such a block is skipped.
fn blocks<'c>(code: &'c str, keyword: &str) -> Vec<(&'c str, &'c str, &'c str)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(off) = code[from..].find(keyword) {
        let at = from + off;
        from = at + 1;
        if !word_at(code, at, keyword) {
            continue;
        }
        let after = at + keyword.len();
        let name_at = after + (code[after..].len() - code[after..].trim_start().len());
        let name_len = code[name_at..].find(|c: char| !is_ident(c)).unwrap_or(code.len() - name_at);
        if name_len == 0 {
            continue;
        }
        let head_at = name_at + name_len;
        let Some(open) = code[head_at..].find('{').map(|o| head_at + o) else { break };
        let head = code[head_at..open].trim();
        if !(head.is_empty() || head.starts_with('<') && head.ends_with('>')) {
            continue;
        }
        let Some(close) = matching_brace(code.as_bytes(), open) else { break };
        out.push((&code[name_at..head_at], head, &code[open + 1..close]));
        from = close + 1;
    }
    out
}

/// The techniques declared in `code`, by name.
pub(super) fn parse(code: &str) -> BTreeMap<String, Technique> {
    blocks(code, "technique")
        .into_iter()
        .map(|(name, head, body)| {
            let script = head
                .find('=')
                .map(|eq| super::script::quoted_tags(&head[eq + 1..]))
                .unwrap_or_default();
            let passes = blocks(body, "pass")
                .into_iter()
                .map(|(name, _, body)| TechniquePass { name: name.to_owned(), states: states(body) })
                .collect();
            (name.to_owned(), Technique { script, passes })
        })
        .collect()
}

/// The `Key = Value;` assignments of a pass body.
fn states(body: &str) -> BTreeMap<String, String> {
    body.split(';')
        .filter_map(|statement| {
            let (key, value) = statement.split_once('=')?;
            let key = key.trim();
            (!key.is_empty() && key.chars().all(is_ident)).then(|| (key.to_owned(), value.trim().to_owned()))
        })
        .collect()
}
