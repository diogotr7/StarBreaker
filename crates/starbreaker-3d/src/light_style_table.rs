//! scene.json `light_styles` (WOR-2150): the engine light-style curve of every
//! style id a light of the scene uses.
//!
//! A light state's `light_style` selects a `Style` of `technique LightStyles`
//! in the game's `Light` effect ([`starbreaker_shadercache::light_styles`]).
//! [`insert`] collects the ids the finished scene manifest uses (flat and per
//! state, in every light array), reads the table from the shader cache and
//! writes the used styles, keyed by id. A used id the table lacks fails the
//! export: the consumer could not tell a blink from a steady lamp.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use starbreaker_p4k::MappedP4k;
use starbreaker_shadercache::ShaderPak;
use starbreaker_shadercache::light_styles::{self, LightStyle};

use crate::error::Error;

/// The scene.json field.
pub const FIELD: &str = "light_styles";
/// The light and state field that names a style id.
const STYLE_FIELD: &str = "light_style";

/// Every `light_style` id in `value`, at any depth. A null id is not a use.
fn used_ids(value: &Value, out: &mut BTreeSet<i64>) -> Result<(), Error> {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                if key == STYLE_FIELD && !child.is_null() {
                    let id = child.as_i64().ok_or_else(|| {
                        Error::Other(format!("{STYLE_FIELD} {child} is not an integer"))
                    })?;
                    out.insert(id);
                } else {
                    used_ids(child, out)?;
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                used_ids(item, out)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// The styles of `table` that `used` names, as the scene.json object.
fn select(table: &BTreeMap<u32, LightStyle>, used: &BTreeSet<i64>) -> Result<Value, Error> {
    let mut out = serde_json::Map::new();
    for &id in used {
        let style = u32::try_from(id).ok().and_then(|id| table.get(&id)).ok_or_else(|| {
            Error::Other(format!(
                "light style {id} is used by a light but absent from the game's `{}` LightStyles table",
                light_styles::LIGHT_EFFECT
            ))
        })?;
        out.insert(id.to_string(), serde_json::to_value(style).expect("light style serializes"));
    }
    Ok(Value::Object(out))
}

/// Write [`FIELD`] into the finished `scene` manifest.
pub fn insert(scene: &mut Value, p4k: &MappedP4k) -> Result<(), Error> {
    let mut used = BTreeSet::new();
    used_ids(scene, &mut used)?;
    let table = if used.is_empty() {
        BTreeMap::new()
    } else {
        let pak = ShaderPak::open_in_mapped(p4k)
            .map_err(|e| Error::Other(format!("light styles need the shader cache: {e}")))?;
        light_styles::read(&pak).map_err(|e| Error::Other(format!("light styles: {e}")))?
    };
    scene[FIELD] = select(&table, &used)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> BTreeMap<u32, LightStyle> {
        BTreeMap::from([
            (0, LightStyle { speed: None, keyframes: vec![vec![1.0]] }),
            (5, LightStyle { speed: Some(15.0), keyframes: vec![vec![1.0], vec![0.0]] }),
            (9, LightStyle { speed: Some(60.0), keyframes: vec![vec![0.5]] }),
        ])
    }

    #[test]
    fn writes_the_curve_of_each_used_style_only() {
        let scene = serde_json::json!({
            "root_entity": {"lights": [{"light_style": 0, "states": {"defaultState": {"light_style": 0}, "auxiliaryState": {"light_style": 5}}}]},
            "interiors": [{"lights": [{"light_style": null, "states": {"offState": {"light_style": null}}}]}],
        });
        let mut used = BTreeSet::new();
        used_ids(&scene, &mut used).unwrap();
        assert_eq!(used, BTreeSet::from([0, 5]));
        assert_eq!(
            select(&table(), &used).unwrap(),
            serde_json::json!({
                "0": {"speed": null, "keyframes": [[1.0]]},
                "5": {"speed": 15.0, "keyframes": [[1.0], [0.0]]},
            })
        );
    }

    #[test]
    fn a_used_style_missing_from_the_table_fails() {
        assert!(select(&table(), &BTreeSet::from([0, 7])).is_err());
        assert!(select(&table(), &BTreeSet::from([-1])).is_err());
    }
}
