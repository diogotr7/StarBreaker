//! The attached parts that wear the paint of their ship.
//!
//! A part whose `SGeometryResourceParams.rootOverridePaint` is set takes the
//! ship's palette instead of its own, and the ship's material file when it is
//! still on the file the ship replaces: a variant ship reuses the base hull,
//! whose mesh names the base file, and DataCore names another one. That swap is
//! the one the hull makes, so its slots fit. A part on any other file (an
//! interior, a weapon) keeps it, with one exception: a variant with a hull mesh
//! of its own replaces nothing, yet its parts can still name the paint of a
//! sister ship. Such a part takes the ship's file when a vehicle record names the
//! part's file as a hull paint ([`hull_paints`]) and each slot its mesh uses has
//! the same shader in the ship's file ([`slots_fit`]; slot names differ between
//! sister files, their order does not). A craft docked on the ship is its own root and
//! keeps its paint. A part without a palette of its own takes the ship's too:
//! left empty, a reader falls back to the `DefaultPalette` of its material.
//!
//! A part without the flag and without a palette of its own takes the ship's
//! palette when it wears the same material file as the ship: it is drawn as a
//! piece of the hull. The full path counts, because two folders can hold files of
//! one name. On any other file the part stays empty and a reader uses the
//! `DefaultPalette` of the part's material, also when the ship's material names the
//! same one. So do the parts of a docked craft: they never compare with the ship
//! that carries it.
//!
//! A wheel or tread comes from the vehicle's definition XML and has no item of
//! its own: its node carries the record of the vehicle. It takes the ship's palette
//! when its material names the same `DefaultPalette` as the ship's. It is never left
//! empty, because the vehicle's record would then give it the vehicle's palette:
//! when its material names another `DefaultPalette` it takes that one, and when it
//! names none, the game's record for "no palette".
//!
//! [`apply_root_paint`] marks the resolved loadout, before its meshes load.

use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};

use starbreaker_datacore::database::Database;
use starbreaker_datacore::query::value::Value;
use starbreaker_datacore::types::{CigGuid, Record};
use starbreaker_p4k::MappedP4k;

use super::*;
use crate::mtl::{MtlFile, SubMaterial, TintPalette};
use crate::types::ResolvedNode;

/// The ship's paint, as its flagged parts take it.
struct RootPaint {
    palette: Option<TintPalette>,
    /// P4k path of the material file the ship wears.
    worn: Option<String>,
    /// P4k path of the file the hull mesh names, when the ship wears another one.
    replaced: Option<String>,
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
    /// P4k path of the material file the part wears. Without the flag: only on a
    /// part without a palette of its own.
    material: Option<String>,
    /// On a wheel or tread: name of the `DefaultPalette` of its material.
    default_palette: Option<String>,
    /// On a wheel or tread: what its material draws with away from the ship.
    vehicle_part_palette: Option<TintPalette>,
    /// That file is the paint of a sister hull, and the ship's file fits the part.
    wears_sister_paint: bool,
}

/// What the rules read from the archive and the records, kept for all paints of a ship.
#[derive(Default)]
pub(crate) struct PartFiles {
    hull_paints: OnceCell<HashSet<String>>,
    /// Geometry path -> [`mesh_material_path`].
    named: RefCell<HashMap<String, Option<String>>>,
    /// Geometry and material path -> source path and `DefaultPalette` of the file in use.
    worn: RefCell<HashMap<(String, String), WornFile>>,
    /// Geometry path, the part's file and the ship's file -> [`part_fits`].
    fits: RefCell<HashMap<(Option<String>, String, Option<String>), bool>>,
}

#[derive(Clone, Default)]
struct WornFile {
    source_path: Option<String>,
    default_palette_path: Option<String>,
}

impl PartFiles {
    fn named(&self, p4k: &MappedP4k, geometry: &str) -> Option<String> {
        self.named.borrow_mut().entry(geometry.into()).or_insert_with(|| mesh_material_path(p4k, geometry)).clone()
    }

