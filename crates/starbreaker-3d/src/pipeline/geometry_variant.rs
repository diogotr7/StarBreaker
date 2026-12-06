//! Select an explicit root geometry and material variant using DataCore's
//! canonical subgeometry tag rules. Missing selectors remain errors.

use crate::error::Error;
use starbreaker_datacore::loadout::{EntityIndex, SubGeometryVariant, sub_geometry_tag_key};
use starbreaker_datacore::{database::Database, types::Record};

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

#[cfg(test)]
mod tests {
    use super::*;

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
