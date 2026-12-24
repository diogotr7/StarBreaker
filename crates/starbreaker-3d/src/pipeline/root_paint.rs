//! The attached parts that wear the paint of their ship.
//!
//! A part whose `SGeometryResourceParams.rootOverridePaint` is set takes the
//! ship's palette instead of its own, and the ship's material file when it is
//! still on the file the ship replaces: a variant ship reuses the base hull,
//! whose mesh names the base file, and DataCore names another one. That swap is
//! the one the hull makes, so its slots fit. A part on any other file (an
//! interior, a weapon) keeps it. A craft docked on the ship is its own root and
//! keeps its paint. A part without a palette of its own takes the ship's too:
//! left empty, a reader falls back to the `DefaultPalette` of its material.
//!
//! A part without the flag and without a palette of its own takes the ship's
//! palette when its material names the same `DefaultPalette` as the ship's: it is
//! drawn as a piece of the hull. When its material names another one, the part
//! stays empty and a reader uses that default. So do the parts of a docked craft:
//! they never compare with the ship that carries it.
//!
//! A wheel or tread comes from the vehicle's definition XML and has no item of
//! its own: its node carries the record of the vehicle. It follows the same
//! comparison, but it is never left empty, because the vehicle's record would then
//! give it the vehicle's palette. When its material names another `DefaultPalette`
//! it takes that one, and when it names none, the game's record for "no palette".
//!
//! [`apply_root_paint`] marks the resolved loadout, before its meshes load.

use starbreaker_datacore::database::Database;
use starbreaker_datacore::query::value::Value;
use starbreaker_datacore::types::{CigGuid, Record};
use starbreaker_p4k::MappedP4k;

use super::*;
use crate::mtl::{MtlFile, TintPalette};
use crate::types::ResolvedNode;

/// The ship's paint, as its flagged parts take it.
struct RootPaint {
    palette: Option<TintPalette>,
    /// P4k paths: the file the hull mesh names, and the one the ship wears.
    replaced_material: Option<(String, String)>,
    /// Name of the `DefaultPalette` of the ship's material.
    default_palette: Option<String>,
    /// The ship's own entity record: its wheels and treads carry it too.
    record_id: CigGuid,
}

/// What the rule reads of one attached part.
#[derive(Default)]
struct PartFacts {
    root_override_paint: bool,
    is_vehicle: bool,
    /// P4k path of the material file the part wears.
    material: Option<String>,
    /// Name of the `DefaultPalette` of its material, on a part without the flag
    /// and without a palette of its own.
    default_palette: Option<String>,
    /// On a wheel or tread: what its material draws with away from the ship.
    vehicle_part_palette: Option<TintPalette>,
}

/// Give the parts in `children` that wear the paint of their ship that paint, and
/// the wheels and treads the palette of their material.
pub(crate) fn apply_root_paint(
    db: &Database,
    p4k: &MappedP4k,
    root: &Record,
    children: &mut [ResolvedNode],
    root_geometry_path: &str,
    root_material: Option<&MtlFile>,
    root_palette: Option<&TintPalette>,
) {
    let worn = root_material.and_then(|material| material.source_path.clone());
    let replaced_material = mesh_material_path(p4k, root_geometry_path)
        .zip(worn)
        .filter(|(named, worn)| !named.eq_ignore_ascii_case(worn));
    let default_palette = root_material.and_then(material_default_palette);
    let paint = RootPaint { palette: root_palette.cloned(), replaced_material, default_palette, record_id: root.id };
    mark_parts(children, &paint, &|part| part_facts(db, p4k, part, &paint));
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
        } else if part.default_palette.is_some() && part.default_palette == paint.default_palette {
            child.root_palette = paint.palette.clone();
        } else if part.vehicle_part_palette.is_some() {
            child.root_palette = part.vehicle_part_palette;
        }
        mark_parts(&mut child.children, paint, facts);
    }
}

fn part_facts(db: &Database, p4k: &MappedP4k, part: &ResolvedNode, paint: &RootPaint) -> PartFacts {
    if part.record.id == paint.record_id {
        return vehicle_part_facts(db, p4k, part);
    }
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
    if is_vehicle {
        return PartFacts { root_override_paint, is_vehicle, ..Default::default() };
    }
    if !root_override_paint {
        let can_match = paint.palette.is_some()
            && paint.default_palette.is_some()
            && part.has_geometry
            && query_item_palette(db, &part.record, part.geometry_tag.as_deref()).is_none();
        let default_palette = part.geometry_path.as_deref().filter(|_| can_match).and_then(|geometry| {
            let (_, material) = load_nmc_and_material(p4k, geometry, part.material_path.as_deref().unwrap_or(""));
            material_default_palette(&material?)
        });
        return PartFacts { default_palette, ..Default::default() };
    }
    let authored = part.material_path.as_deref().filter(|path| !path.is_empty());
    let material = match (paint.replaced_material.is_some(), authored) {
        (false, _) => None,
        (true, Some(path)) => Some(resolve_mtl_p4k_path(path, "")),
        (true, None) => part.geometry_path.as_deref().and_then(|path| mesh_material_path(p4k, path)),
    };
    PartFacts { root_override_paint, is_vehicle, material, ..Default::default() }
}

