//! What a paint makes of a ship: the material and palette of the hull and of each
//! attached part.
//!
//! [`ShipPainter::wear`] is the one function for this. The export calls it for the
//! equipped paint, and once more for each paint of [`ShipPainter::paints`] on the same
//! parts without paint ([`without_paint`]), so the list and the equipped paint follow
//! the same rules.
//!
//! A paint item (`AttachDef.Type` `Paints`) names a tag (`@Paint_Gladius_X`). The tag
//! selects an entry of the ship, in `SubGeometry` or in `materialVariants`
//! ([`paint_entries`]), and the same on each part that has an entry for the tag
//! (`starbreaker_datacore::loadout::host_painted_look`). Parts that wear the paint of
//! their ship follow the hull ([`super::root_paint`]).
//!
//! The body of a power suit is a mesh merged from the parts of a `.cdf`. Only the parts that the paint
//! lists wear its file ([`paint_parts`]).
//!
//! The paints of a ship ([`paint_tags`]) are its tagged entries. One is left out when
//! only paint items for another ship select it: the 300i also authors the paints of the
//! 315p. An item fits when it has every tag that the `Paints` port of the ship requires
//! ([`paint_port_tags`]: the vehicle XML, with its modification applied, or DataCore).
//!
//! [`ShipPainter::paint_list`] makes the records of the paint list, and
//! [`cover_mesh_slots`] gives their material files a material for each slot of the mesh.

use std::collections::{HashMap, HashSet};

use rayon::prelude::*;
use starbreaker_datacore::database::Database;
use starbreaker_datacore::loadout::{LoadoutNode, PartLook, equipped_paint, host_painted_look};
use starbreaker_datacore::query::value::Value;
use starbreaker_datacore::types::{CigGuid, Record};
use starbreaker_p4k::MappedP4k;

use super::palette::{extract_subgeometry_palette, get_value_array, get_value_field, get_value_string, paint_entries};
use super::root_paint::{PartFiles, apply_root_paint};
use super::geometry_variant::{entry_attachments, entry_material};
use super::*;
use crate::material_slots::{load_default_material, paint_parts};
use crate::mtl::{MtlFile, PaintOverrideInfo, PaintVariant, PartPaint, TintPalette};
use crate::types::ResolvedNode;

/// One paint of a ship.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ShipPaint {
    /// Selects the paint's entry on the ship and on its parts.
    pub(crate) tag: String,
    /// Entity name of the paint item; `None` when no item selects the tag.
    pub(crate) item: Option<String>,
}

/// The hull in one paint.
#[derive(Debug, Clone, Default)]
pub(crate) struct HullLook {
    pub(crate) palette: Option<TintPalette>,
    pub(crate) materials: Option<MtlFile>,
    /// The entry of the ship that the paint selects; `None` when it has none.
    pub(crate) entry: Option<PaintOverrideInfo>,
}

/// The ship to paint: its record, hull mesh and look without a paint.
pub(crate) struct ShipPainter<'a> {
    pub(crate) db: &'a Database<'a>,
    pub(crate) p4k: &'a MappedP4k,
    pub(crate) record: &'a Record,
    pub(crate) geometry_path: &'a str,
    pub(crate) palette: Option<TintPalette>,
    pub(crate) materials: Option<MtlFile>,
    components: Vec<Value<'a>>,
    files: PartFiles,
}

impl<'a> ShipPainter<'a> {
    pub(crate) fn new(
        db: &'a Database<'a>,
        p4k: &'a MappedP4k,
        record: &'a Record,
        geometry_path: &'a str,
        palette: Option<TintPalette>,
        materials: Option<MtlFile>,
    ) -> Self {
        let components = query_values(db, record, "Components[SGeometryResourceParams]");
        Self { db, p4k, record, geometry_path, palette, materials, components, files: PartFiles::default() }
    }

