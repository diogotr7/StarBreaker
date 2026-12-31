//! The names and the marks of the graph groups, as `importer/graph_emit.py` at the tag
//! `last-material-builder` gave them.
//!
//! A stage group belongs to one variant ([`stage_names`]). A region group is named after
//! its content ([`region_key`]), so variants with the same region share it.

use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use starbreaker_blend::IdPropValue;
use starbreaker_shadergraph::{GraphInput, Op, Ref, Region};

use crate::data::catalogue;
use crate::python_json::to_python_json;

pub const PROP_VARIANT_KEY: &str = "starbreaker_variant_key";
pub const PROP_EMITTER_VERSION: &str = "starbreaker_graph_emitter_version";
/// The name of a region group is cut to this many bytes.
const REGION_NAME_BYTES: usize = 63;

/// The marks of a finished group.
pub fn group_marks(key: &str) -> Vec<(String, IdPropValue)> {
    vec![
        (PROP_VARIANT_KEY.into(), IdPropValue::String(key.into())),
        (PROP_EMITTER_VERSION.into(), IdPropValue::Int(catalogue().emitter_version)),
    ]
}

/// `SB <Family> <short key>`, with ` [1/3]` when the variant has more than one stage.
/// The key is longer when `taken` says that another variant has the short name.
pub fn stage_names(family: &str, variant_key: &str, stages: usize, taken: impl Fn(&str) -> bool) -> Vec<String> {
    let short = |length: usize| format!("SB {family} {}", variant_key.get(..length).unwrap_or(variant_key));
    let base = [8, 16].map(short).into_iter().find(|name| !taken(name)).unwrap_or_else(|| short(variant_key.len()));
    (1..=stages).map(|n| if stages == 1 { base.clone() } else { format!("{base} [{n}/{stages}]") }).collect()
}

/// `SB <Family> <content key> <region>`.
pub fn region_group_name(family: &str, key: &str, region: &str) -> String {
    let mut name = format!("SB {family} {} {region}", &key[..12]);
    name.truncate(name.floor_char_boundary(REGION_NAME_BYTES));
    name
}

/// The key of a region's content: the family, the region and each graph input that it reads.
pub fn region_key<'g>(family: &str, region: &'g Region, inputs: impl IntoIterator<Item = &'g GraphInput>) -> String {
    let args = region.ops.iter().flat_map(|op| &op.args).chain(region.outputs.iter().map(|o| &o.value));
    let mut used: Vec<&str> = args
        .filter_map(|arg| if let Ref::Input { input } = arg { Some(&**input) } else { None })
        .chain(region.ops.iter().filter_map(|op| op.texture.as_deref()))
        .collect();
    used.sort_unstable();
    used.dedup();
    let mut inputs: Vec<&GraphInput> = inputs.into_iter().filter(|input| used.contains(&&*input.name)).collect();
    inputs.sort_unstable_by_key(|input| &input.name);
    let content = json!({
        "family": family,
        "region": region_json(region),
        "inputs": inputs.into_iter().map(input_json).collect::<Vec<_>>(),
    });
    Sha256::digest(to_python_json(&content)).iter().map(|byte| format!("{byte:02x}")).collect()
}

// The fields below are those of the dataclasses in `runtime/shader_graph.py` at the tag
// `last-material-builder`.

fn text(value: impl Serialize) -> Value {
    serde_json::to_value(value).expect("an enum of the contract is a text")
}

fn region_json(region: &Region) -> Value {
    json!({
        "name": region.name,
        "inputs": region.inputs.iter().map(|s| json!({"name": s.name, "value_type": text(s.value_type)})).collect::<Vec<_>>(),
        "ops": region.ops.iter().map(op_json).collect::<Vec<_>>(),
        "outputs": region.outputs.iter()
            .map(|o| json!({"name": o.name, "value_type": text(o.value_type), "value": ref_json(&o.value)}))
            .collect::<Vec<_>>(),
    })
}

fn op_json(op: &Op) -> Value {
    json!({
        "id": op.id, "op": text(op.op), "args": op.args.iter().map(ref_json).collect::<Vec<_>>(),
        "texture": op.texture, "region": op.region, "label": op.label,
    })
}

fn ref_json(arg: &Ref) -> Value {
    let (kind, value, output) = match arg {
        Ref::Float(value) => ("float", json!(value), None),
        Ref::Vector(value) => ("vector", json!(value), None),
        Ref::Op { op, output } => ("op", json!(op), output.as_ref()),
        Ref::Input { input } => ("input", json!(input), None),
        Ref::Socket { socket } => ("socket", json!(socket), None),
    };
    json!({"kind": kind, "value": value, "output": output})
}

fn input_json(input: &GraphInput) -> Value {
    let mut fields = json!({
        "name": input.name, "input_class": text(input.class), "value_type": text(input.value_type),
        "encoding": text(input.encoding), "attribute": text(input.attribute), "entry": input.entry, "part": text(input.part),
    });
    // The recorded names are those of inputs without this field.
    if let Some(default) = &input.default {
        fields["default"] = text(default);
    }
    fields
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_taken_short_name_gives_a_longer_one() {
        let key = "0123456789abcdef0123";
        assert_eq!(stage_names("Illum", key, 1, |_| false), ["SB Illum 01234567"]);
        assert_eq!(
            stage_names("Illum", key, 2, |name| name == "SB Illum 01234567"),
            ["SB Illum 0123456789abcdef [1/2]", "SB Illum 0123456789abcdef [2/2]"]
        );
        assert_eq!(stage_names("Illum", key, 1, |_| true), ["SB Illum 0123456789abcdef0123"]);
    }

    #[test]
    fn a_long_region_name_is_cut_at_a_character() {
        let name = region_group_name("Illum", &"a".repeat(64), &"\u{e9}".repeat(40));
        assert!(name.len() <= REGION_NAME_BYTES && name.starts_with("SB Illum aaaaaaaaaaaa \u{e9}"), "{name}");
    }
}