    fn worn(&self, p4k: &MappedP4k, geometry: &str, material: &str) -> WornFile {
        let load = || {
            let (_, material) = load_nmc_and_material(p4k, geometry, material);
            material.map_or_else(WornFile::default, |material| WornFile {
                default_palette_path: material.material_set.default_palette_path().map(str::to_owned),
                source_path: material.source_path,
            })
        };
        self.worn.borrow_mut().entry((geometry.into(), material.into())).or_insert_with(load).clone()
    }

    fn fits(&self, p4k: &MappedP4k, part: &ResolvedNode, own: &str, ship: &MtlFile) -> bool {
        let key = (part.geometry_path.clone(), own.to_owned(), ship.source_path.clone());
        *self.fits.borrow_mut().entry(key).or_insert_with(|| part_fits(p4k, part, own, ship))
    }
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
    files: &PartFiles,
) {
    let worn = root_material.and_then(|material| material.source_path.clone());
    let named = files.named(p4k, root_geometry_path);
    let own_hull = named.as_ref().zip(worn.as_ref()).is_some_and(|(named, worn)| named.eq_ignore_ascii_case(worn));
    let replaced = named.filter(|_| worn.is_some() && !own_hull);
    let default_palette = root_material.and_then(material_default_palette);
    let paint = RootPaint { palette: root_palette.cloned(), worn, replaced, default_palette, record_id: root.id };
    mark_parts(children, &paint, &|part| {
        let mut facts = part_facts(db, p4k, part, &paint, files);
        if own_hull
            && facts.root_override_paint
            && let (Some(own), Some(ship)) = (&facts.material, root_material)
        {
            facts.wears_sister_paint = !paint.worn.as_ref().is_some_and(|worn| worn.eq_ignore_ascii_case(own))
                && files.hull_paints.get_or_init(|| hull_paints(db)).contains(&own.to_ascii_lowercase())
                && files.fits(p4k, part, own, ship);
        }
        facts
    });
}

fn mark_parts(children: &mut [ResolvedNode], paint: &RootPaint, facts: &dyn Fn(&ResolvedNode) -> PartFacts) {
    for child in children {
        let part = facts(child);
        if part.is_vehicle {
            continue;
        }
        if part.root_override_paint {
            child.root_palette = paint.palette.clone();
            if let (Some(worn), Some(own)) = (&paint.worn, &part.material)
                && (part.wears_sister_paint
                    || paint.replaced.as_ref().is_some_and(|named| own.eq_ignore_ascii_case(named)))
            {
                log::info!("  rootOverridePaint: {} material {own} -> {worn}", child.entity_name);
                child.material_path = Some(worn.clone());
            }
        } else if part.vehicle_part_palette.is_some() {
            let hull_default = part.default_palette.is_some() && part.default_palette == paint.default_palette;
            child.root_palette = if hull_default { paint.palette.clone() } else { part.vehicle_part_palette };
        } else if part.material.zip(paint.worn.as_ref()).is_some_and(|(own, worn)| own.eq_ignore_ascii_case(worn)) {
            child.root_palette = paint.palette.clone();
        }
        mark_parts(&mut child.children, paint, facts);
    }
}

fn part_facts(db: &Database, p4k: &MappedP4k, part: &ResolvedNode, paint: &RootPaint, files: &PartFiles) -> PartFacts {
    if part.record.id == paint.record_id {
        return vehicle_part_facts(db, p4k, part, files);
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
            && paint.worn.is_some()
            && part.has_geometry
            && query_item_palette(db, &part.record, part.geometry_tag.as_deref()).is_none();
        let material = part.geometry_path.as_deref().filter(|_| can_match).and_then(|geometry| {
            files.worn(p4k, geometry, part.material_path.as_deref().unwrap_or("")).source_path
        });
        return PartFacts { material, ..Default::default() };
    }
    let authored = part.material_path.as_deref().filter(|path| !path.is_empty());
    let material = match (paint.worn.is_some(), authored) {
        (false, _) => None,
        (true, Some(path)) => Some(resolve_mtl_p4k_path(path, "")),
        (true, None) => part.geometry_path.as_deref().and_then(|path| files.named(p4k, path)),
    };
    PartFacts { root_override_paint, is_vehicle, material, ..Default::default() }
}

