//! The global script of an effect: `float Script: STANDARDSGLOBAL <string
//! Script = " Public; " " ShaderDrawType = General; " …>;`. Its tags (one
//! per `;`) tell the engine how to draw the effect; ScopePBR's `%MASK`
//! variant has `WriteStencilMask`. The decoder splits the quoted string at an
//! `#if` inside it, so the tags are read from the code that the walk keeps
//! active for the material's flags ([`super::effect_script`]).

/// The semantic of the global script declaration.
const GLOBAL: &str = "STANDARDSGLOBAL";

/// The tags of the global script declaration in `code`, trimmed, in order
/// (`ShaderDrawType = General` stays one tag). `None` if `code` has no
/// complete declaration.
pub(super) fn tags(code: &str) -> Option<Vec<String>> {
    let at = code.find(GLOBAL)?;
    let lt = at + code[at..].find('<')?;
    let gt = super::matching_gt(code.as_bytes(), lt)?;
    let block = &code[lt + 1..gt];
    Some(quoted_tags(&block[block.find('=')? + 1..]))
}

/// The tags of a script value: quoted strings side by side, their text
/// joined and split at each `;`, trimmed. A technique's script has the same
/// form ([`super::technique`]).
pub(super) fn quoted_tags(value: &str) -> Vec<String> {
    let text: String = value.split('"').skip(1).step_by(2).collect();
    text.split(';').map(str::trim).filter(|t| !t.is_empty()).map(str::to_owned).collect()
}
