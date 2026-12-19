//! Shader graph contract v13 against the shared synthetic fixtures.
//!
//! The add-on runs the same files (`blender_addon/tests/test_shader_graph.py`):
//! both sides must read every file in `valid/` and refuse every case in
//! `invalid_cases.json` with the code that the case names. A case is
//! `valid/full.json` with one change (`set`, `delete` or `append` at `path`),
//! or a whole `document`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use starbreaker_shadergraph::{
    ErrorCode, InputClass, OpKind, PalettePart, Ref, ShaderGraph, ValueType, parse_graph,
    parse_graph_value, validate,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/contract_v13")
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

fn step<'a>(node: &'a mut Value, key: &Value) -> &'a mut Value {
    match key {
        Value::String(name) => node.get_mut(name.as_str()).unwrap(),
        index => node.get_mut(index.as_u64().unwrap() as usize).unwrap(),
    }
}

/// As `step`, but a key that an object does not have is made (for `set`).
fn step_or_insert<'a>(node: &'a mut Value, key: &Value) -> &'a mut Value {
    match (key, node) {
        (Value::String(name), Value::Object(map)) => {
            map.entry(name.as_str()).or_insert(Value::Null)
        }
        (_, node) => step(node, key),
    }
}

/// `valid/full.json` with the one change of `case`.
fn apply(case: &Value, full: &Value) -> Value {
    if let Some(document) = case.get("document") {
        return document.clone();
    }
    let mut doc = full.clone();
    let path = case["path"].as_array().unwrap();
    if let Some(value) = case.get("append") {
        let target = path.iter().fold(&mut doc, step);
        target.as_array_mut().unwrap().push(value.clone());
        return doc;
    }
    let (last, parents) = path.split_last().unwrap();
    let parent = parents.iter().fold(&mut doc, step);
    match (case.get("set"), last.as_str()) {
        (Some(value), _) => *step_or_insert(parent, last) = value.clone(),
        (None, Some(key)) => {
            parent.as_object_mut().unwrap().remove(key).expect("delete: the key exists");
        }
        (None, None) => panic!("delete needs a key"),
    }
    doc
}

#[test]
fn valid_fixtures_are_read_and_written_back_unchanged() {
    let mut count = 0;
    for entry in fs::read_dir(fixtures().join("valid")).unwrap() {
        let path = entry.unwrap().path();
        let text = fs::read_to_string(&path).unwrap();
        let graph = parse_graph(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let written = serde_json::to_string(&graph).unwrap();
        assert_eq!(parse_graph(&written).unwrap(), graph, "{}", path.display());
        let source: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(serde_json::to_value(&graph).unwrap(), source, "{}", path.display());
        count += 1;
    }
    assert_eq!(count, 11);
}

#[test]
fn invalid_cases_are_refused_with_their_code() {
    let full = read_json(&fixtures().join("valid/full.json"));
    let cases = read_json(&fixtures().join("invalid_cases.json"));
    let mut seen = BTreeSet::new();
    for case in cases.as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let err = parse_graph_value(apply(case, &full)).expect_err(name);
        assert_eq!(err.code.as_str(), case["code"].as_str().unwrap(), "{name}: {err}");
        seen.insert(err.code.as_str());
    }
    let all: BTreeSet<_> = ErrorCode::ALL.iter().map(|c| c.as_str()).collect();
    assert_eq!(seen, all, "each refusal code has a case");
}

#[test]
fn full_fixture_reads_a_decal_part_as_a_vector() {
    let text = fs::read_to_string(fixtures().join("valid/full.json")).unwrap();
    let graph = parse_graph(&text).unwrap();
    let decal = graph.inputs.iter().find(|i| i.part == Some(PalettePart::Decal)).unwrap();
    assert_eq!(decal.class, InputClass::PaletteEntry);
    assert_eq!((decal.value_type, decal.entry), (Some(ValueType::Vector), Some(3)));
    assert_eq!(PalettePart::Decal.value_type(), ValueType::Vector);
}

#[test]
fn text_that_is_not_json_is_malformed() {
    assert_eq!(parse_graph("{").unwrap_err().code, ErrorCode::Malformed);
    assert_eq!(parse_graph("{\"contract_version\": NaN}").unwrap_err().code, ErrorCode::Malformed);
}

#[test]
fn all_ops_fixture_uses_each_operation() {
    let doc = read_json(&fixtures().join("valid/all_ops.json"));
    let name = |v: &Value| v.as_str().unwrap().to_string();
    let ops = doc["ops"].as_array().unwrap();
    let used: BTreeSet<String> = ops.iter().map(|op| name(&op["op"])).collect();
    let known: BTreeSet<String> =
        OpKind::ALL.iter().map(|k| name(&serde_json::to_value(k).unwrap())).collect();
    assert_eq!(used, known);
}

/// A writer builds the graph in code, so no reader has checked its numbers. JSON has
/// no infinity and no NaN: serde writes `null`, and a `null` field is an absent field.
#[test]
fn validate_refuses_a_constant_that_is_not_finite() {
    let text = fs::read_to_string(fixtures().join("valid/full.json")).unwrap();
    let full = parse_graph(&text).unwrap();
    assert!(!full.regions.is_empty() && !full.ops.is_empty(), "the fixture has each place");
    let nan = || Ref::Vector([0.0, f64::NAN, 0.0]);
    let changes: [(&str, fn(&mut ShaderGraph, Ref)); 3] = [
        ("surface output", |g, r| g.outputs.alpha = Some(r)),
        ("operand", |g, r| g.ops[0].args[0] = r),
        ("region output", |g, r| g.regions[0].outputs[0].value = r),
    ];
    for (place, change) in changes {
        for value in [Ref::Float(f64::INFINITY), Ref::Float(f64::NEG_INFINITY), nan()] {
            let mut graph = full.clone();
            change(&mut graph, value.clone());
            let err = validate(&graph).expect_err(place);
            assert_eq!(err.code, ErrorCode::Malformed, "{place} {value:?}: {err}");
        }
    }
}