    /// Paint the ship: the look of the hull is returned, `parts` get theirs. `parts`
    /// is a tree fresh from the loadout, or [`without_paint`]. `source_name` names the
    /// palette of the paint. Without a paint the ship's own look goes to the parts.
    pub(crate) fn wear(&self, paint: Option<(&str, &str)>, parts: &mut [ResolvedNode]) -> Result<HullLook, Error> {
        let (mut hull, attachments) = match paint {
            Some((tag, source_name)) => {
                wear_host_paint(self.db, parts, tag);
                self.hull(tag, source_name)
            }
            None => (HullLook { palette: self.palette.clone(), materials: self.materials.clone(), entry: None }, None),
        };
        apply_root_paint(
            self.db, self.p4k, self.record, parts, self.geometry_path,
            hull.materials.as_ref(), hull.palette.as_ref(), &self.files,
        );
        // Only now: the parts compare with the file that the paint names.
        if let (Some(own), Some(attachments)) = (&self.materials, attachments) {
            hull.materials = hull
                .materials
                .map(|paint| paint_parts(own, paint, attachments, || load_default_material(self.p4k)))
                .transpose()?;
        }
        Ok(hull)
    }

    /// The hull in the paint `tag`. What the entry does not author stays the ship's own.
    /// With the material file of the paint, also the attachments that wear it.
    fn hull(&self, tag: &str, source_name: &str) -> (HullLook, Option<&str>) {
        let own = || (self.palette.clone(), self.materials.clone());
        let entry = self
            .components
            .iter()
            .flat_map(|component| paint_entries(component))
            .find(|(_, _, authored, _)| authored.trim().eq_ignore_ascii_case(tag));
        let Some((list, index, authored, entry)) = entry else {
            let (palette, materials) = own();
            return (HullLook { palette, materials, entry: None }, None);
        };
        log::debug!("  paint '{tag}' is {list}[{index}]");
        let path = entry_material(entry).map(datacore_path_to_p4k);
        let paint_file = path.as_deref().and_then(|path| try_load_mtl(self.p4k, path));
        let attachments = paint_file.is_some().then(|| entry_attachments(entry));
        let (own_palette, own_materials) = own();
        let look = HullLook {
            palette: extract_subgeometry_palette(entry, Some(source_name.to_string())).or(own_palette),
            materials: paint_file.or(own_materials),
            entry: Some(PaintOverrideInfo {
                paint_item_name: source_name.to_string(),
                subgeometry_tag: authored.to_string(),
                subgeometry_index: index,
                material_path: path.map(|path| path.replace('\\', "/")),
            }),
        };
        (look, attachments)
    }

    /// The paints of the ship. `equipped` is always one of them when the ship has an
    /// entry for it.
    pub(crate) fn paints(&self, equipped: Option<&str>) -> Vec<ShipPaint> {
        let entries = self
            .components
            .iter()
            .flat_map(|component| paint_entries(component))
            .map(|(_, _, tag, _)| tag.trim());
        paint_tags(entries, &paint_items(self.db), &paint_port_tags(self.db, self.p4k, self.record), equipped)
    }
}

/// The equipped paint of `children`: its item and the tag it selects.
pub(crate) fn equipped_paint_tag(db: &Database, children: &[LoadoutNode]) -> Option<(String, String)> {
    let (item, tag) = equipped_paint(db, children)?;
    if tag.is_none() {
        log::info!("  paint '{}' has no @Tag, using the ship's own look", item.entity_name);
    }
    Some((item.entity_name.clone(), tag?))
}

/// A copy of the parts of a loadout that any paint can go on ([`ShipPainter::wear`]).
/// Holds no meshes. Take it before the first `wear`: that one gives parts the hull's look.
pub(crate) fn without_paint(parts: &[ResolvedNode]) -> Vec<ResolvedNode> {
    parts
        .iter()
        .map(|part| {
            let mut own = part.clone_shallow();
            own.children = without_paint(&part.children);
            own
        })
        .collect()
}

