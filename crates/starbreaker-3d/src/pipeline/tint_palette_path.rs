//! Socpak per-object tint-palette paths: `<record path>[|<child>][<PST>]`.
//!
//! A socpak's `IncludedObjects.tint_palette_paths` entry is the string form of a
//! `TintPaletteRef`: the `TintPaletteTree` record path, then `|<child>` for
//! `ChildPath` (a named node in the tree's `root.children`), then `<PST>` for
//! `SwizzleOverride` — three 1-based digits giving the source entry (1 = entryA,
//! 2 = entryB, 3 = entryC) of the primary, secondary and tertiary slots. Every
//! authored `SwizzleOverride` in DataCore uses values 1..=3.
//!
//! `parse_tint_palette_path` splits a path into [`TintPalettePath`];
//! `select_child_node` finds a named child in a decoded `TintPalette` value;
//! `apply_swizzle` permutes a resolved palette's primary/secondary/tertiary
//! colours and finishes.

use starbreaker_datacore::query::value::Value;

use crate::mtl;

/// A parsed socpak tint-palette path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TintPalettePath<'a> {
    /// The `TintPaletteTree` record's short name, as written.
    pub record: &'a str,
    /// `ChildPath`: a node name in the tree's `root.children`.
    pub child: Option<&'a str>,
    /// `SwizzleOverride`: 0-based source entry of the primary, secondary, tertiary slots.
    pub swizzle: Option<[usize; 3]>,
}

impl TintPalettePath<'_> {
    /// Lower-case identity of the selected palette: the record short name plus
    /// the suffixes, so each child / swizzle variant gets its own palette id.
    pub(crate) fn source_name(&self) -> String {
        let mut name = self.record.to_lowercase();
        if let Some(child) = self.child {
            name.push('|');
            name.push_str(&child.to_lowercase());
        }
        if let Some(swizzle) = self.swizzle {
            name.push('<');
            for index in swizzle {
                name.push(char::from(b'1' + index as u8));
            }
            name.push('>');
        }
        name
    }
}

/// Split a tint-palette path into record, child and swizzle. `None` when a
/// `<...>` suffix is not three digits in 1..=3.
pub(crate) fn parse_tint_palette_path(path: &str) -> Option<TintPalettePath<'_>> {
    let (rest, swizzle) = match path.strip_suffix('>').and_then(|p| p.rsplit_once('<')) {
        Some((rest, digits)) => {
            let bytes = digits.as_bytes();
            if bytes.len() != 3 || !bytes.iter().all(|b| (b'1'..=b'3').contains(b)) {
                return None;
            }
            (rest, Some([0, 1, 2].map(|i| (bytes[i] - b'1') as usize)))
        }
        None => (path, None),
    };
    let (record_path, child) = match rest.split_once('|') {
        Some((_, "")) => return None,
        Some((record_path, child)) => (record_path, Some(child)),
        None => (rest, None),
    };
    let record = record_path.rsplit(['/', '\\']).next().unwrap_or(record_path);
    Some(TintPalettePath { record, child, swizzle })
}

/// The node named `name` (case-insensitive) in a `TintPalette` value's `children`.
pub(crate) fn select_child_node<'v, 'a>(node: &'v Value<'a>, name: &str) -> Option<&'v Value<'a>> {
    let field = |value: &'v Value<'a>, key: &str| match value {
        Value::Object { fields, .. } => fields.iter().find(|(k, _)| *k == key).map(|(_, v)| v),
        _ => None,
    };
    let Some(Value::Array(children)) = field(node, "children") else {
        return None;
    };
    children
        .iter()
        .find(|child| matches!(field(child, "name"), Some(Value::String(n)) if n.eq_ignore_ascii_case(name)))
}

