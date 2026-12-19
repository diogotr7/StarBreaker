//! The engine's light-style table: `technique LightStyles` of the `Light`
//! effect (`Light.cfxb`). A light state's `lightStyle` id selects one
//! `Style <id> { Speed = <n>; KeyFrameParams = { | k | k | ... } }` block, the
//! curve of intensity multipliers the engine plays over the light.
//!
//! [`parse`] reads the table from decoded effect source; [`read`] decodes the
//! `Light` bin of a [`ShaderPak`] first. Public type: [`LightStyle`].

use std::collections::BTreeMap;

use crate::{ShaderCacheError, ShaderPak, cfxb, hlsl};

/// The shader bin that declares the table.
pub const LIGHT_EFFECT: &str = "Light";
/// The technique of [`LIGHT_EFFECT`] that holds the styles.
const TECHNIQUE: &str = "LightStyles";

/// One style of the table, as authored.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct LightStyle {
    /// `Speed`; `None` when the style does not set it.
    pub speed: Option<f32>,
    /// `KeyFrameParams`, one entry per `|`-separated keyframe. A keyframe is
    /// the list of numbers written in it: one (an intensity multiplier) for
    /// almost every style; a few styles write three.
    pub keyframes: Vec<Vec<f32>>,
}

fn error(message: String) -> ShaderCacheError {
    ShaderCacheError::LightStyles(message)
}

/// The text between the `{` at `open` and its matching `}`, and the index
/// just past that `}`.
fn block(code: &str, open: usize) -> Result<(&str, usize), ShaderCacheError> {
    let mut depth = 0usize;
    for (i, c) in code[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Ok((&code[open + 1..open + i], open + i + 1));
                }
            }
            _ => {}
        }
    }
    Err(error("unbalanced braces".to_owned()))
}

fn number(text: &str, what: &str) -> Result<f32, ShaderCacheError> {
    text.trim().parse().map_err(|_| error(format!("{what}: {text:?} is not a number")))
}

fn style(id: u32, body: &str) -> Result<LightStyle, ShaderCacheError> {
    let speed = match body.find("Speed") {
        Some(at) => {
            let rest = &body[at + "Speed".len()..];
            let value = rest.trim_start().strip_prefix('=').and_then(|v| v.split_once(';'));
            let Some((value, _)) = value else {
                return Err(error(format!("style {id}: malformed Speed")));
            };
            Some(number(value, &format!("style {id} Speed"))?)
        }
        None => None,
    };
    let at = body
        .find("KeyFrameParams")
        .ok_or_else(|| error(format!("style {id}: no KeyFrameParams")))?;
    let open = body[at..]
        .find('{')
        .map(|i| at + i)
        .ok_or_else(|| error(format!("style {id}: KeyFrameParams has no block")))?;
    let (frames, _) = block(body, open)?;
    let keyframes = frames
        .split('|')
        .map(str::trim)
        .filter(|frame| !frame.is_empty())
        .map(|frame| {
            frame
                .split_whitespace()
                .map(|v| number(v, &format!("style {id} keyframe")))
                .collect::<Result<Vec<_>, _>>()
        })
        .collect::<Result<Vec<_>, _>>()?;
    if keyframes.is_empty() {
        return Err(error(format!("style {id}: no keyframes")));
    }
    Ok(LightStyle { speed, keyframes })
}

/// The styles of `technique LightStyles` in decoded `Light` effect source, by id.
pub fn parse(code: &str) -> Result<BTreeMap<u32, LightStyle>, ShaderCacheError> {
    let header = format!("technique {TECHNIQUE}");
    let at = code.find(&header).ok_or_else(|| error(format!("no `{header}`")))?;
    let open = code[at..]
        .find('{')
        .map(|i| at + i)
        .ok_or_else(|| error(format!("`{header}` has no block")))?;
    let (table, _) = block(code, open)?;
    let mut styles = BTreeMap::new();
    let mut rest = table;
    while let Some(at) = rest.find("Style") {
        let after = &rest[at + "Style".len()..];
        let open = after.find('{').ok_or_else(|| error("style without a block".to_owned()))?;
        let id_text = after[..open].trim();
        let id: u32 = id_text.parse().map_err(|_| error(format!("style id {id_text:?}")))?;
        let (body, end) = block(after, open)?;
        if styles.insert(id, style(id, body)?).is_some() {
            return Err(error(format!("style {id} is declared twice")));
        }
        rest = &after[end..];
    }
    if styles.is_empty() {
        return Err(error(format!("`{header}` declares no styles")));
    }
    Ok(styles)
}

/// [`parse`] of the decoded [`LIGHT_EFFECT`] bin of `pak`.
pub fn read(pak: &ShaderPak) -> Result<BTreeMap<u32, LightStyle>, ShaderCacheError> {
    let bin = cfxb::parse(&pak.read_shader_bin(LIGHT_EFFECT)?)?;
    parse(&hlsl::decode(&bin)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = "float Script: STANDARDSGLOBAL <string Script = \" NoPreview; \">;\n\
        technique LightStyles {\n\
        Style 0 {\nKeyFrameParams = {\n| 1 |\n}\n}\n\
        Style 3 {\nSpeed = 15;\nKeyFrameParams = {\n| 0 | 0 || 1 | .5 |\n}\n}\n\
        Style 25 {\nSpeed = 1;\nKeyFrameParams = {\n| 0.15 0.1 0.05 |\n}\n}\n\
        }\n";

    #[test]
    fn reads_speed_and_keyframes_of_each_style() {
        let styles = parse(SOURCE).unwrap();
        assert_eq!(styles.keys().copied().collect::<Vec<_>>(), [0, 3, 25]);
        assert_eq!(styles[&0], LightStyle { speed: None, keyframes: vec![vec![1.0]] });
        // `||` is one separator, not an empty keyframe.
        assert_eq!(
            styles[&3],
            LightStyle { speed: Some(15.0), keyframes: vec![vec![0.0], vec![0.0], vec![1.0], vec![0.5]] }
        );
        assert_eq!(styles[&25].keyframes, vec![vec![0.15, 0.1, 0.05]]);
    }

    #[test]
    fn refuses_source_without_the_table_or_with_a_bad_value() {
        assert!(parse("technique General { }").is_err());
        assert!(parse("technique LightStyles { Style 1 { Speed = x; KeyFrameParams = { | 1 | } } }").is_err());
        assert!(parse("technique LightStyles { Style 1 { KeyFrameParams = { | 1 | } } Style 1 { KeyFrameParams = { | 1 | } } }").is_err());
    }
}