/// Give the parts that have a variant for the paint `tag` its look, and the others
/// their own, whatever paint they wear now.
fn wear_host_paint(db: &Database, parts: &mut [ResolvedNode], tag: &str) {
    for part in parts {
        let own = part.unpainted.clone().unwrap_or_else(|| PartLook {
            material_path: part.material_path.clone(),
            geometry_tag: part.geometry_tag.clone(),
        });
        let (look, passes_tag_on) = host_painted_look(db, &part.record, &own, tag);
        part.material_path = look.material_path;
        part.geometry_tag = look.geometry_tag;
        part.unpainted = Some(own);
        if passes_tag_on {
            wear_host_paint(db, &mut part.children, tag);
        }
    }
}

/// A paint item: its `AttachDef.Tags`, and the tag it selects (`@Tag`).
struct PaintItem {
    name: String,
    tags: HashSet<String>,
    selects: Option<String>,
}

/// Whether the item can go in one of the ports: a port takes an item with all its tags.
fn fits(item: &PaintItem, ports: &[Vec<String>]) -> bool {
    ports.iter().any(|required| required.iter().all(|tag| item.tags.contains(tag)))
}

/// The paints among the `entries` (tags, in authored order) of a ship. The first of two
/// equal tags counts. An entry with no item stays: nothing says that it is another
/// ship's. So do all entries of a ship without a paint port.
fn paint_tags<'v>(
    entries: impl Iterator<Item = &'v str>,
    items: &[PaintItem],
    ports: &[Vec<String>],
    equipped: Option<&str>,
) -> Vec<ShipPaint> {
    let mut seen = HashSet::new();
    let mut paints = Vec::new();
    for tag in entries {
        let key = tag.to_ascii_lowercase();
        if tag.is_empty() || !seen.insert(key.clone()) {
            continue;
        }
        let selecting: Vec<_> = items.iter().filter(|item| item.selects.as_ref() == Some(&key)).collect();
        let fitting = selecting.iter().find(|item| fits(item, ports));
        let is_equipped = equipped.is_some_and(|equipped| equipped.eq_ignore_ascii_case(tag));
        if fitting.is_none() && !selecting.is_empty() && !ports.is_empty() && !is_equipped {
            log::info!("  paint '{tag}' is for another ship");
            continue;
        }
        let item = fitting.or(selecting.first()).map(|item| item.name.clone());
        paints.push(ShipPaint { tag: tag.to_string(), item });
    }
    paints
}

fn query_values<'a>(db: &'a Database<'a>, record: &Record, path: &str) -> Vec<Value<'a>> {
    db.compile_path::<Value>(record.struct_id(), path)
        .and_then(|compiled| db.query::<Value>(&compiled, record))
        .unwrap_or_default()
}

fn words(value: &str) -> impl Iterator<Item = String> + '_ {
    value.split_whitespace().map(str::to_ascii_lowercase)
}

/// The paint items of the game, templates included.
fn paint_items(db: &Database) -> Vec<PaintItem> {
    db.records_by_type_name("EntityClassDefinition")
        .filter(|record| db.is_main_record(record))
        .filter(|record| {
            db.resolve_string(record.file_name_offset).to_lowercase().contains("entities/scitem/ships/paints/")
        })
        .filter(|record| entity_record_attach_def_type(db, record).as_deref() == Some("Paints"))
        .map(|record| {
            let tags = starbreaker_datacore::material_variants::item_tags(db, record);
            let name = db.resolve_string2(record.name_offset);
            PaintItem {
                name: name.rsplit('.').next().unwrap_or(name).to_string(),
                selects: words(&tags).find_map(|tag| tag.strip_prefix('@').map(str::to_string)),
                tags: words(&tags).collect(),
            }
        })
        .collect()
}

/// The tags that each paint port of the ship requires of an item, lower case.
fn paint_port_tags(db: &Database, p4k: &MappedP4k, record: &Record) -> Vec<Vec<String>> {
    let mut ports = HashMap::new();
    super::vehicle_xml::visit_vehicle_xml(db, p4k, record, |xml, _| {
        super::vehicle_xml::collect_paint_ports(xml, xml.root(), &mut ports);
    });
    for container in query_values(db, record, "Components[SItemPortContainerComponentParams]") {
        for port in get_value_array(&container, "Ports").into_iter().flatten() {
            let takes_paint = get_value_array(port, "Types").into_iter().flatten().any(|accepted| {
                matches!(get_value_field(accepted, "Type"), Some(Value::Enum("Paints") | Value::String("Paints")))
            });
            if let Some(name) = get_value_string(port, "Name").filter(|_| takes_paint) {
                let required = get_value_string(port, "RequiredPortTags").unwrap_or("");
                ports.insert(name.to_ascii_lowercase(), required.to_string());
            }
        }
    }
    ports.values().map(|required| words(required).collect()).collect()
}