/// Facts of a wheel or tread. The record is the vehicle's, so only the material counts.
fn vehicle_part_facts(db: &Database, p4k: &MappedP4k, part: &ResolvedNode, files: &PartFiles) -> PartFacts {
    let Some(geometry) = part.geometry_path.as_deref().filter(|_| part.has_geometry) else {
        return PartFacts::default();
    };
    let material = files.worn(p4k, geometry, part.material_path.as_deref().unwrap_or(""));
    let named = material.default_palette_path.as_deref();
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

/// Lower-case P4k paths of the material files that the vehicle records name for
/// their hulls: the default one and those of the paints.
fn hull_paints(db: &Database) -> HashSet<String> {
    let mut paints = HashSet::new();
    for record in db.records_by_type_name("EntityClassDefinition") {
        let query = |path: &str| {
            db.compile_path::<Value>(record.struct_id(), path)
                .and_then(|compiled| db.query::<Value>(&compiled, record))
                .unwrap_or_default()
        };
        if query("Components[VehicleComponentParams]").is_empty() {
            continue;
        }
        for node in query("Components[SGeometryResourceParams].Geometry") {
            collect_paints(&node, &mut paints);
        }
    }
    paints
}

fn collect_paints(node: &Value, paints: &mut HashSet<String>) {
    let path = get_value_field(node, "Geometry")
        .and_then(|geometry| get_value_field(geometry, "Material"))
        .and_then(|material| get_value_string(material, "path"))
        .filter(|path| !path.is_empty());
    if let Some(path) = path {
        paints.insert(resolve_mtl_p4k_path(path, "").to_ascii_lowercase());
    }
    for variant in get_value_array(node, "SubGeometry").into_iter().flatten() {
        collect_paints(variant, paints);
    }
}

/// Whether the ship's file can serve the mesh of `part`, now on the file `own`.
fn part_fits(p4k: &MappedP4k, part: &ResolvedNode, own: &str, ship: &MtlFile) -> bool {
    let used = part.geometry_path.as_deref().and_then(|geometry| {
        let path = datacore_path_to_p4k(geometry);
        let bytes = crate::socpak::read_geometry_file(p4k, &resolve_companion_path(p4k, &path, 0))
            .or_else(|| crate::socpak::read_geometry_file(p4k, &path))?;
        let mesh = crate::parse_skin(&bytes).ok()?;
        Some(mesh.submeshes.iter().map(|submesh| submesh.material_id as usize).collect::<HashSet<_>>())
    });
    used.zip(try_load_mtl(p4k, own))
        .is_some_and(|(used, own)| slots_fit(&used, &own.materials, &ship.materials))
}

/// Every used slot exists in both files, with the same shader.
fn slots_fit(used: &HashSet<usize>, own: &[SubMaterial], ship: &[SubMaterial]) -> bool {
    !used.is_empty()
        && used.iter().all(|&slot| {
            own.get(slot).zip(ship.get(slot)).is_some_and(|(a, b)| a.shader_family_name().eq_ignore_ascii_case(&b.shader_family_name()))
        })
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
    const NAMESAKE: &str = r"Data\ships\sister\variant_ext.mtl";
    const INTERIOR: &str = r"Data\ships\base_int.mtl";

    fn part(name: &str, children: Vec<ResolvedNode>) -> ResolvedNode {
        let mut node = crate::pipeline::tests::resolved_node(name, "port", true, false, children);
        node.material_path = None;
        node
    }

    /// The part's name lists its facts: `flag`, `craft`, `wheel`, its file (`hull_file`,
    /// `namesake`, `interior`, else the base file) and `hull_default` or `other_default`.
    fn facts(node: &ResolvedNode) -> PartFacts {
        let has = |word: &str| node.entity_name.contains(word);
        let files = [("hull_file", VARIANT), ("namesake", NAMESAKE), ("interior", INTERIOR)];
        let file = files.into_iter().find(|(word, _)| has(word)).map_or(BASE, |(_, file)| file);
        PartFacts {
            root_override_paint: has("flag"),
            is_vehicle: has("craft"),
            material: Some(file.to_ascii_lowercase()),
            default_palette: ["hull_default", "other_default"].into_iter().find(|name| has(name)).map(Into::into),
            vehicle_part_palette: has("wheel").then(|| {
                let name = if has("other_default") { "other_default" } else { "default" };
                TintPalette { source_name: Some(name.into()), ..Default::default() }
            }),
            wears_sister_paint: has("sister"),
        }
    }

    fn ship_paint() -> RootPaint {
        let palette = TintPalette { source_name: Some("ship".into()), ..Default::default() };
        RootPaint {
            palette: Some(palette),
            worn: Some(VARIANT.into()),
            replaced: Some(BASE.into()),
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

    /// The name of the default palette decides nothing: `hook` shares the hull's.
    #[test]
    fn a_part_takes_the_ships_palette_only_on_the_ships_material_file() {
        let mut parts = [
            part("nozzle hull_file hull_default", vec![]),
            part("turret interior other_default", vec![part("cap hull_file hull_default", vec![])]),
            part("hook hull_default", vec![]),
            part("door namesake hull_default", vec![]),
            part("craft hull_file", vec![part("fin hull_file", vec![])]),
        ];
        mark_parts(&mut parts, &ship_paint(), &facts);

        assert_eq!(parts[0].root_palette.as_ref().unwrap().source_name.as_deref(), Some("ship"));
        // Only the palette: the part keeps its material file.
        assert!(parts[0].material_path.is_none());
        assert!(parts[1].root_palette.is_none());
        assert!(parts[1].children[0].root_palette.is_some());
        assert!(parts[2].root_palette.is_none());
        // Same file name in another folder: another file.
        assert!(parts[3].root_palette.is_none());
        // A docked craft and its parts do not compare with the ship that carries it.
        assert!(parts[4].root_palette.is_none() && parts[4].children[0].root_palette.is_none());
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

    #[test]
    fn on_a_hull_that_replaces_nothing_only_a_sister_paint_gives_way() {
        let paint = RootPaint { replaced: None, ..ship_paint() };
        let mut parts = [part("door flag sister", vec![]), part("lift flag", vec![]), part("gear sister", vec![])];
        mark_parts(&mut parts, &paint, &facts);

        assert_eq!(parts[0].material_path.as_deref(), Some(VARIANT));
        // Not a sister paint, or no flag: the file stays.
        assert!(parts[1].material_path.is_none() && parts[2].material_path.is_none());
    }

    #[test]
    fn slots_fit_by_position_and_shader_not_by_name() {
        let file = |slots: &str| {
            let xml = format!("<Material><SubMaterials>{slots}</SubMaterials></Material>");
            crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).unwrap().materials
        };
        let door = file(r#"<Material Name="Paint_Secondary" Shader="LayerBlend_V2"/><Material Name="trim" Shader="Illum"/>"#);
        let ship = file(r#"<Material Name="Paint_Blue" Shader="Layerblend_v2"/><Material Name="proxy" Shader="NoDraw"/>"#);
        let used = |slots: &[usize]| slots.iter().copied().collect::<HashSet<_>>();

        assert!(slots_fit(&used(&[0]), &door, &ship));
        // Slot 1 would turn invisible, slot 2 is missing, and no slot proves nothing.
        assert!(!slots_fit(&used(&[0, 1]), &door, &ship));
        assert!(!slots_fit(&used(&[0, 2]), &door, &ship));
        assert!(!slots_fit(&used(&[]), &door, &ship));
    }
}