/// Facts of a wheel or tread. The record is the vehicle's, so only the material counts.
fn vehicle_part_facts(db: &Database, p4k: &MappedP4k, part: &ResolvedNode) -> PartFacts {
    let Some(geometry) = part.geometry_path.as_deref().filter(|_| part.has_geometry) else {
        return PartFacts::default();
    };
    let (_, material) = load_nmc_and_material(p4k, geometry, part.material_path.as_deref().unwrap_or(""));
    let named = material.as_ref().and_then(|material| material.material_set.default_palette_path());
    PartFacts {
        default_palette: named.map(crate::mtl::default_palette_name),
        vehicle_part_palette: named
            .and_then(|path| resolve_tint_palette_path(db, path))
            .or_else(|| resolve_tint_palette_path(db, crate::decomposed::NO_PALETTE_RECORD)),
        ..Default::default()
    }
}

fn material_default_palette(material: &MtlFile) -> Option<String> {
    material.material_set.default_palette_path().map(crate::mtl::default_palette_name)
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

    /// The part's name lists its facts: `flag`, `craft`, `interior`, `hull_default`, `other_default`.
    fn facts(node: &ResolvedNode) -> PartFacts {
        let has = |word: &str| node.entity_name.contains(word);
        PartFacts {
            root_override_paint: has("flag"),
            is_vehicle: has("craft"),
            material: Some(if has("interior") { INTERIOR } else { BASE }.to_ascii_lowercase()),
            default_palette: ["hull_default", "other_default"].into_iter().find(|name| has(name)).map(Into::into),
            vehicle_part_palette: has("wheel").then(|| {
                let name = if has("other_default") { "other_default" } else { "default" };
                TintPalette { source_name: Some(name.into()), ..Default::default() }
            }),
        }
    }

    fn ship_paint() -> RootPaint {
        let palette = TintPalette { source_name: Some("ship".into()), ..Default::default() };
        RootPaint {
            palette: Some(palette),
            replaced_material: Some((BASE.into(), VARIANT.into())),
            default_palette: Some("hull_default".into()),
            record_id: CigGuid::EMPTY,
        }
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

    /// `gear` names no default: it stays as it is, also on a ship that names none.
    #[test]
    fn a_part_with_the_hulls_material_default_takes_the_ships_palette() {
        let parts = || {
            [
                part("nozzle hull_default", vec![]),
                part("turret other_default", vec![part("cap hull_default", vec![])]),
                part("gear", vec![]),
                part("craft hull_default", vec![part("fin hull_default", vec![])]),
            ]
        };
        let mut marked = parts();
        mark_parts(&mut marked, &ship_paint(), &facts);

        assert_eq!(marked[0].root_palette.as_ref().unwrap().source_name.as_deref(), Some("ship"));
        // Only the palette: the part keeps its material file.
        assert!(marked[0].material_path.is_none());
        assert!(marked[1].root_palette.is_none());
        assert!(marked[1].children[0].root_palette.is_some());
        assert!(marked[2].root_palette.is_none());
        // A docked craft and its parts do not compare with the ship that carries it.
        assert!(marked[3].root_palette.is_none() && marked[3].children[0].root_palette.is_none());

        let mut unnamed = parts();
        mark_parts(&mut unnamed, &RootPaint { default_palette: None, ..ship_paint() }, &facts);
        assert!(unnamed.iter().all(|part| part.root_palette.is_none()));
    }

    #[test]
    fn a_wheel_takes_the_palette_of_its_material_not_of_the_vehicle() {
        let mut parts = [
            part("tread wheel", vec![part("wheel", vec![])]),
            part("wheel hull_default", vec![]),
            part("wheel other_default", vec![]),
        ];
        let name = |part: &ResolvedNode| part.root_palette.as_ref().and_then(|palette| palette.source_name.clone());
        mark_parts(&mut parts, &ship_paint(), &facts);

        // Its material names no palette: the game's record for that, never empty.
        assert_eq!(name(&parts[0]).as_deref(), Some("default"));
        assert_eq!(name(&parts[0].children[0]).as_deref(), Some("default"));
        assert_eq!(name(&parts[1]).as_deref(), Some("ship"));
        assert_eq!(name(&parts[2]).as_deref(), Some("other_default"));

        // Neither material names one: that is no match with the hull.
        let mut unnamed = [part("wheel", vec![])];
        mark_parts(&mut unnamed, &RootPaint { default_palette: None, ..ship_paint() }, &facts);
        assert_eq!(name(&unnamed[0]).as_deref(), Some("default"));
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