/// The parts that look different in a paint than in the exported scene. `scene` and
/// `painted` are the same tree in the equipped paint and in the paint; `payloads` maps
/// a part (depth-first index) to its index in the scene's children. The flag tells
/// whether another entry of the part draws, so its material file must be loaded.
fn changed_parts<'n>(
    scene: &[ResolvedNode],
    painted: &'n [ResolvedNode],
    payloads: &HashMap<usize, usize>,
) -> Vec<(usize, &'n ResolvedNode, bool)> {
    fn flatten<'n>(parts: &'n [ResolvedNode], out: &mut Vec<&'n ResolvedNode>) {
        for part in parts {
            out.push(part);
            flatten(&part.children, out);
        }
    }
    let (mut before, mut after) = (Vec::new(), Vec::new());
    flatten(scene, &mut before);
    flatten(painted, &mut after);
    before
        .into_iter()
        .zip(after)
        .enumerate()
        .filter_map(|(index, (before, after))| {
            let child = *payloads.get(&index).filter(|_| after.has_geometry)?;
            let same = |a: &Option<String>, b: &Option<String>| {
                a.as_deref().unwrap_or("").eq_ignore_ascii_case(b.as_deref().unwrap_or(""))
            };
            let new_entry = !same(&before.material_path, &after.material_path)
                || !same(&before.geometry_tag, &after.geometry_tag);
            // The ship's palette is another one in each paint.
            let changed = new_entry || before.root_palette.is_some() || after.root_palette.is_some();
            changed.then_some((child, after, new_entry))
        })
        .collect()
}

/// The exported scene, in the equipped paint, that the paint list compares with.
pub(crate) struct PaintedScene<'s> {
    /// The parts of the loadout.
    pub(crate) parts: &'s [ResolvedNode],
    /// The same parts, [`without_paint`].
    pub(crate) unpainted: &'s [ResolvedNode],
    /// A part (depth-first index) -> its index in the scene's children.
    pub(crate) payloads: HashMap<usize, usize>,
    /// The first children of the scene: landing gears, which take the ship's palette.
    pub(crate) gears: usize,
    /// Tag of the equipped paint.
    pub(crate) equipped: Option<&'s str>,
    /// The hull wears a material file that the equipped paint brings.
    pub(crate) hull_file_is_paint: bool,
}

/// `palette/...` of a paint, from its tag, and the same without the prefix.
fn canonical_tag(tag: &str) -> String {
    let id: String = tag
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' { ch.to_ascii_lowercase() } else { '_' })
        .collect();
    id.strip_prefix("paint_").map(str::to_string).unwrap_or(id)
}

