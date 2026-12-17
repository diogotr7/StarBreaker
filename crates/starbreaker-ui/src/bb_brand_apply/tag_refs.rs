//! Tag references of a style entry's conditions:
//! `collect_condition_tag_ids` (every `_RecordId_` an entry's condition tree
//! names) and `entry_references_binding_state_tag` (whether an entry is gated
//! on a tag a state-tag binding produced on the node — the embedded-tier
//! text-format route exception).

use crate::bb_scene::BbNode;

/// Recursively collect tag `_RecordId_`s referenced by an entry's conditions
/// (Tag / NotTag / AnyOfTag / AllOfTag and anything nested under Parent /
/// Ancestor / AllOf / AnyOf / Not, including Ancestor `breakConditions`).
/// A `NotTag` is as much a reference as a positive tag: an entry gated on
/// `NotTag(pending-state)` cannot be evaluated before the state resolves.
pub(crate) fn collect_condition_tag_ids(value: Option<&serde_json::Value>, out: &mut Vec<String>) {
    let Some(value) = value else { return };
    match value {
        serde_json::Value::Array(items) => {
            for item in items {
                collect_condition_tag_ids(Some(item), out);
            }
        }
        serde_json::Value::Object(map) => {
            let cond_type = map.get("_Type_").and_then(|v| v.as_str()).unwrap_or("");
            if let Some(uuid) = map
                .get("tag")
                .and_then(|tag| tag.get("_RecordId_"))
                .and_then(|v| v.as_str())
            {
                out.push(uuid.to_ascii_lowercase());
            }
            // `AnyOfTag`/`AllOfTag` list items are BARE tag refs (no `tag`
            // wrapper): `{ _RecordPath_, _RecordName_, _RecordId_ }`.
            if cond_type.is_empty()
                && let Some(uuid) = map.get("_RecordId_").and_then(|v| v.as_str())
            {
                out.push(uuid.to_ascii_lowercase());
            }
            for key in ["conditions", "conditionsList", "tags", "breakConditions"] {
                collect_condition_tag_ids(map.get(key), out);
            }
        }
        _ => {}
    }
}

/// Whether `entry` is gated on a tag that a state-tag BINDING produced on
/// `node` (recorded by `bb_bindings::resolve_state_tags_into_scene`), as
/// opposed to an authored `styleTags` entry. Such an entry is the canvas's own
/// runtime state styling (the RSI indicator rows' `Active Text` /
/// `Inactive Text` = `Parent[Tag]` -> FillColor over a `SecondaryStateTag`
/// from `TagFromBoolean`), so the embedded tier routes it to the textfield's
/// text format; authored-tag overrides (target `Bright Elements`, medical bed
/// `Textfield_BrightColor_Override`) stay excluded.
pub(crate) fn entry_references_binding_state_tag(entry: &serde_json::Value, node: &BbNode) -> bool {
    let Some(state_tags) = node
        .raw
        .get(crate::bb_bindings::BINDING_STATE_TAGS_KEY)
        .and_then(|v| v.as_array())
        .filter(|tags| !tags.is_empty())
    else {
        return false;
    };
    let mut refs = Vec::new();
    collect_condition_tag_ids(entry.get("conditionsList"), &mut refs);
    refs.iter()
        .any(|uuid| state_tags.iter().any(|t| t.as_str() == Some(uuid.as_str())))
}
