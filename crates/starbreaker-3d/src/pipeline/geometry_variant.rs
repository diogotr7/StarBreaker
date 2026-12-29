//! Select an explicit root geometry and material variant using DataCore's
//! canonical subgeometry tag rules. Missing selectors remain errors.
//! [`material_attachments`] reads which attachments of a character definition
//! wear the entity's material.

use crate::error::Error;
use starbreaker_datacore::loadout::{EntityIndex, SubGeometryVariant, sub_geometry_tag_key};
use starbreaker_datacore::{database::Database, query::value::Value, types::Record};

use super::palette::{get_value_field, get_value_string, paint_entries};

fn select_paths(
    variants: &[SubGeometryVariant],
    tag: &str,
    material: String,
) -> Result<(String, String), Error> {
    let selector = sub_geometry_tag_key(tag);
    let variant = variants
        .iter()
        .find(|variant| sub_geometry_tag_key(&variant.tag) == selector)
        .ok_or_else(|| Error::Other(format!("No root geometry variant tagged '{tag}'")))?;
    Ok((
        variant.geometry_path.clone(),
        if variant.material_path.is_empty() {
            material
        } else {
            variant.material_path.clone()
        },
    ))
}

pub(super) fn resolve(
    db: &Database,
    record: &Record,
    tag: Option<&str>,
    geometry: String,
    material: String,
) -> Result<(String, String), Error> {
    let Some(tag) = tag else {
        return Ok((geometry, material));
    };
    let variants = EntityIndex::new(db).query_sub_geometry(record);
    select_paths(&variants, tag, material)
}

/// The `.cdf` attachments (`AName`s, comma-separated) that wear the entity's material.
/// The others keep their own.
#[derive(Debug, Clone, Default)]
pub(crate) struct MaterialAttachments {
    /// In the look that is loaded.
    pub(crate) worn: String,
    /// In each paint that brings a material file.
    pub(crate) paints: Vec<String>,
}

/// `SGeometryDataParams.MaterialAttachments` of `record`, or of its variant
/// tagged `tag`, and those of its paints.
pub(super) fn material_attachments(db: &Database, record: &Record, tag: Option<&str>) -> MaterialAttachments {
    db.compile_path::<Value>(record.struct_id(), "Components[SGeometryResourceParams]")
        .ok()
        .and_then(|compiled| db.query::<Value>(&compiled, record).ok())
        .map(|components| MaterialAttachments {
            worn: components.iter().find_map(|component| attachments_of(component, tag)).unwrap_or_default(),
            paints: components.iter().flat_map(|component| paint_attachments(component)).collect(),
        })
        .unwrap_or_default()
}

fn paint_attachments(component: &Value) -> Vec<String> {
    paint_entries(component)
        .filter(|(.., entry)| entry_material(entry).is_some())
        .map(|(.., entry)| entry_attachments(entry).to_owned())
        .collect()
}

/// The material file that a paint entry brings.
pub(super) fn entry_material<'v>(entry: &'v Value) -> Option<&'v str> {
    get_value_field(entry, "Material")
        .and_then(|material| get_value_string(material, "path"))
        .filter(|path| !path.is_empty())
}

/// The `MaterialAttachments` of a paint entry. A `materialVariants` entry has none.
pub(super) fn entry_attachments<'v>(entry: &'v Value) -> &'v str {
    get_value_string(entry, "MaterialAttachments").unwrap_or("")
}

fn attachments_of(component: &Value, tag: Option<&str>) -> Option<String> {
    let names = |data| get_value_string(data, "MaterialAttachments").map(str::to_owned);
    tag.map(sub_geometry_tag_key)
        .and_then(|tag| {
            paint_entries(component)
                .filter(|(_, _, value, _)| sub_geometry_tag_key(value) == tag)
                .find_map(|(.., entry)| names(entry))
        })
        .or_else(|| names(get_value_field(get_value_field(component, "Geometry")?, "Geometry")?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tagged_variant_brings_its_own_attachment_list() {
        let object = |fields| Value::Object { type_name: "", fields, record_id: None };
        let data = |names| object(vec![("MaterialAttachments", Value::String(names))]);
        let component = object(vec![(
            "Geometry",
            object(vec![
                ("Geometry", data("trunk,arm")),
                (
                    "SubGeometry",
                    Value::Array(vec![object(vec![
                        ("Tags", Value::String("Paint_Teal")),
                        ("Geometry", data("trunk")),
                    ])]),
                ),
            ]),
        )]);
        assert_eq!(attachments_of(&component, None).as_deref(), Some("trunk,arm"));
        assert_eq!(attachments_of(&component, Some("paint_teal")).as_deref(), Some("trunk"));
        assert_eq!(attachments_of(&component, Some("absent")).as_deref(), Some("trunk,arm"));
    }

    #[test]
    fn authored_tag_spelling_matches_the_normalized_variant_selector() {
        let variants = vec![SubGeometryVariant {
            tag: "synthetic paint teal".into(),
            geometry_path: "synthetic.cga".into(),
            material_path: "synthetic.mtl".into(),
            deformer_type: String::new(),
        }];
        assert_eq!(
            select_paths(&variants, "Synthetic_Paint_Teal", "base.mtl".into()).unwrap(),
            ("synthetic.cga".into(), "synthetic.mtl".into())
        );
    }

    #[test]
    fn body_selection_preserves_inherited_material_and_ignores_nested_view_tags() {
        let variants = vec![
            SubGeometryVariant {
                tag: "male fp".into(),
                geometry_path: "view.skin".into(),
                material_path: "view.mtl".into(),
                deformer_type: String::new(),
            },
            SubGeometryVariant {
                tag: "male".into(),
                geometry_path: "body.skin".into(),
                material_path: String::new(),
                deformer_type: String::new(),
            },
            SubGeometryVariant {
                tag: "female".into(),
                geometry_path: "body2.skin".into(),
                material_path: "variant.mtl".into(),
                deformer_type: String::new(),
            },
        ];
        assert_eq!(
            select_paths(&variants, "Male", "base.mtl".into()).unwrap(),
            ("body.skin".into(), "base.mtl".into())
        );
        assert_eq!(
            select_paths(&variants, "Female", "base.mtl".into()).unwrap(),
            ("body2.skin".into(), "variant.mtl".into())
        );
        assert!(select_paths(&variants, "absent", "base.mtl".into()).is_err());
    }
}