impl ShipPainter<'_> {
    /// The paint list of the export: every paint of the ship, with the hull and the
    /// parts that look different from `scene`.
    pub(crate) fn paint_list(
        &self,
        scene: &PaintedScene,
        opts: &ExportOptions,
        display_names: &HashMap<String, String>,
    ) -> Result<Vec<PaintVariant>, Error> {
        let paints = self.paints(scene.equipped);
        let mut trees = Vec::with_capacity(paints.len());
        let hulls: Vec<_> = paints
            .iter()
            .map(|paint| {
                let mut parts = without_paint(scene.unpainted);
                let hull = self.wear(Some((&paint.tag, &canonical_tag(&paint.tag))), &mut parts)?;
                trees.push(parts);
                Ok(hull)
            })
            .collect::<Result<_, Error>>()?;
        let parts = part_paints(self.db, self.p4k, opts, scene.parts, &trees, &scene.payloads);
        let variants = paints
            .into_iter()
            .zip(hulls)
            .zip(parts)
            .map(|((paint, hull), parts)| {
                let canonical = canonical_tag(&paint.tag);
                let display_name = [paint.item.as_deref().unwrap_or(""), canonical.as_str()]
                    .iter()
                    .find_map(|name| display_names.get(&name.to_ascii_lowercase()).cloned());
                let palette = hull.palette.map(|mut palette| {
                    if palette.display_name.is_none() {
                        palette.display_name = display_name.clone();
                    }
                    palette
                });
                let authored_file = hull.entry.and_then(|entry| entry.material_path);
                // Without a file of its own the paint shows the ship's, which the scene
                // does not have when the equipped paint brought another one.
                let materials =
                    hull.materials.filter(|_| authored_file.is_some() || scene.hull_file_is_paint);
                let gears = (0..scene.gears).map(|child| PartPaint {
                    child,
                    material_path: String::new(),
                    materials: None,
                    palette: palette.clone(),
                });
                PaintVariant {
                    palette_id: Some(format!("palette/{canonical}")),
                    display_name,
                    material_path: authored_file
                        .or_else(|| Some(materials.as_ref()?.source_path.as_ref()?.replace('\\', "/"))),
                    parts: gears.chain(parts).collect(),
                    is_equipped: scene.equipped.is_some_and(|equipped| equipped.eq_ignore_ascii_case(&paint.tag)),
                    subgeometry_tag: paint.tag,
                    palette,
                    materials,
                }
            })
            .collect();
        Ok(variants)
    }
}

/// The part records of each paint in `painted`, against the `scene` in the equipped
/// paint. Materials load the way the scene's do ([`load_child_payload_asset`]), each
/// distinct one once.
fn part_paints(
    db: &Database,
    p4k: &MappedP4k,
    opts: &ExportOptions,
    scene: &[ResolvedNode],
    painted: &[Vec<ResolvedNode>],
    payloads: &HashMap<usize, usize>,
) -> Vec<Vec<PartPaint>> {
    let changed: Vec<_> = painted.iter().map(|parts| changed_parts(scene, parts, payloads)).collect();
    let mut distinct: HashMap<MaterialKey, &ResolvedNode> = HashMap::new();
    for (_, part, _) in changed.iter().flatten().filter(|(.., new_entry)| *new_entry) {
        distinct.entry(material_key(part)).or_insert(part);
    }
    let materials: HashMap<MaterialKey, Option<MtlFile>> = distinct
        .into_par_iter()
        .map(|(key, part)| {
            let loaded = load_child_payload_asset(part, db, p4k, opts, MaterialMode::None, None);
            (key, loaded.and_then(|loaded| loaded.materials))
        })
        .collect();
    let mut item_palettes: HashMap<(CigGuid, Option<String>), Option<TintPalette>> = HashMap::new();
    changed
        .into_iter()
        .map(|parts| {
            parts
                .into_iter()
                .map(|(child, part, new_entry)| PartPaint {
                    child,
                    material_path: part.material_path.clone().unwrap_or_default(),
                    materials: new_entry.then(|| materials.get(&material_key(part)).cloned().flatten()).flatten(),
                    palette: part.root_palette.clone().or_else(|| {
                        item_palettes
                            .entry((part.record.id, part.geometry_tag.clone()))
                            .or_insert_with(|| query_item_palette(db, &part.record, part.geometry_tag.as_deref()))
                            .clone()
                    }),
                })
                .collect()
        })
        .collect()
}

/// Give each material file of the paints a material for every slot of the mesh that it
/// paints ([`crate::material_slots::cover_slots`]). A paint can have fewer materials than
/// the ship (WOR-4194). `own`: the ship's own material file, without a paint, which has the
/// slots of `hull`. `children`: the scene's children. A part has no `own`: its child wears
/// the file of the exported paint, so the result would depend on that paint.
pub(crate) fn cover_mesh_slots(
    paints: &mut [PaintVariant],
    hull: &crate::Mesh,
    own: Option<&MtlFile>,
    children: &[crate::types::EntityPayload],
    p4k: &MappedP4k,
) -> Result<(), Error> {
    for paint in paints {
        let parts = paint.parts.iter_mut().map(|part| (&children[part.child].mesh, None, part.materials.as_mut()));
        for (mesh, own, materials) in std::iter::once((hull, own, paint.materials.as_mut())).chain(parts) {
            if let Some(materials) = materials {
                crate::material_slots::cover_slots(materials, mesh, own, || crate::material_slots::load_default_material(p4k))?;
            }
        }
    }
    Ok(())
}