/// Reorder the primary/secondary/tertiary colours and finishes so slot `i`
/// takes the source entry `swizzle[i]`.
pub(crate) fn apply_swizzle(palette: &mut mtl::TintPalette, swizzle: [usize; 3]) {
    let colours = [palette.primary, palette.secondary, palette.tertiary];
    let finishes = [
        palette.finish.primary.clone(),
        palette.finish.secondary.clone(),
        palette.finish.tertiary.clone(),
    ];
    [palette.primary, palette.secondary, palette.tertiary] = swizzle.map(|i| colours[i]);
    [palette.finish.primary, palette.finish.secondary, palette.finish.tertiary] =
        swizzle.map(|i| finishes[i].clone());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_path_has_no_suffix() {
        let parsed = parse_tint_palette_path("Libs/Foundry/Records/TintPalettes/brand/microtech/microtech_default").unwrap();
        assert_eq!(parsed, TintPalettePath { record: "microtech_default", child: None, swizzle: None });
        assert_eq!(parsed.source_name(), "microtech_default");
    }

    #[test]
    fn angle_suffix_is_a_one_based_swizzle() {
        let parsed = parse_tint_palette_path("Libs/Foundry/Records/TintPalettes/generic/gen_grey_darkblue_darkorange<213>").unwrap();
        assert_eq!(parsed.record, "gen_grey_darkblue_darkorange");
        assert_eq!(parsed.child, None);
        assert_eq!(parsed.swizzle, Some([1, 0, 2]));
        assert_eq!(parsed.source_name(), "gen_grey_darkblue_darkorange<213>");
    }

    #[test]
    fn pipe_suffix_is_a_child_path() {
        let parsed = parse_tint_palette_path("Libs/Foundry/Records/TintPalettes/brand/Hangars/Hangar_default|Accent_a").unwrap();
        assert_eq!(parsed.record, "Hangar_default");
        assert_eq!(parsed.child, Some("Accent_a"));
        assert_eq!(parsed.swizzle, None);
        assert_eq!(parsed.source_name(), "hangar_default|accent_a");
    }

    #[test]
    fn child_and_swizzle_combine() {
        let parsed = parse_tint_palette_path("a/tree|Child<321>").unwrap();
        assert_eq!(parsed, TintPalettePath { record: "tree", child: Some("Child"), swizzle: Some([2, 1, 0]) });
    }

    #[test]
    fn malformed_swizzle_is_refused() {
        for path in ["a/tree<12>", "a/tree<1234>", "a/tree<024>", "a/tree<14x>", "a/tree<>", "a/tree|<123>"] {
            assert_eq!(parse_tint_palette_path(path), None, "{path}");
        }
    }

    fn rgb_value(v: u8) -> Value<'static> {
        Value::Object {
            type_name: "SRGB8",
            fields: vec![("r", Value::UInt8(v)), ("g", Value::UInt8(v)), ("b", Value::UInt8(v))],
            record_id: None,
        }
    }

    fn palette_node(name: &'static str, children: Vec<Value<'static>>) -> Value<'static> {
        Value::Object {
            type_name: "TintPalette",
            fields: vec![
                ("name", Value::String(name)),
                ("children", Value::Array(children)),
                ("glassColor", rgb_value(1)),
            ],
            record_id: None,
        }
    }

    #[test]
    fn child_node_is_found_by_name_case_insensitively() {
        let root = palette_node("Tree", vec![palette_node("Wall", vec![]), palette_node("Accent_a", vec![])]);
        let child = select_child_node(&root, "accent_a").expect("child");
        assert!(matches!(child, Value::Object { fields, .. } if matches!(fields[0].1, Value::String("Accent_a"))));
        assert!(select_child_node(&root, "missing").is_none());
    }

    #[test]
    fn swizzle_moves_whole_entries_between_slots() {
        // Synthetic values: each entry is tagged by its source index.
        let entry = |i: f32| mtl::TintPaletteFinishEntry { specular: Some([i; 3]), glossiness: Some(i) };
        let mut palette = mtl::TintPalette {
            primary: [1.0; 3],
            secondary: [2.0; 3],
            tertiary: [3.0; 3],
            glass: [9.0; 3],
            finish: mtl::TintPaletteFinish {
                primary: entry(1.0),
                secondary: entry(2.0),
                tertiary: entry(3.0),
                glass: entry(9.0),
            },
            ..Default::default()
        };
        apply_swizzle(&mut palette, [1, 1, 2]); // `<223>`
        assert_eq!([palette.primary[0], palette.secondary[0], palette.tertiary[0]], [2.0, 2.0, 3.0]);
        assert_eq!(
            [palette.finish.primary.glossiness, palette.finish.secondary.glossiness, palette.finish.tertiary.glossiness],
            [Some(2.0), Some(2.0), Some(3.0)]
        );
        assert_eq!(palette.glass[0], 9.0);
        assert_eq!(palette.finish.glass.glossiness, Some(9.0));
    }
}
