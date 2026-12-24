//! `rootOverridePaint`: the attached parts that wear the paint of their ship.
//!
//! A part whose `SGeometryResourceParams.rootOverridePaint` is set takes the
//! ship's palette instead of its own, and the ship's material file when it is
//! still on the file the ship replaces: a variant ship reuses the base hull,
//! whose mesh names the base file, and DataCore names another one. That swap is
//! the one the hull makes, so its slots fit. A part on any other file (an
//! interior, a weapon) keeps it. A craft docked on the ship is its own root and
//! keeps its paint. A part without a palette of its own takes the ship's too:
//! left empty, a reader falls back to the `DefaultPalette` of its material.
//! [`apply_root_paint`] marks the resolved loadout, before its meshes load.

use starbreaker_datacore::database::Database;
use starbreaker_datacore::query::value::Value;
use starbreaker_p4k::MappedP4k;

use super::*;
use crate::mtl::{MtlFile, TintPalette};
use crate::types::ResolvedNode;

/// The ship's paint, as its flagged parts take it.
struct RootPaint {
    palette: Option<TintPalette>,
    /// P4k paths: the file the hull mesh names, and the one the ship wears.
    replaced_material: Option<(String, String)>,
}

/// What the rule reads of one attached part.
#[derive(Default)]
struct PartFacts {
    root_override_paint: bool,
    is_vehicle: bool,
    /// P4k path of the material file the part wears.
    material: Option<String>,
}

/// Give the flagged parts in `children` the paint of the ship they are on.
pub(crate) fn apply_root_paint(
    db: &Database,
    p4k: &MappedP4k,
    children: &mut [ResolvedNode],
    root_geometry_path: &str,
    root_material: Option<&MtlFile>,
    root_palette: Option<&TintPalette>,
) {
    let worn = root_material.and_then(|material| material.source_path.clone());
    let replaced_material = mesh_material_path(p4k, root_geometry_path)
        .zip(worn)
        .filter(|(named, worn)| !named.eq_ignore_ascii_case(worn));
    let paint = RootPaint { palette: root_palette.cloned(), replaced_material };
    mark_parts(children, &paint, &|part| part_facts(db, p4k, part, paint.replaced_material.is_some()));
}

fn mark_parts(children: &mut [ResolvedNode], paint: &RootPaint, facts: &dyn Fn(&ResolvedNode) -> PartFacts) {
    for child in children {
        let part = facts(child);
        if part.is_vehicle {
            continue;
        }
        if part.root_override_paint {
            child.root_palette = paint.palette.clone();
            if let (Some((named, worn)), Some(own)) = (&paint.replaced_material, &part.material)
                && own.eq_ignore_ascii_case(named)
            {
                log::info!("  rootOverridePaint: {} material {own} -> {worn}", child.entity_name);
                child.material_path = Some(worn.clone());
            }
        }
        mark_parts(&mut child.children, paint, facts);
    }
}

fn part_facts(db: &Database, p4k: &MappedP4k, part: &ResolvedNode, needs_material: bool) -> PartFacts {
    let has = |path: &str| {
        db.compile_path::<Value>(part.record.struct_id(), path)
            .and_then(|compiled| db.query::<Value>(&compiled, &part.record))
            .is_ok_and(|components| !components.is_empty())
    };
    let root_override_paint = db
        .compile_path::<bool>(part.record.struct_id(), "Components[SGeometryResourceParams].rootOverridePaint")
        .and_then(|compiled| db.query::<bool>(&compiled, &part.record))
        .is_ok_and(|flags| flags.contains(&true));
    let is_vehicle = has("Components[VehicleComponentParams]");
    if !root_override_paint || is_vehicle {
        return PartFacts { root_override_paint, is_vehicle, ..Default::default() };
    }
    let authored = part.material_path.as_deref().filter(|path| !path.is_empty());
    let material = match (needs_material, authored) {
        (false, _) => None,
        (true, Some(path)) => Some(resolve_mtl_p4k_path(path, "")),
        (true, None) => part.geometry_path.as_deref().and_then(|path| mesh_material_path(p4k, path)),
    };
    PartFacts { root_override_paint, is_vehicle, material }
}

/// P4k path of the material file that a geometry file names.
fn mesh_material_path(p4k: &MappedP4k, geometry_path: &str) -> Option<String> {
    let path = datacore_path_to_p4k(geometry_path);
    let name = crate::mtl::extract_mtl_name(&crate::socpak::read_geometry_file(p4k, &path)?)?;
    Some(resolve_mtl_p4k_path(&name, &path))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = r"Data\ships\base_ext.mtl";
    const VARIANT: &str = r"Data\ships\variant_ext.mtl";
    const INTERIOR: &str = r"Data\ships\base_int.mtl";

    fn part(name: &str, children: Vec<ResolvedNode>) -> ResolvedNode {
        let mut node = crate::pipeline::tests::resolved_node(name, "port", true, false, children);
        node.material_path = None;
        node
    }

    /// The part's name lists its facts: `flag`, `craft`, `interior`.
    fn facts(node: &ResolvedNode) -> PartFacts {
        let has = |word: &str| node.entity_name.contains(word);
        PartFacts {
            root_override_paint: has("flag"),
            is_vehicle: has("craft"),
            material: Some(if has("interior") { INTERIOR } else { BASE }.to_ascii_lowercase()),
        }
    }

    fn ship_paint() -> RootPaint {
        let palette = TintPalette { source_name: Some("ship".into()), ..Default::default() };
        RootPaint { palette: Some(palette), replaced_material: Some((BASE.into(), VARIANT.into())) }
    }

    #[test]
    fn a_flagged_part_on_the_replaced_file_takes_the_ships_file_and_palette() {
        let mut parts = [part("door flag", vec![]), part("gear", vec![])];
        mark_parts(&mut parts, &ship_paint(), &facts);

        assert_eq!(parts[0].material_path.as_deref(), Some(VARIANT));
        assert_eq!(parts[0].root_palette.as_ref().unwrap().source_name.as_deref(), Some("ship"));
        // No flag: nothing changes.
        assert!(parts[1].material_path.is_none() && parts[1].root_palette.is_none());
    }

    #[test]
    fn a_part_on_another_file_keeps_it_and_still_takes_the_palette() {
        let mut parts = [part("dashboard flag interior", vec![])];
        mark_parts(&mut parts, &ship_paint(), &facts);

        assert!(parts[0].material_path.is_none());
        assert!(parts[0].root_palette.is_some());
    }

    #[test]
    fn the_rule_goes_through_an_unflagged_mount_and_stops_at_a_docked_craft() {
        let mut parts = [
            part("mount", vec![part("turret flag", vec![])]),
            part("craft flag", vec![part("fin flag", vec![])]),
        ];
        mark_parts(&mut parts, &ship_paint(), &facts);

        assert_eq!(parts[0].children[0].material_path.as_deref(), Some(VARIANT));
        for own_paint in [&parts[1], &parts[1].children[0]] {
            assert!(own_paint.material_path.is_none() && own_paint.root_palette.is_none());
        }
    }
}