/// The paint list of a ship without an export: per paint its item, display name, material
/// file and palette of the hull, and the changed parts with theirs. The example
/// `ship_paints` prints it for the check against the game data.
pub fn ship_paint_report(
    db: &Database,
    p4k: &MappedP4k,
    index: &starbreaker_datacore::loadout::EntityIndex,
    record: &Record,
    display_names: &HashMap<String, String>,
) -> Result<serde_json::Value, Error> {
    let opts = ExportOptions { kind: ExportKind::Decomposed, material_mode: MaterialMode::Colors, ..Default::default() };
    let tree = super::vehicle_xml::resolve_archive_loadout(db, p4k, index, record);
    let mut ship = resolve_loadout_meshes(db, p4k, record, &tree, &opts)?;
    let geometry = ship.geometry_path.clone().unwrap_or_default();
    let (_, materials) = load_nmc_and_material(p4k, &geometry, ship.material_path.as_deref().unwrap_or(""));
    let unpainted = without_paint(&ship.children);
    let painter = ShipPainter::new(db, p4k, record, &geometry, query_tint_palette(db, record), materials);
    let equipped = equipped_paint_tag(db, &tree.root.children);
    let hull = painter.wear(equipped.as_ref().map(|(item, tag)| (tag.as_str(), item.as_str())), &mut ship.children)?;
    let mut specs = Vec::new();
    collect_child_payload_specs(&ship.children, &ship.entity_name, None, &mut specs);
    let scene = PaintedScene {
        parts: &ship.children,
        unpainted: &unpainted,
        payloads: (0..specs.len()).map(|index| (index, index)).collect(),
        gears: 0,
        equipped: equipped.as_ref().map(|(_, tag)| tag.as_str()),
        hull_file_is_paint: hull.entry.as_ref().is_some_and(|entry| entry.material_path.is_some()),
    };
    let source = |file: &Option<MtlFile>| file.as_ref().and_then(|file| file.source_path.clone());
    let name = |palette: &Option<TintPalette>| palette.as_ref().and_then(|palette| palette.source_name.clone());
    let paints: Vec<_> = painter
        .paint_list(&scene, &opts, display_names)?
        .iter()
        .map(|paint| {
            let parts: Vec<_> = paint
                .parts
                .iter()
                .map(|part| {
                    serde_json::json!({
                        "part": specs[part.child].child.entity_name,
                        "material": source(&part.materials),
                        "palette": name(&part.palette),
                    })
                })
                .collect();
            serde_json::json!({
                "tag": paint.subgeometry_tag,
                "name": paint.display_name,
                "material": source(&paint.materials),
                "palette": name(&paint.palette),
                "parts": parts,
            })
        })
        .collect();
    Ok(serde_json::json!({
        "ship": ship.entity_name,
        "equipped": equipped.map(|(item, _)| item),
        "paint_ports": paint_port_tags(db, p4k, record),
        "parts": specs.len(),
        "paints": paints,
    }))
}

/// The localized names of the game's paint items, by lower-case entity name.
pub fn paint_display_names(db: &Database, p4k: &MappedP4k) -> HashMap<String, String> {
    build_paint_display_name_map(db, &load_localization_map(p4k))
}

/// What selects the material file of a part.
type MaterialKey = (CigGuid, Option<String>, Option<String>, Option<String>);

fn material_key(part: &ResolvedNode) -> MaterialKey {
    (part.record.id, part.geometry_path.clone(), part.material_path.clone(), part.geometry_tag.clone())
}

#[cfg(test)]
#[path = "ship_paints_tests.rs"]
mod tests;
