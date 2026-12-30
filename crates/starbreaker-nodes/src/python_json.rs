//! JSON as Python's `json.dumps(value, sort_keys=True)` writes it: [`to_python_json`], and
//! with no spaces (`separators=(",", ":")`): [`to_compact_python_json`].
//!
//! The names of some groups have the hash of such a text, and a material stores such a text. The
//! add-on reads and writes some of them too, so the bytes must be the same.

use std::fmt::Write;

use serde_json::{Number, Value};

/// `json.dumps(value, sort_keys=True)`.
pub fn to_python_json(value: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, value, [", ", ": "]);
    out
}

/// `json.dumps(value, separators=(",", ":"), sort_keys=True)`.
pub fn to_compact_python_json(value: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, value, [",", ":"]);
    out
}

/// `separators`: between items, and between a key and its value.
fn write_value(out: &mut String, value: &Value, separators: [&str; 2]) {
    let [item_separator, key_separator] = separators;
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
        Value::Number(value) => write_number(out, value),
        Value::String(value) => write_text(out, value),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                out.push_str(if i > 0 { item_separator } else { "" });
                write_value(out, item, separators);
            }
            out.push(']');
        }
        Value::Object(fields) => {
            let mut fields: Vec<_> = fields.iter().collect();
            fields.sort_by_key(|(name, _)| *name);
            out.push('{');
            for (i, (name, item)) in fields.into_iter().enumerate() {
                out.push_str(if i > 0 { item_separator } else { "" });
                write_text(out, name);
                out.push_str(key_separator);
                write_value(out, item, separators);
            }
            out.push('}');
        }
    }
}

/// An integer is written as it is.
fn write_number(out: &mut String, value: &Number) {
    match value.as_f64().filter(|_| value.is_f64()) {
        Some(value) => out.push_str(&python_float(value)),
        None => _ = write!(out, "{value}"),
    }
}

/// `repr(value)` of a Python `float`: the shortest digits that give the same number, with an
/// exponent when it is below -4 or above 15. When two texts of that length are equally near,
/// Python takes the even one and Rust's shortest form does not, so the number is written
/// again with a fixed count of digits, which rounds a tie to even.
pub(crate) fn python_float(value: f64) -> String {
    let shortest = format!("{value:e}");
    let (digits, exponent) = shortest.split_once('e').expect("a number in `e` form");
    let exponent: i32 = exponent.parse().expect("an exponent");
    let places = digits.split_once('.').map_or(0, |(_, fraction)| fraction.len());
    let same = |text: &String| text.parse() == Ok(value);
    if value != 0.0 && !(-4..16).contains(&exponent) {
        let even = Some(format!("{value:.places$e}")).filter(same).unwrap_or_else(|| shortest.clone());
        let (digits, _) = even.split_once('e').expect("a number in `e` form");
        let sign = if exponent < 0 { '-' } else { '+' };
        format!("{digits}e{sign}{:02}", exponent.abs())
    } else {
        let decimals = (places as i32 - exponent).max(1) as usize;
        Some(format!("{value:.decimals$}")).filter(same).unwrap_or_else(|| format!("{value:?}"))
    }
}

fn write_text(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            _ => {
                for unit in c.encode_utf16(&mut [0; 2]) {
                    _ = write!(out, "\\u{unit:04x}");
                }
            }
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The right side is what Python 3 prints.
    #[test]
    fn numbers_are_as_python_writes_them() {
        for (number, text) in [
            (1.0, "1.0"), (0.1, "0.1"), (-0.0, "-0.0"), (0.0001, "0.0001"), (0.00001, "1e-05"), (1.5e-7, "1.5e-07"),
            (1e15, "1000000000000000.0"), (1e16, "1e+16"), (1.25e22, "1.25e+22"), (3.4028235e38, "3.4028235e+38"),
            (123456789012345680.0, "1.2345678901234568e+17"), (5e-324, "5e-324"), (1.0 / 3.0, "0.3333333333333333"),
            // Two texts of the shortest length are equally near: the even one.
            (0.67954254150390625, "0.6795425415039062"), (2f64.powi(-25), "2.9802322387695312e-08"),
        ] {
            assert_eq!(to_python_json(&json!(number)), text);
        }
        assert_eq!(to_python_json(&json!([1, -7, true, null])), "[1, -7, true, null]");
    }

    #[test]
    fn keys_are_sorted_and_text_is_ascii() {
        let value = json!({"b": "caf\u{e9} \u{1f600}\u{7f}", "a": "q\"\\\n\t/", "B": {}, "c": []});
        assert_eq!(
            to_python_json(&value),
            r#"{"B": {}, "a": "q\"\\\n\t/", "b": "caf\u00e9 \ud83d\ude00\u007f", "c": []}"#
        );
        assert_eq!(to_compact_python_json(&json!({"b": [1.0, {"c": null}], "a": ", : "})), r#"{"a":", : ","b":[1.0,{"c":null}]}"#);
    }
}
