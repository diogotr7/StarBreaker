//! Entity loadout resolution: walks `SEntityComponentDefaultLoadoutParams` into a
//! [`LoadoutTree`] of [`LoadoutNode`]s with item-port helper placement
//! (with optional vehicle XML selectors), and resolves manual loadouts authored outside
//! DataCore against a parent's item ports (`resolve_manual_loadout_indexed`).
//! An item's SubGeometry variant comes from its port; the tags of the entity it
//! is attached to can select a variant's paint (`parent_tag_variant`), and the
//! ship's equipped paint ([`equipped_paint`]) repaints the parts that have a
//! variant for its tag (`host_paint_variant`).
//! An attached item keeps its own class default loadout on each port that the
//! entry attaching it does not name (`collect_default_entries`). A port that no
//! loadout names holds the port's own default item (`default_item_loadout`).
//! Subgeometry selectors share [`sub_geometry_tag_key`] with explicit root
//! geometry and palette selection.
use crate::database::Database;
use crate::material_variants::parse_node;
use crate::query::compile::CompiledPath;
use crate::query::value::Value;
use crate::types::{Record, StructId};
use starbreaker_common::archive_path::datacore_path_to_p4k;
use std::collections::{HashMap, HashSet};

/// A node in the resolved loadout tree.
#[derive(Debug)]
pub struct LoadoutNode {
    /// The entity's DataCore record.
    pub record: Record,
    /// Entity name (e.g., "AEGS_Gladius_Thruster_Main").
    pub entity_name: String,
    /// Item port name on the parent (e.g., "hardpoint_thruster_main"). Empty for root.
    pub item_port_name: String,
    /// Bone name from the parent's SItemPortContainerComponentParams.
    /// Used to attach at the correct skeleton bone in the parent.
    pub helper_bone_name: Option<String>,
    /// If true, the attached entity should not inherit its parent's rotation.
    /// From SAttachmentConstraintParams.noRotation.
    pub no_rotation: bool,
    /// Item port helper offset position (CryEngine Z-up coordinates).
    pub offset_position: [f32; 3],
    /// Item port helper offset rotation (Euler angles in degrees, CryEngine convention).
    pub offset_rotation: [f32; 3],
    /// True when `offset_position` / `offset_rotation` are authored in the frame of
    /// the parent entity rather than of a helper: an entity attachment
    /// (`SItemPortDefAttachmentImplementationEntity`) that names no helper.
    pub offset_in_owner_frame: bool,
    /// Item port detach direction from the parent port definition, in port-local source axes.
    pub detach_direction: [f32; 3],
    /// Raw item port flags from SItemPortDef (e.g. "invisible uneditable").
    pub port_flags: String,
    /// Port tags from SItemPortContainerComponentParams (e.g., for SubGeometry variant selection).
    pub port_tags: String,
    /// Authored `Tags` of the SubGeometry variant the parent entity's own tags
    /// or the ship's paint select ([`parent_tag_variant`], [`host_paint_variant`]); its tint palette replaces the item's.
    pub geometry_tag: Option<String>,
    /// Geometry file path from SGeometryResourceParams, if present.
    pub geometry_path: Option<String>,
    /// Material file path from SGeometryResourceParams, if present.
    pub material_path: Option<String>,
    /// The part's look without the ship's paint; `None` when that paint changes nothing.
    pub unpainted: Option<PartLook>,
    /// Child loadout entries (one level for now).
    pub children: Vec<LoadoutNode>,
}

/// What a paint can change on an attached part.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PartLook {
    /// As [`LoadoutNode::material_path`].
    pub material_path: Option<String>,
    /// As [`LoadoutNode::geometry_tag`].
    pub geometry_tag: Option<String>,
}

/// A fully resolved loadout tree rooted at a ship/entity.
#[derive(Debug)]
pub struct LoadoutTree {
    pub root: LoadoutNode,
}

/// A geometry variant from SubGeometry[], selected by tag matching.
#[derive(Debug, Clone)]
pub struct SubGeometryVariant {
    pub tag: String,
    pub geometry_path: String,
    pub material_path: String,
    /// `SGeometryDataParams.DeformerType` (e.g. `Standard`, `WD_Elastic`,
    /// `WD_ElasticNUScaling`); empty when absent.
    pub deformer_type: String,
}

/// A surviving record used for a missing named loadout entry.
pub struct LoadoutClassAlias<'a> {
    pub record: &'a Record,
    pub geometry_path: Option<String>,
}

/// An item for a hull port that the loadout does not name, or names another item for.
struct LoadoutAddition {
    entry: ManualLoadoutEntry,
    /// Turn on the port (as [`LoadoutNode::offset_rotation`]).
    rotation: [f32; 3],
    /// Take the port also when the loadout fills it.
    replaces: bool,
}

/// Pre-built index for fast entity lookups and cached compiled query paths.
pub struct EntityIndex<'a> {
    /// Lowercase short-name → record index in `db.records()`.
    name_map: HashMap<String, usize>,
    loadout_aliases: HashMap<String, LoadoutClassAlias<'a>>,
    /// Extra entries per entity record, for its own hull ports.
    loadout_additions: HashMap<crate::types::CigGuid, Vec<LoadoutAddition>>,
    pub db: &'a Database<'a>,
    /// Cached compiled paths keyed by struct_index → (geom_path, mtl_path).
    geom_paths: std::cell::RefCell<HashMap<i32, Option<(CompiledPath, CompiledPath)>>>,
}

impl<'a> EntityIndex<'a> {
    /// Build the index from a Database. Scans EntityClassDefinition records (O(n)).
    pub fn new(db: &'a Database<'a>) -> Self {
        let mut name_map = HashMap::with_capacity(16384);
        if let Some(si) = db.struct_id("EntityClassDefinition") {
            for r in db.records_of_type(si) {
                // Compute record's index in the global records slice for O(1) retrieval.
                let i = ((r as *const Record as usize) - (db.records().as_ptr() as usize))
                    / std::mem::size_of::<Record>();
                let record_name = db.resolve_string2(r.name_offset);
                let entity_part = record_name.rsplit('.').next().unwrap_or(record_name);
                name_map.insert(entity_part.to_lowercase(), i);
            }
        }
        EntityIndex {
            name_map,
            loadout_aliases: HashMap::new(),
            loadout_additions: HashMap::new(),
            db,
            geom_paths: std::cell::RefCell::new(HashMap::new()),
        }
    }

    /// O(1) entity record lookup by short name (case-insensitive).
    pub fn find_record(&self, name: &str) -> Option<&'a Record> {
        self.name_map
            .get(&name.to_lowercase())
            .map(|&i| &self.db.records()[i])
    }

    /// Add a fallback for a named loadout entry. Direct record lookups stay unchanged.
    pub fn insert_loadout_alias(&mut self, class_name: &str, alias: LoadoutClassAlias<'a>) -> bool {
        if self.find_record(class_name).is_some() {
            return false;
        }
        match self.loadout_aliases.entry(class_name.to_lowercase()) {
            std::collections::hash_map::Entry::Occupied(_) => false,
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(alias);
                true
            }
        }
    }

    /// Attach `class_name` to a port of `entity` that its loadout does not name,
    /// turned on the port by `rotation` (as [`LoadoutNode::offset_rotation`]). An
    /// item port definition of `entity` for that port replaces the rotation.
    /// False when the class is unknown, when its additions lead back to `entity`
    /// ([`Self::addition_loops`]), or when the port already has an addition.
    pub fn insert_loadout_addition(
        &mut self,
        entity: &Record,
        port: &str,
        class_name: &str,
        rotation: [f32; 3],
    ) -> bool {
        self.push_addition(entity, port, class_name, rotation, false)
    }

    /// As [`Self::insert_loadout_addition`], unturned, but `class_name` takes the port
    /// also when the loadout of `entity` fills it. The item that was there goes, with
    /// everything on it.
    pub fn insert_loadout_replacement(&mut self, entity: &Record, port: &str, class_name: &str) -> bool {
        self.push_addition(entity, port, class_name, [0.0; 3], true)
    }

    fn push_addition(
        &mut self,
        entity: &Record,
        port: &str,
        class_name: &str,
        rotation: [f32; 3],
        replaces: bool,
    ) -> bool {
        if self.find_record(class_name).is_none_or(|class| self.addition_loops(entity, class)) {
            return false;
        }
        let entries = self.loadout_additions.entry(entity.id).or_default();
        if entries.iter().any(|addition| addition.entry.item_port_name.eq_ignore_ascii_case(port)) {
            return false;
        }
        let entry = ManualLoadoutEntry {
            item_port_name: port.to_owned(),
            entity_class_name: class_name.to_owned(),
            ..Default::default()
        };
        entries.push(LoadoutAddition { entry, rotation, replaces });
        true
    }

    /// Whether `class` is `entity`, or the additions of `class` lead to it: attached
    /// to `entity`, its loadout would never end. No addition that is already here
    /// loops, so this search ends.
    pub(crate) fn addition_loops(&self, entity: &Record, class: &Record) -> bool {
        class.id == entity.id
            || self
                .loadout_additions
                .get(&class.id)
                .into_iter()
                .flatten()
                .filter_map(|addition| self.find_record(&addition.entry.entity_class_name))
                .any(|next| self.addition_loops(entity, next))
    }

    /// Query geometry and material paths, caching the compiled paths per struct_index.
    pub fn query_geometry_paths(&self, record: &Record) -> (Option<String>, Option<String>) {
        let si = record.struct_index;
        let sid = StructId(si);
        let mut cache = self.geom_paths.borrow_mut();
        let compiled = cache.entry(si).or_insert_with(|| {
            let geom = self
                .db
                .compile_path::<String>(
                    sid,
                    "Components[SGeometryResourceParams].Geometry.Geometry.Geometry.path",
                )
                .ok();
            let mtl = self
                .db
                .compile_path::<String>(
                    sid,
                    "Components[SGeometryResourceParams].Geometry.Geometry.Material.path",
                )
                .ok();
            match (geom, mtl) {
                (Some(g), Some(m)) => Some((g, m)),
                _ => None,
            }
        });
        let (geom, mtl) = match compiled {
            Some((g, m)) => (
                self.db
                    .query_single::<String>(g, record)
                    .ok()
                    .flatten()
                    .filter(|p| !p.is_empty()),
                self.db
                    .query_single::<String>(m, record)
                    .ok()
                    .flatten()
                    .filter(|p| !p.is_empty()),
            ),
            None => (None, None),
        };
        (geom, mtl)
    }

    /// Query SubGeometry variants from an entity's SGeometryResourceParams.
    /// Returns tagged geometry variants (e.g., "right" -> Right.cga, "left" -> Left.cga).
    pub fn query_sub_geometry(&self, record: &Record) -> Vec<SubGeometryVariant> {
        sub_geometry_variants(self.db, record)
    }
}

/// Every SubGeometry variant of a record's `SGeometryResourceParams`
/// (nested tags joined with spaces). Needs no [`EntityIndex`].
pub fn sub_geometry_variants(db: &Database, record: &Record) -> Vec<SubGeometryVariant> {
    collect_component_variants(&geometry_components(db, record))
}

/// The record's `SGeometryResourceParams` components. Querying just `.Geometry`
/// may truncate the SubGeometry array, so callers walk down from here.
fn geometry_components<'a>(db: &'a Database<'a>, record: &Record) -> Vec<Value<'a>> {
    db.compile_path::<Value>(record.struct_id(), "Components[SGeometryResourceParams]")
        .and_then(|compiled| db.query::<Value>(&compiled, record))
        .unwrap_or_default()
}

fn collect_component_variants(components: &[Value]) -> Vec<SubGeometryVariant> {
    let mut variants = Vec::new();
    for component in components {
        let geom_node = match get_object_field(component, "Geometry") {
            Some(g) => g,
            None => {
                log::debug!("    no Geometry field in component");
                continue;
            }
        };
        let sub_arr = get_array_field(geom_node, "SubGeometry");
        if let Some(sub_geom_arr) = sub_arr {
            for sub in sub_geom_arr {
                collect_sub_geometry_variants(sub, &[], &mut variants);
            }
        }
    }
    variants
}

/// The paint of a SubGeometry variant selected by the tags of the entity an item
/// is attached to. It carries no mesh: the shipped data has two such variants that
/// author another mesh, and neither fits the item. The 125a/135c left cooler door
/// names the mirrored right door, and the Tempest missile's `flightReady` status
/// tag names a different missile. The item keeps its own mesh.
#[derive(Debug, PartialEq)]
struct ParentTagVariant {
    tag: String,
    material_path: Option<String>,
}

/// Pick the SubGeometry variant whose authored `Tags` are all in the parent
/// entity's `AttachDef.Tags`; the variant with the most tags wins. One item
/// shared by several ships authors a variant per ship this way. Tags are whole
/// words here, not the token subsets that infer a variant from a port name.
fn parent_tag_variant(components: &[Value], parent_tags: &str) -> Option<ParentTagVariant> {
    let parent_tags: Vec<&str> = parent_tags.split_whitespace().collect();
    let mut best: Option<(usize, &Value, &str)> = None;
    for sub in components
        .iter()
        .filter_map(|component| get_array_field(get_object_field(component, "Geometry")?, "SubGeometry"))
        .flatten()
    {
        let tag = get_string_field(sub, "Tags").unwrap_or("");
        let count = tag.split_whitespace().count();
        if count > best.map_or(0, |(best_count, ..)| best_count)
            && tag.split_whitespace().all(|t| parent_tags.iter().any(|p| p.eq_ignore_ascii_case(t)))
        {
            best = Some((count, sub, tag));
        }
    }
    let (_, sub, tag) = best?;
    let (_, material_path) = extract_sub_geometry_paths(sub);
    Some(ParentTagVariant {
        tag: tag.to_owned(),
        // Some variants author the mesh path in the material field. That names no
        // material, so the item keeps its own.
        material_path: material_path.filter(|path| path.to_ascii_lowercase().ends_with(".mtl")),
    })
}

/// The paint item in a `paint` port of `children`, with its `@Tag` (`None` when it
/// authors none). The tag names an entry of the ship's `SubGeometry` or
/// `materialVariants`, and of each attached part that has a variant for the paint.
pub fn equipped_paint<'n>(db: &Database, children: &'n [LoadoutNode]) -> Option<(&'n LoadoutNode, Option<String>)> {
    let paint = children.iter().find(|c| c.item_port_name.to_ascii_lowercase().contains("paint"))?;
    let tags = attach_def_tags(db, &paint.record);
    Some((paint, tags.split_whitespace().find_map(|t| t.strip_prefix('@')).map(str::to_owned)))
}

/// The variant that the host's paint tag selects on an attached part: from
/// `SubGeometry`, else from `materialVariants`. A paint tag names one paint, so a
/// part that lists it has a variant for that paint, with or without
/// `inheritModelTagFromHost`: the Idris nose weapons list every Idris paint and
/// do not set the flag.
fn host_paint_variant(components: &[Value], paint_tag: &str) -> Option<ParentTagVariant> {
    parent_tag_variant(components, paint_tag).or_else(|| {
        components
            .iter()
            .filter_map(|component| get_object_field(component, "Material"))
            .flat_map(|material| parse_node(material).variants)
            .find(|variant| variant.tags.trim().eq_ignore_ascii_case(paint_tag))
            .map(|variant| ParentTagVariant {
                tag: variant.tags,
                material_path: Some(variant.path).filter(|path| !path.is_empty()),
            })
    })
}

fn inherits_model_tag(components: &[Value]) -> bool {
    components.iter().any(|c| get_bool_field(c, "inheritModelTagFromHost") == Some(true))
}

/// What the paint `paint_tag` of the host makes of a part that looks like `own`, and
/// whether the part gives the tag to its own parts. A part without a variant for the
/// tag keeps `own`. Only a part that inherits the host's model tag passes it on.
pub fn host_painted_look(db: &Database, record: &Record, own: &PartLook, paint_tag: &str) -> (PartLook, bool) {
    painted_look(&geometry_components(db, record), own, paint_tag)
}

fn painted_look(components: &[Value], own: &PartLook, paint_tag: &str) -> (PartLook, bool) {
    let look = match host_paint_variant(components, paint_tag) {
        Some(variant) => PartLook {
            material_path: variant.material_path.or_else(|| own.material_path.clone()),
            geometry_tag: Some(variant.tag),
        },
        None => own.clone(),
    };
    (look, inherits_model_tag(components))
}

/// Repaint the attached parts that have a variant for the host's paint tag
/// ([`host_painted_look`]).
fn apply_host_paint(db: &Database, children: &mut [LoadoutNode], paint_tag: &str) {
    for child in children {
        let own = PartLook { material_path: child.material_path.clone(), geometry_tag: child.geometry_tag.clone() };
        let (look, passes_tag_on) = host_painted_look(db, &child.record, &own, paint_tag);
        if look != own {
            log::info!(
                "  host paint '{paint_tag}': {} material {:?} -> {:?}",
                child.entity_name, own.material_path, look.material_path
            );
            child.material_path = look.material_path;
            child.geometry_tag = look.geometry_tag;
            child.unpainted = Some(own);
        }
        if passes_tag_on {
            apply_host_paint(db, &mut child.children, paint_tag);
        }
    }
}

/// The entity's `AttachDef.Tags`; empty when it authors none.
fn attach_def_tags(db: &Database, record: &Record) -> String {
    db.compile_path::<String>(record.struct_id(), "Components[SAttachableComponentParams].AttachDef.Tags")
        .and_then(|compiled| db.query_single::<String>(&compiled, record))
        .ok()
        .flatten()
        .unwrap_or_default()
}

/// Borrow any field from a Value::Object.
fn get_field<'v, 'a>(val: &'v Value<'a>, name: &str) -> Option<&'v Value<'a>> {
    if let Value::Object { fields, .. } = val {
        return fields.iter().find(|(k, _)| *k == name).map(|(_, v)| v);
    }
    None
}

/// Extract a string field from a Value::Object.
fn get_string_field<'v, 'a>(val: &'v Value<'a>, name: &str) -> Option<&'a str> {
    if let Value::Object { fields, .. } = val {
        for (k, v) in fields {
            if *k == name
                && let Value::String(s) = v
            {
                return Some(s);
            }
        }
    }
    None
}

/// Extract an array field from a Value::Object.
fn get_array_field<'v, 'a>(val: &'v Value<'a>, name: &str) -> Option<&'v Vec<Value<'a>>> {
    if let Value::Object { fields, .. } = val {
        for (k, v) in fields {
            if *k == name
                && let Value::Array(arr) = v
            {
                return Some(arr);
            }
        }
    }
    None
}

/// Extract an object field from a Value::Object.
fn get_object_field<'v, 'a>(val: &'v Value<'a>, name: &str) -> Option<&'v Value<'a>> {
    if let Value::Object { fields, .. } = val {
        for (k, v) in fields {
            if *k == name
                && let Value::Object { .. } = v
            {
                return Some(v);
            }
        }
    }
    None
}

fn get_f32_field(val: &Value, name: &str) -> Option<f32> {
    if let Value::Object { fields, .. } = val {
        for (k, v) in fields {
            if *k == name {
                match v {
                    Value::Float(f) => return Some(*f),
                    Value::Double(f) => return Some(*f as f32),
                    Value::Int32(i) => return Some(*i as f32),
                    _ => {}
                }
            }
        }
    }
    None
}

fn get_bool_field(val: &Value, name: &str) -> Option<bool> {
    if let Value::Object { fields, .. } = val {
        for (k, v) in fields {
            if *k == name {
                if let Value::Bool(b) = v {
                    return Some(*b);
                }
            }
        }
    }
    None
}

/// Extract a Guid field from a Value::Object (used for truncated References).
fn get_guid_field(val: &Value, name: &str) -> Option<crate::types::CigGuid> {
    if let Value::Object { fields, .. } = val {
        for (k, v) in fields {
            if *k == name
                && let Value::Guid(g) = v
            {
                return Some(*g);
            }
        }
    }
    None
}

/// Extract the source record_id from a Value::Object (set when materialized from a Reference).
fn get_record_id(val: &Value) -> Option<crate::types::CigGuid> {
    if let Value::Object { record_id, .. } = val {
        *record_id
    } else {
        None
    }
}

/// Per-port metadata extracted from SItemPortContainerComponentParams.
struct PortInfo {
    bone_name: Option<String>,
    no_rotation: bool,
    offset_position: [f32; 3],
    offset_rotation: [f32; 3],
    offset_in_owner_frame: bool,
    detach_direction: [f32; 3],
    port_flags: Option<String>,
    port_tags: String,
}

/// Whether a port's helper offset is authored in the parent entity's frame.
///
/// An entity attachment (`SItemPortDefAttachmentImplementationEntity`) with an
/// empty helper name attaches to the parent entity itself, so its
/// `Helper.Helper.Offset` places the item in that entity's frame. Ship component
/// ports use this form: the offset repeats the transform of the geometry helper
/// that shares the port's name, so applying it under that helper counts the
/// helper twice. A named helper keeps the offset relative to that helper.
fn offset_in_owner_frame(attach_impl: Option<&Value>) -> bool {
    let Some(attach_impl @ Value::Object { type_name, .. }) = attach_impl else {
        return false;
    };
    let helper_name = get_object_field(attach_impl, "Helper")
        .and_then(|hn| get_object_field(hn, "Helper"))
        .and_then(|h| get_string_field(h, "Name"))
        .unwrap_or("");
    *type_name == "SItemPortDefAttachmentImplementationEntity" && helper_name.is_empty()
}

/// Build a mapping from item port name → port metadata.
/// Walks: Components[SItemPortContainerComponentParams].Ports[]
fn build_port_info_map(db: &Database, record: &Record) -> HashMap<String, PortInfo> {
    let mut map = HashMap::new();

    for component in &item_port_containers(db, record) {
        if let Some(ports) = get_array_field(component, "Ports") {
            for port in ports {
                let port_name = match get_string_field(port, "Name") {
                    Some(n) if !n.is_empty() => n,
                    _ => continue,
                };

                let attach_impl = get_object_field(port, "AttachmentImplementation");

                // Walk: AttachmentImplementation.Helper.Helper.Name
                let bone_name = attach_impl
                    .and_then(|ai| get_object_field(ai, "Helper"))
                    .and_then(|hn| get_object_field(hn, "Helper"))
                    .and_then(|h| get_string_field(h, "Name"))
                    .filter(|n| !n.is_empty())
                    .map(|s| s.to_string());

                // Walk: AttachmentImplementation.constraintParams.noRotation
                let no_rotation = attach_impl
                    .and_then(|ai| get_object_field(ai, "constraintParams"))
                    .and_then(|cp| get_bool_field(cp, "noRotation"))
                    .unwrap_or(false);

                // Walk: AttachmentImplementation.Helper.Helper.Offset.Position / Rotation
                let offset_obj = attach_impl
                    .and_then(|ai| get_object_field(ai, "Helper"))
                    .and_then(|hn| get_object_field(hn, "Helper"))
                    .and_then(|h| get_object_field(h, "Offset"));

                let offset_position = offset_obj
                    .and_then(|o| get_object_field(o, "Position"))
                    .map(|p| [
                        get_f32_field(p, "x").unwrap_or(0.0),
                        get_f32_field(p, "y").unwrap_or(0.0),
                        get_f32_field(p, "z").unwrap_or(0.0),
                    ])
                    .unwrap_or([0.0; 3]);

                let offset_rotation = offset_obj
                    .and_then(|o| get_object_field(o, "Rotation"))
                    .map(|r| [
                        get_f32_field(r, "x").unwrap_or(0.0),
                        get_f32_field(r, "y").unwrap_or(0.0),
                        get_f32_field(r, "z").unwrap_or(0.0),
                    ])
                    .unwrap_or([0.0; 3]);

                let port_tags = get_string_field(port, "PortTags")
                    .unwrap_or("")
                    .to_string();

                let detach_direction = get_object_field(port, "detachDirection")
                    .map(|direction| [
                        get_f32_field(direction, "x").unwrap_or(0.0),
                        get_f32_field(direction, "y").unwrap_or(0.0),
                        get_f32_field(direction, "z").unwrap_or(0.0),
                    ])
                    .unwrap_or([0.0; 3]);

                // Key by lowercase port name. The DataCore SItemPortDef.Name is
                // sometimes camelCase (e.g. ``hardpoint_Jump_Drive`` on QDRV
                // components) while the loadout entry's ``itemPortName`` is
                // always lowercase (e.g. ``hardpoint_jump_drive``). The CryEngine
                // runtime matches case-insensitively; matching that here ensures
                // port resolution populates ``helper_bone_name`` and offsets
                // for nested item ports.
                map.insert(port_name.to_ascii_lowercase(), PortInfo {
                    bone_name,
                    no_rotation,
                    offset_position,
                    offset_rotation,
                    offset_in_owner_frame: offset_in_owner_frame(attach_impl),
                    detach_direction,
                    port_flags: get_string_field(port, "Flags").map(str::to_owned),
                    port_tags,
                });
            }
        }
    }

    map
}

/// Resolve attachment metadata and SubGeometry against the direct parent.
fn resolve_ports(
    idx: &EntityIndex,
    parent: &Record,
    children: &mut [LoadoutNode],
    inherited_selector: &str,
    authored_port_flags: &mut impl FnMut(&Record, &str, Option<&str>) -> (bool, Option<String>),
    mesh_exists: &dyn Fn(&str) -> bool,
) {
    if children.is_empty() {
        return;
    }
    let port_map = build_port_info_map(idx.db, parent);
    let parent_tags = attach_def_tags(idx.db, parent);
    let mut unmatched = Vec::new();
    let mut selectors = vec![String::new(); children.len()];
    for (i, child) in children.iter_mut().enumerate() {
        let port_name = child.item_port_name.to_ascii_lowercase();
        let info = port_map.get(&port_name);
        if let Some(info) = info {
            child.helper_bone_name = info.bone_name.clone();
            child.no_rotation = info.no_rotation;
            child.offset_position = info.offset_position;
            child.offset_rotation = info.offset_rotation;
            child.offset_in_owner_frame = info.offset_in_owner_frame;
            child.detach_direction = info.detach_direction;
            child.port_flags = info.port_flags.clone().unwrap_or_default();
            child.port_tags = info.port_tags.clone();
            if info.offset_position != [0.0; 3] || info.offset_rotation != [0.0; 3] {
                log::debug!(
                    "  port '{}': offset pos=[{:.2},{:.2},{:.2}] rot=[{:.1},{:.1},{:.1}]",
                    child.item_port_name,
                    info.offset_position[0], info.offset_position[1], info.offset_position[2],
                    info.offset_rotation[0], info.offset_rotation[1], info.offset_rotation[2],
                );
            }
        }
        let components = geometry_components(idx.db, &child.record);
        let variants = collect_component_variants(&components);
        // A variant that the port tags select wins over the parent entity's tags.
        let parent_variant = if best_sub_geometry_variant_match(&variants, &child.port_tags).is_some() {
            None
        } else {
            parent_tag_variant(&components, &parent_tags)
        };
        // A parent variant can author no mesh, so it is not always in `variants`.
        if variants.is_empty() && parent_variant.is_none() && child.children.is_empty() {
            continue;
        }
        let (parent_is_vehicle, flags) = authored_port_flags(
            parent,
            &port_name,
            info.and_then(|info| info.port_flags.as_deref()),
        );
        let assembly = assembly_selector(
            parent_is_vehicle,
            flags.as_deref(),
            inherited_selector,
            &child.port_flags,
        );
        // Only door assemblies pass their selector to nested items.
        if !assembly.is_empty() && has_door_component(idx.db, &child.record) {
            selectors[i] = assembly;
        }
        // An alias mesh replaces variant selection, but nested ports still need the
        // selector set above.
        if !idx.loadout_aliases.is_empty()
            && let Some(alias) = idx.loadout_aliases.get(&child.entity_name.to_lowercase())
            && alias.record.id == child.record.id
            && alias.geometry_path.is_some()
        {
            continue;
        }
        if let Some(variant) = parent_variant {
            log::debug!("  SubGeometry: {} parent tag='{}'", child.entity_name, variant.tag);
            child.material_path = variant.material_path.or(child.material_path.take());
            child.geometry_tag = Some(variant.tag);
            continue;
        }
        if variants.is_empty() {
            continue;
        }
        if let Some(m) = match_sub_geometry_variant(
            &variants,
            child.geometry_path.as_deref(),
            flags.as_deref(),
            &child.port_tags,
            child.helper_bone_name.as_deref(),
            &child.item_port_name,
            variant_fallback(&selectors[i], parent_is_vehicle, flags.as_deref()),
        ) {
            if let Some(default) = child.geometry_path.as_deref()
                && !mesh_exists(&m.geometry_path)
                && mesh_exists(default)
            {
                log::info!(
                    "  SubGeometry: {} tag='{}' names a missing mesh {}; keeping {default}",
                    child.entity_name, m.tag, m.geometry_path
                );
                continue;
            }
            log::debug!("  SubGeometry: {} tag='{}' -> {}", child.entity_name, m.tag, m.geometry_path);
            child.geometry_path = Some(m.geometry_path.clone());
            if !m.material_path.is_empty() { child.material_path = Some(m.material_path.clone()); }
        } else if variants.len() > 1 {
            if has_multiple_geometry_variants(&variants) {
                log::warn!(
                    "  SubGeometry: {} has {} variants but none matched port='{}' bone='{}' tags='{}'. Variants: [{}]",
                    child.entity_name, variants.len(), child.item_port_name,
                    child.helper_bone_name.as_deref().unwrap_or(""),
                    child.port_tags,
                    variants.iter().map(|v| format!("{}:{}", v.tag, v.geometry_path)).collect::<Vec<_>>().join(", ")
                );
                unmatched.push(i);
            } else {
                log::debug!(
                    "  SubGeometry: {} has {} material-only variants with no selector match; keeping default geometry {}",
                    child.entity_name,
                    variants.len(),
                    child.geometry_path.as_deref().unwrap_or("")
                );
            }
        }
    }

    // Second pass: for unmatched children, assign the variant not claimed by siblings.
    for &ui in &unmatched {
        if !should_use_unclaimed_sub_geometry_fallback(children[ui].geometry_path.as_deref()) {
            log::debug!(
                "  SubGeometry: {} kept default geometry {} after selector miss",
                children[ui].entity_name,
                children[ui].geometry_path.as_deref().unwrap_or("")
            );
            continue;
        }
        let variants = idx.query_sub_geometry(&children[ui].record);
        let entity = children[ui].entity_name.clone();
        // Collect geometry paths already assigned to siblings with the same entity
        let claimed: Vec<String> = children.iter()
            .enumerate()
            .filter(|(j, c)| *j != ui && c.entity_name == entity)
            .filter_map(|(_, c)| c.geometry_path.clone())
            .collect();
        if let Some(v) = variants.iter().find(|v| !claimed.contains(&v.geometry_path)) {
            log::info!("  SubGeometry: {} tag='{}' (fallback, unclaimed) -> {}", entity, v.tag, v.geometry_path);
            children[ui].geometry_path = Some(v.geometry_path.clone());
            if !v.material_path.is_empty() { children[ui].material_path = Some(v.material_path.clone()); }
        }
    }

    // Recurse for grandchildren
    for (child, selector) in children.iter_mut().zip(&selectors) {
        resolve_ports(
            idx,
            &child.record,
            &mut child.children,
            selector,
            authored_port_flags,
            mesh_exists,
        );
    }
}

/// A nested vehicle starts a new selector context, even if its XML gives no flags.
fn assembly_selector(
    parent_is_vehicle: bool,
    authored_flags: Option<&str>,
    inherited: &str,
    datacore_flags: &str,
) -> String {
    if parent_is_vehicle {
        authored_flags.unwrap_or_default().to_owned()
    } else if !inherited.is_empty() && !datacore_flags.is_empty() {
        format!("{inherited} {datacore_flags}")
    } else {
        inherited.to_owned()
    }
}

// Only doors can inherit flags across nested attachment ports.
fn has_door_component(db: &Database, record: &Record) -> bool {
    db.compile_path::<Value>(record.struct_id(), "Components[SCItemDoorParams]")
        .ok()
        .and_then(|path| db.query_no_references(&path, record).ok())
        .is_some_and(|components| !components.is_empty())
}

fn should_use_unclaimed_sub_geometry_fallback(geometry_path: Option<&str>) -> bool {
    geometry_path.is_none()
}

fn has_multiple_geometry_variants(variants: &[SubGeometryVariant]) -> bool {
    let mut geometry_paths = HashSet::new();
    for variant in variants {
        geometry_paths.insert(variant.geometry_path.to_ascii_lowercase());
        if geometry_paths.len() > 1 {
            return true;
        }
    }
    false
}

enum VariantFallback<'a> {
    DoorAssembly(&'a str),
    VehiclePort(&'a str),
}

/// Doors use their assembly selector. Other items use only the flags that the
/// direct parent's vehicle XML authors for the port, never DataCore flags.
fn variant_fallback<'a>(
    door_selector: &'a str,
    parent_is_vehicle: bool,
    flags: Option<&'a str>,
) -> VariantFallback<'a> {
    if !door_selector.is_empty() {
        VariantFallback::DoorAssembly(door_selector)
    } else if parent_is_vehicle {
        VariantFallback::VehiclePort(flags.unwrap_or_default())
    } else {
        VariantFallback::VehiclePort("")
    }
}

/// Match SubGeometry variants against port tags, helper bone name, or item port name.
/// Authored flags guard name inference when the base is outside the variant tree.
/// Try the door assembly or the direct vehicle port flags after the existing selectors.
fn match_sub_geometry_variant<'a>(
    variants: &'a [SubGeometryVariant],
    base_geometry: Option<&str>,
    authored_flags: Option<&str>,
    port_tags: &str,
    helper_bone_name: Option<&str>,
    item_port_name: &str,
    fallback: VariantFallback<'_>,
) -> Option<&'a SubGeometryVariant> {
    let fallback_match = || match fallback {
        VariantFallback::DoorAssembly(selector) => best_sub_geometry_variant_match(variants, selector),
        VariantFallback::VehiclePort(selector) => unique_vehicle_port_variant(variants, selector),
    };
    // 1. Try match against port_tags
    if !port_tags.is_empty()
        && let Some(variant) = best_sub_geometry_variant_match(variants, port_tags)
    {
        return Some(variant);
    }

    if let (Some(base), Some(flags)) = (base_geometry, authored_flags)
        && !base.is_empty()
        && best_sub_geometry_variant_match(variants, flags).is_none()
    {
        let base = datacore_path_to_p4k(base);
        if !variants.iter().any(|variant| {
            datacore_path_to_p4k(&variant.geometry_path).eq_ignore_ascii_case(&base)
        }) {
            return fallback_match();
        }
    }

    // 2. Try SubGeometry tag as substring of helper bone name
    //    (scdatatools' primary matching strategy — the bone name often contains
    //     variant-specific identifiers like "left", "right", "center")
    if let Some(bone) = helper_bone_name
        && let Some(variant) = best_sub_geometry_variant_match(variants, bone)
    {
        return Some(variant);
    }

    // 3. Try SubGeometry tag as substring of item_port_name
    best_sub_geometry_variant_match(variants, item_port_name)
        .or_else(fallback_match)
}

fn collect_sub_geometry_variants(
    node: &Value,
    parent_tags: &[String],
    variants: &mut Vec<SubGeometryVariant>,
) {
    let mut combined_tags = parent_tags.to_vec();
    if let Some(tag) = get_string_field(node, "Tags") {
        append_selector_tokens(&mut combined_tags, tag);
    }

    let (geom, mtl) = extract_sub_geometry_paths(node);
    let deformer_type = get_object_field(node, "Geometry")
        .and_then(|gd| match get_field(gd, "DeformerType") {
            Some(Value::Enum(e)) | Some(Value::String(e)) => Some((*e).to_owned()),
            _ => None,
        })
        .unwrap_or_default();
    if let Some(geometry_path) = geom {
        let tag = combined_tags.join(" ");
        if !tag.is_empty()
            && !variants.iter().any(|variant| {
                variant.tag.eq_ignore_ascii_case(&tag)
                    && variant.geometry_path.eq_ignore_ascii_case(&geometry_path)
            })
        {
            variants.push(SubGeometryVariant {
                tag,
                geometry_path,
                material_path: mtl.unwrap_or_default(),
                deformer_type,
            });
        }
    }

    if let Some(children) = get_array_field(node, "SubGeometry") {
        for child in children {
            collect_sub_geometry_variants(child, &combined_tags, variants);
        }
    }
}

fn append_selector_tokens(tokens: &mut Vec<String>, raw: &str) {
    for token in selector_tokens(raw) {
        if !tokens.iter().any(|existing| existing == &token) {
            tokens.push(token);
        }
    }
}

fn selector_tokens(raw: &str) -> Vec<String> {
    raw.split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(|token| token.to_ascii_lowercase())
        .collect()
}

/// The selector spelling used by collected subgeometry variants. Preserve the
/// parser's case, separator and duplicate-token rules for authored tag lookups.
pub fn sub_geometry_tag_key(raw: &str) -> String {
    let mut tokens = Vec::new();
    append_selector_tokens(&mut tokens, raw);
    tokens.join(" ")
}

fn matching_sub_geometry_variants<'a>(
    variants: &'a [SubGeometryVariant],
    selector: &str,
) -> impl Iterator<Item = (usize, &'a SubGeometryVariant)> + use<'a> {
    let selector_token_set: HashSet<_> = selector_tokens(selector).into_iter().collect();
    variants.iter().filter_map(move |variant| {
        let variant_tokens = selector_tokens(&variant.tag);
        if variant_tokens.is_empty()
            || !variant_tokens.iter().all(|token| selector_token_set.contains(token))
        {
            return None;
        }
        Some((variant_tokens.len(), variant))
    })
}

fn best_sub_geometry_variant_match<'a>(
    variants: &'a [SubGeometryVariant],
    selector: &str,
) -> Option<&'a SubGeometryVariant> {
    if selector.is_empty() {
        return None;
    }
    matching_sub_geometry_variants(variants, selector)
        .max_by_key(|(count, variant)| (*count, variant.tag.len()))
        .map(|(_, variant)| variant)
}

fn unique_vehicle_port_variant<'a>(
    variants: &'a [SubGeometryVariant],
    flags: &str,
) -> Option<&'a SubGeometryVariant> {
    if flags.is_empty() {
        return None;
    }
    let matches: Vec<_> = matching_sub_geometry_variants(variants, flags).collect();
    let best_count = matches.iter().map(|(count, _)| *count).max()?;
    let mut best_matches = matches.into_iter().filter(|(count, _)| *count == best_count);
    let (_, best) = best_matches.next()?;
    let geometry = datacore_path_to_p4k(&best.geometry_path);
    let material = datacore_path_to_p4k(&best.material_path);
    if best_matches.any(|(_, variant)| {
        !datacore_path_to_p4k(&variant.geometry_path).eq_ignore_ascii_case(&geometry)
            || !datacore_path_to_p4k(&variant.material_path).eq_ignore_ascii_case(&material)
    }) {
        log::warn!("  SubGeometry: ambiguous vehicle port flags '{flags}'");
        return None;
    }
    Some(best)
}

/// Resolve the full loadout tree for an entity, recursively walking
/// `SEntityComponentDefaultLoadoutParams.loadout.entries[]` on each child.
///
/// Never fails — missing children or missing geometry are logged and skipped.
pub fn resolve_loadout(db: &Database, record: &Record) -> LoadoutTree {
    let idx = EntityIndex::new(db);
    resolve_loadout_indexed(&idx, record)
}

/// Resolve loadout using a pre-built EntityIndex (avoids rebuilding it per call).
pub fn resolve_loadout_indexed(idx: &EntityIndex, record: &Record) -> LoadoutTree {
    resolve_loadout_with_port_flags(idx, record, |_, _, _| None)
}

/// Resolve a loadout with an authored flag lookup for each direct parent and
/// lowercased port name. The lookup receives the DataCore flags if present.
pub fn resolve_loadout_with_port_flags(
    idx: &EntityIndex,
    record: &Record,
    mut authored_port_flags: impl FnMut(&Record, &str, Option<&str>) -> Option<String>,
) -> LoadoutTree {
    resolve_loadout_with_vehicle_port_flags(idx, record, |parent, port, flags| {
        (false, authored_port_flags(parent, port, flags))
    }, &|_| true)
}

/// Resolve with authored flags and vehicle boundaries. The callback returns
/// whether the direct parent declares vehicle XML and its authored port flags.
/// `mesh_exists` tells whether a DataCore geometry path has a file: a variant
/// without one does not replace a default mesh that has one.
pub fn resolve_loadout_with_vehicle_port_flags(
    idx: &EntityIndex,
    record: &Record,
    mut authored_port_flags: impl FnMut(&Record, &str, Option<&str>) -> (bool, Option<String>),
    mesh_exists: &dyn Fn(&str) -> bool,
) -> LoadoutTree {
    let db = idx.db;
    let entity_name = db.resolve_string2(record.name_offset).to_string();
    let (geometry_path, material_path) = idx.query_geometry_paths(record);

    let mut children = Vec::new();
    collect_default_entries(idx, record, &HashSet::new(), &mut children, 0);
    for LoadoutAddition { entry, rotation, replaces } in idx.loadout_additions.get(&record.id).into_iter().flatten() {
        let on_port = |child: &LoadoutNode| child.item_port_name.eq_ignore_ascii_case(&entry.item_port_name);
        if let Some(filled) = children.iter().find(|child| on_port(child)) {
            if !replaces {
                log::warn!("loadout addition: {} is already filled by the loadout of {entity_name}", entry.item_port_name);
                continue;
            }
            log::info!("loadout replacement: {} on {} -> {}", filled.entity_name, entry.item_port_name, entry.entity_class_name);
            children.retain(|child| !on_port(child));
        }
        let mut nodes = manual_loadout_nodes(idx, std::slice::from_ref(entry), 0, mesh_exists);
        for node in &mut nodes {
            node.offset_rotation = *rotation;
        }
        children.extend(nodes);
    }

    // Resolve helper bone names from parent item port definitions
    resolve_ports(idx, record, &mut children, "", &mut authored_port_flags, mesh_exists);
    if let Some((_, Some(paint_tag))) = equipped_paint(db, &children) {
        apply_host_paint(db, &mut children, &paint_tag);
    }

    fn count_all(nodes: &[LoadoutNode]) -> (usize, usize) {
        let mut total = 0;
        let mut with_geom = 0;
        for n in nodes {
            total += 1;
            if n.geometry_path.is_some() {
                with_geom += 1;
            }
            let (t, g) = count_all(&n.children);
            total += t;
            with_geom += g;
        }
        (total, with_geom)
    }
    let (total, with_geom) = count_all(&children);
    log::info!("Loadout: {total} total entries ({with_geom} with geometry)");

    LoadoutTree {
        root: LoadoutNode {
            record: *record,
            entity_name,
            item_port_name: String::new(),
            helper_bone_name: None,
            no_rotation: false,
            offset_position: [0.0; 3],
            offset_rotation: [0.0; 3],
            offset_in_owner_frame: false,
            detach_direction: [0.0; 3],
            port_flags: String::new(),
            port_tags: String::new(),
            geometry_tag: None,
            geometry_path,
            material_path,
            unpainted: None,
            children,
        },
    }
}

/// One entry of a manual loadout authored outside DataCore: an object
/// container entity's own `EntityComponentDefaultLoadout`, which replaces its
/// entity class's default loadout.
#[derive(Debug, Clone, Default)]
pub struct ManualLoadoutEntry {
    pub item_port_name: String,
    /// `entityClassName`; empty when the entry references the class by GUID.
    pub entity_class_name: String,
    /// `entityClassReference` record GUID.
    pub entity_class_guid: Option<crate::types::CigGuid>,
    /// The entry's nested manual loadout; `None` leaves the attached entity's
    /// own class loadout.
    pub children: Option<Vec<ManualLoadoutEntry>>,
}

/// Resolve manual loadout entries attached to `parent`, whose item port
/// definitions place them (helper bone, offsets), exactly as a DataCore
/// loadout of `parent` would be resolved.
pub fn resolve_manual_loadout_indexed(
    idx: &EntityIndex,
    parent: &Record,
    entries: &[ManualLoadoutEntry],
) -> Vec<LoadoutNode> {
    let mut nodes = manual_loadout_nodes(idx, entries, 0, &|_| true);
    resolve_ports(idx, parent, &mut nodes, "", &mut |_, _, _| (false, None), &|_| true);
    nodes
}

fn manual_loadout_nodes(
    idx: &EntityIndex,
    entries: &[ManualLoadoutEntry],
    depth: usize,
    mesh_exists: &dyn Fn(&str) -> bool,
) -> Vec<LoadoutNode> {
    if depth >= MAX_LOADOUT_DEPTH {
        return Vec::new();
    }
    let mut nodes = Vec::new();
    for entry in entries {
        let record = entry
            .entity_class_guid
            .as_ref()
            .and_then(|guid| idx.db.record_by_id(guid))
            .or_else(|| {
                (!entry.entity_class_name.is_empty())
                    .then(|| idx.find_record(&entry.entity_class_name))
                    .flatten()
            });
        let Some(record) = record else {
            log::warn!(
                "manual loadout: {} -> {:?}/{:?} (entity not found)",
                entry.item_port_name,
                entry.entity_class_name,
                entry.entity_class_guid
            );
            continue;
        };
        let children = match &entry.children {
            Some(nested) => manual_loadout_nodes(idx, nested, depth + 1, mesh_exists),
            None => {
                resolve_loadout_with_vehicle_port_flags(idx, record, |_, _, _| (false, None), mesh_exists)
                    .root
                    .children
            }
        };
        let (geometry_path, material_path) = idx.query_geometry_paths(record);
        let full_name = idx.db.resolve_string2(record.name_offset);
        nodes.push(LoadoutNode {
            record: *record,
            entity_name: full_name.rsplit('.').next().unwrap_or(full_name).to_owned(),
            item_port_name: entry.item_port_name.clone(),
            helper_bone_name: None,
            no_rotation: false,
            offset_position: [0.0; 3],
            offset_rotation: [0.0; 3],
            offset_in_owner_frame: false,
            detach_direction: [0.0; 3],
            port_flags: String::new(),
            port_tags: String::new(),
            geometry_tag: None,
            geometry_path,
            material_path,
            unpainted: None,
            children,
        });
    }
    nodes
}

/// Nested item-port loadouts can stack through parent ship -> docking module ->
/// vehicle attach -> child vehicle -> turret -> gimbal -> weapon.
const MAX_LOADOUT_DEPTH: usize = 8;

/// Extract a geometry file path from an inline EntityClassDefinition Value.
/// Walks: Components[] → SGeometryResourceParams → Geometry.Geometry.Geometry.path
fn extract_geometry_from_value(entity_val: &Value) -> Option<String> {
    let components = get_array_field(entity_val, "Components")?;
    for comp in components {
        if let Value::Object { type_name, .. } = comp
            && *type_name == "SGeometryResourceParams"
        {
            let geom = get_object_field(comp, "Geometry")?;
            let geom2 = get_object_field(geom, "Geometry")?;
            let geom3 = get_object_field(geom2, "Geometry")?;
            return get_string_field(geom3, "path")
                .filter(|p| !p.is_empty())
                .map(|s| s.to_owned());
        }
    }
    None
}

/// Extract a material file path from an inline EntityClassDefinition Value.
fn extract_material_from_value(entity_val: &Value) -> Option<String> {
    let components = get_array_field(entity_val, "Components")?;
    for comp in components {
        if let Value::Object { type_name, .. } = comp
            && *type_name == "SGeometryResourceParams"
        {
            let geom = get_object_field(comp, "Geometry")?;
            let geom2 = get_object_field(geom, "Geometry")?;
            let mat = get_object_field(geom2, "Material")?;
            return get_string_field(mat, "path")
                .filter(|p| !p.is_empty())
                .map(|s| s.to_owned());
        }
    }
    None
}

/// Extract geometry and material paths from a SubGeometry SGeometryNodeParams Value.
/// Walks: Geometry.Geometry.Geometry.path and Geometry.Geometry.Material.path
fn extract_sub_geometry_paths(node_params: &Value) -> (Option<String>, Option<String>) {
    // SGeometryNodeParams.Geometry = SGeometryDataParams
    // SGeometryDataParams.Geometry = GlobalResourceGeometry { path }
    // SGeometryDataParams.Material = GlobalResourceMaterial { path }
    let geom_data = get_object_field(node_params, "Geometry"); // SGeometryDataParams
    let geom = geom_data
        .and_then(|gd| get_object_field(gd, "Geometry"))      // GlobalResourceGeometry
        .and_then(|g| get_string_field(g, "path"))
        .filter(|p| !p.is_empty())
        .map(|s| s.to_owned());
    let mtl = geom_data
        .and_then(|gd| get_object_field(gd, "Material"))      // GlobalResourceMaterial
        .and_then(|m| get_string_field(m, "path"))
        .filter(|p| !p.is_empty())
        .map(|s| s.to_owned());
    (geom, mtl)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn string(value: &'static str) -> Value<'static> {
        Value::String(value)
    }

    fn object(type_name: &'static str, fields: Vec<(&'static str, Value<'static>)>) -> Value<'static> {
        Value::Object {
            type_name,
            fields,
            record_id: None,
        }
    }

    fn geometry_node(
        tag: &'static str,
        geometry_path: &'static str,
        children: Vec<Value<'static>>,
    ) -> Value<'static> {
        object(
            "SGeometryNodeParams",
            vec![
                (
                    "Geometry",
                    object(
                        "SGeometryDataParams",
                        vec![
                            (
                                "Geometry",
                                object(
                                    "GlobalResourceGeometry",
                                    vec![("path", string(geometry_path))],
                                ),
                            ),
                            (
                                "Material",
                                object("GlobalResourceMaterial", vec![("path", string(""))]),
                            ),
                        ],
                    ),
                ),
                ("SubGeometry", Value::Array(children)),
                ("Tags", string(tag)),
            ],
        )
    }

    /// The Origin 100i door: one item, one variant per ship of the family.
    fn shared_door() -> Value<'static> {
        let door = "Objects/Ships/Shared/Door.cga";
        let mut palette_only = geometry_node("ORIG_135c", "", vec![]);
        // As authored: no mesh, and the mesh path in the material field.
        if let Value::Object { fields, .. } = &mut palette_only
            && let Value::Object { fields, .. } = &mut fields[0].1
        {
            fields[1].1 = object("GlobalResourceMaterial", vec![("path", string(door))]);
        }
        object(
            "SGeometryResourceParams",
            vec![(
                "Geometry",
                geometry_node("", door, vec![
                    geometry_node("Destroyed_DISABLE", "Objects/Other.cga", vec![]),
                    geometry_node("ORIG_125a", door, vec![]),
                    palette_only,
                    geometry_node("Paint_100i_Black", door, vec![]),
                ]),
            )],
        )
    }

    #[test]
    fn parent_entity_tags_select_the_item_variant() {
        let door = [shared_door()];
        let pick = |tags| parent_tag_variant(&door, tags);
        assert_eq!(pick("orig_125a Ship_Dock_Refuel").map(|v| v.tag), Some("ORIG_125a".into()));
        // A palette-only variant is still selected, and its non-material path is dropped.
        assert_eq!(
            pick("ORIG_135c Ship_Dock_Refuel"),
            Some(ParentTagVariant { tag: "ORIG_135c".into(), material_path: None })
        );
        // Whole tags only: no variant for the base ship, for word parts, or for no tags.
        for tags in ["ORIG_100i Ship_Dock_Refuel", "ORIG 125a", "Paint_100i", ""] {
            assert_eq!(pick(tags), None, "{tags}");
        }
    }

    #[test]
    fn parent_tag_variant_prefers_the_most_specific() {
        let item = [object("SGeometryResourceParams", vec![(
            "Geometry",
            geometry_node("", "a.cga", vec![
                geometry_node("Ship", "b.cga", vec![]),
                geometry_node("Ship Rear", "c.cga", vec![]),
            ]),
        )])];
        assert_eq!(parent_tag_variant(&item, "Rear Ship").map(|v| v.tag), Some("Ship Rear".into()));
        assert_eq!(parent_tag_variant(&item, "Ship").map(|v| v.tag), Some("Ship".into()));
    }

    /// The 350r nose fin: its paints are only in `materialVariants`.
    #[test]
    fn host_paint_repaints_a_part_that_inherits_the_model_tag() {
        let material = |tag, path, variants| {
            object("SMaterialNodeParams", vec![
                ("Material", object("GlobalResourceMaterial", vec![("path", string(path))])),
                ("Tags", string(tag)),
                ("materialVariants", Value::Array(variants)),
            ])
        };
        let part = |inherit, sub| {
            [object("SGeometryResourceParams", vec![
                ("Geometry", geometry_node("", "fin.cga", sub)),
                ("Material", material("", "", vec![
                    material("300i_Base", "300i.mtl", vec![]),
                    material("350r_Base", "350r.mtl", vec![]),
                ])),
                ("inheritModelTagFromHost", Value::Bool(inherit)),
            ])]
        };
        let pick = |part: &[Value], tag| host_paint_variant(part, tag).map(|v| (v.tag, v.material_path));
        let fin = part(true, vec![]);
        assert_eq!(pick(&fin, "350R_base"), Some(("350r_Base".into(), Some("350r.mtl".into()))));
        assert_eq!(pick(&fin, "350r"), None, "whole tags only");
        let both = part(true, vec![geometry_node("350r_Base", "fin.cga", vec![])]);
        assert_eq!(pick(&both, "350r_Base"), Some(("350r_Base".into(), None)), "SubGeometry goes first");
    }

    /// The Idris nose weapons: they do not inherit the model tag, yet each lists a
    /// variant for the tag of each Idris paint. One paint brings a palette only.
    #[test]
    fn host_paint_repaints_a_part_that_lists_the_paint_tag_itself() {
        let gun = [object("SGeometryResourceParams", vec![
            ("Geometry", geometry_node("", "gun.cga", vec![
                geometry_node("Paint_Idris_Camo", "gun.cga", vec![]),
                geometry_node("Paint_Idris_Shark", "gun.cga", vec![]),
            ])),
            ("inheritModelTagFromHost", Value::Bool(false)),
        ])];
        let pick = |tag| host_paint_variant(&gun, tag).map(|v| (v.tag, v.material_path));
        assert_eq!(pick("paint_idris_shark"), Some(("Paint_Idris_Shark".into(), None)));
        assert_eq!(pick("Paint_Idris"), None, "whole tags only");
        assert_eq!(pick("Paint_Sabre"), None, "a paint the gun does not list");

        // The paint list puts each paint on the same gun: one it does not list gives its own look back.
        let own = PartLook { material_path: Some("gun.mtl".into()), geometry_tag: None };
        let shark = PartLook { geometry_tag: Some("Paint_Idris_Shark".into()), ..own.clone() };
        assert_eq!(painted_look(&gun, &own, "Paint_Idris_Shark"), (shark, false), "and the tag stops here");
        assert_eq!(painted_look(&gun, &own, "Paint_Sabre"), (own, false));
    }

    fn attach_impl(type_name: &'static str, helper_name: &'static str) -> Value<'static> {
        let helper = object("SItemPortDefHelper", vec![("Name", string(helper_name))]);
        let helper_node = object("SItemPortDefHelperNode", vec![("Helper", helper)]);
        object(type_name, vec![("Helper", helper_node)])
    }

    #[test]
    fn entity_attachment_without_helper_offsets_in_owner_frame() {
        let entity = "SItemPortDefAttachmentImplementationEntity";
        assert!(offset_in_owner_frame(Some(&attach_impl(entity, ""))));
        assert!(!offset_in_owner_frame(Some(&attach_impl(entity, "$slot_display_01"))));
        assert!(!offset_in_owner_frame(Some(&attach_impl(
            "SItemPortDefAttachmentImplementationBone",
            ""
        ))));
        assert!(!offset_in_owner_frame(None));
    }

    #[test]
    fn collect_sub_geometry_variants_flattens_nested_tags() {
        let front = geometry_node(
            "front",
            "Objects/Ships/Vulture/Front_Left.cga",
            vec![
                geometry_node("left", "Objects/Ships/Vulture/Front_Left.cga", Vec::new()),
                geometry_node("right", "Objects/Ships/Vulture/Front_Right.cga", Vec::new()),
            ],
        );

        let mut variants = Vec::new();
        collect_sub_geometry_variants(&front, &[], &mut variants);

        assert!(variants.iter().any(|variant| {
            variant.tag == "front left"
                && variant.geometry_path == "Objects/Ships/Vulture/Front_Left.cga"
        }));
        assert!(variants.iter().any(|variant| {
            variant.tag == "front right"
                && variant.geometry_path == "Objects/Ships/Vulture/Front_Right.cga"
        }));
    }

    #[test]
    fn match_sub_geometry_variant_prefers_most_specific_selector() {
        let variants = vec![
            SubGeometryVariant {
                tag: "front".to_string(),
                geometry_path: "Objects/Ships/Vulture/Front_Left.cga".to_string(),
                material_path: String::new(),
                deformer_type: String::new(),
            },
            SubGeometryVariant {
                tag: "front left".to_string(),
                geometry_path: "Objects/Ships/Vulture/Front_Left.cga".to_string(),
                material_path: String::new(),
                deformer_type: String::new(),
            },
            SubGeometryVariant {
                tag: "front right".to_string(),
                geometry_path: "Objects/Ships/Vulture/Front_Right.cga".to_string(),
                material_path: String::new(),
                deformer_type: String::new(),
            },
            SubGeometryVariant {
                tag: "rear".to_string(),
                geometry_path: "Objects/Ships/Vulture/Rear.cga".to_string(),
                material_path: String::new(),
                deformer_type: String::new(),
            },
        ];

        let matched = match_sub_geometry_variant(
            &variants,
            None,
            None,
            "",
            None,
            "hardpoint_thruster_vtol_front_right",
            VariantFallback::DoorAssembly(""),
        )
        .expect("front-right hardpoint should match nested right variant");

        assert_eq!(matched.tag, "front right");
        assert_eq!(
            matched.geometry_path,
            "Objects/Ships/Vulture/Front_Right.cga"
        );
    }

    #[test]
    fn assembly_selector_is_used_after_existing_selectors_miss() {
        let variants: Vec<_> = ["blue port outer", "blue port outer hatch", "explicit"]
            .into_iter()
            .map(|tag| SubGeometryVariant {
                tag: tag.into(),
                geometry_path: tag.into(),
                material_path: String::new(),
                deformer_type: String::new(),
            })
            .collect();

        for (port, local_flags, assembly_selector, expected) in [
            ("outer", "blue port outer", "blue port outer", Some("blue port outer")),
            (
                "nested",
                "hatch",
                "blue port outer hatch",
                Some("blue port outer hatch"),
            ),
            ("explicit", "blue port outer", "blue port outer", Some("explicit")),
            ("nested", "hatch", "", None),
        ] {
            let selected = match_sub_geometry_variant(
                &variants, None, Some(local_flags), "", None, port,
                VariantFallback::DoorAssembly(assembly_selector),
            );
            assert_eq!(selected.map(|variant| variant.tag.as_str()), expected);
        }
    }

    #[test]
    fn assembly_selector_inherits_nested_flags_and_resets_at_a_vehicle() {
        let outer = assembly_selector(true, Some("blue port outer"), "", "");
        assert_eq!(
            assembly_selector(false, Some("hatch"), &outer, "hatch"),
            "blue port outer hatch"
        );
        assert_eq!(assembly_selector(false, None, &outer, ""), outer);
        assert_eq!(assembly_selector(true, None, &outer, "hatch"), "");
        assert_eq!(assembly_selector(true, Some("green"), &outer, "hatch"), "green");
        assert_eq!(assembly_selector(false, Some("hatch"), "", "hatch"), "");
    }

    #[test]
    fn vehicle_port_flags_are_a_unique_last_resort() {
        let variants: Vec<_> = ["left", "right", "upperright", "front right"]
            .into_iter()
            .map(|tag| SubGeometryVariant {
                tag: tag.into(),
                geometry_path: tag.into(),
                material_path: String::new(),
                deformer_type: String::new(),
            })
            .collect();

        for (tags, helper, port, flags, expected) in [
            (
                "", None, "hardpoint_mount", "uneditable upperright", Some("upperright"),
            ),
            ("", None, "hardpoint_left", "right", Some("left")),
            ("", Some("helper_left"), "hardpoint_right", "right", Some("left")),
            ("left", Some("helper_right"), "hardpoint_right", "right", Some("left")),
            ("", None, "unmatched", "left right", None),
            ("", None, "unmatched", "front left right", Some("front right")),
            ("", None, "unmatched", "maneuver orientation +Y/+Z uneditable", None),
        ] {
            let selected = match_sub_geometry_variant(
                &variants,
                None,
                Some(flags),
                tags,
                helper,
                port,
                VariantFallback::VehiclePort(flags),
            );
            assert_eq!(selected.map(|variant| variant.tag.as_str()), expected, "{port}/{flags}");
        }

        let mut variants = variants;
        let mut alternate = variants[2].clone();
        alternate.material_path = "alternative.mtl".into();
        variants.push(alternate);
        assert!(match_sub_geometry_variant(
            &variants, None, Some("upperright"), "", None, "unmatched",
            VariantFallback::VehiclePort("upperright"),
        ).is_none());
    }

    #[test]
    fn variant_fallback_uses_only_the_direct_vehicle_or_door_selector() {
        let variants: Vec<_> = ["left", "right"]
            .into_iter()
            .map(|tag| SubGeometryVariant {
                tag: tag.into(),
                geometry_path: tag.into(),
                material_path: String::new(),
                deformer_type: String::new(),
            })
            .collect();
        for (door, parent_is_vehicle, flags, expected) in [
            ("", true, Some("uneditable right"), Some("right")),
            // DataCore flags on a non-vehicle parent do not select a variant.
            ("", false, Some("uneditable right"), None),
            // A docked vehicle uses its own XML, or nothing when that has no flags.
            ("", true, None, None),
            // The guard blocks the port name; the door selector still applies.
            ("right", false, Some("hatch"), Some("right")),
        ] {
            let selected = match_sub_geometry_variant(
                &variants, Some("Objects/Example/Base.cga"), flags, "", None, "mount",
                variant_fallback(door, parent_is_vehicle, flags),
            );
            assert_eq!(
                selected.map(|variant| variant.tag.as_str()), expected,
                "door={door:?}, vehicle={parent_is_vehicle}, flags={flags:?}"
            );
        }
        // A non-door passes no selector on, so its children inherit nothing.
        assert_eq!(assembly_selector(false, Some("right"), "", "right"), "");
    }

    #[test]
    fn authored_port_flags_guard_name_inference() {
        let variants = [SubGeometryVariant {
            tag: "right".into(),
            geometry_path: "Objects/Example/Right.cga".into(),
            material_path: "Objects/Example/Right.mtl".into(),
            deformer_type: String::new(),
        }];
        let other_base = Some("Objects/Example/Base.cga");
        for (base, flags, tags, selects_variant) in [
            (other_base, Some("uneditable"), "", false),
            (other_base, Some(""), "", false),
            (other_base, Some("uneditable right"), "", true),
            (Some("objects\\example\\right.cga"), Some("uneditable"), "", true),
            (None, Some("uneditable"), "", true),
            (other_base, None, "", true),
            (other_base, Some("uneditable"), "right", true),
        ] {
            let selected = match_sub_geometry_variant(
                &variants, base, flags, tags, None, "hardpoint_right",
                VariantFallback::DoorAssembly(""),
            );
            assert_eq!(
                selected.map(|variant| variant.material_path.as_str()),
                selects_variant.then_some("Objects/Example/Right.mtl"),
                "base={base:?}, flags={flags:?}, tags={tags:?}"
            );
        }
    }

    #[test]
    fn base_mesh_identity_uses_archive_path() {
        let variants = [
            SubGeometryVariant {
                tag: "left".into(),
                geometry_path: "Objects/Example/Left.cga".into(),
                material_path: "Objects/Example/Left.mtl".into(),
                deformer_type: String::new(),
            },
            SubGeometryVariant {
                tag: "right".into(),
                geometry_path: "Objects/Example/Right.cga".into(),
                material_path: "Objects/Example/Right.mtl".into(),
                deformer_type: String::new(),
            },
        ];
        let selected = match_sub_geometry_variant(
            &variants,
            Some("Data\\objects\\example\\left.cga"),
            Some("uneditable"),
            "",
            None,
            "hardpoint_right",
            VariantFallback::DoorAssembly(""),
        )
        .expect("the base mesh belongs to the variant tree");
        assert_eq!(selected.geometry_path, "Objects/Example/Right.cga");
        assert_eq!(selected.material_path, "Objects/Example/Right.mtl");
    }

    #[test]
    fn has_multiple_geometry_variants_ignores_material_only_differences() {
        let variants = vec![
            SubGeometryVariant {
                tag: "brown01".to_string(),
                geometry_path: "Objects/fps_weapons/gadgets/grin/multitool/Cutter/gdgt_fps_grin_multitool_cutter.cgf".to_string(),
                material_path: "Objects/fps_weapons/gadgets/grin/multitool/Cutter/gdgt_fps_grin_multitool_cutter_mirage_mat.mtl".to_string(),
                deformer_type: String::new(),
            },
            SubGeometryVariant {
                tag: "red01".to_string(),
                geometry_path: "Objects/fps_weapons/gadgets/grin/multitool/Cutter/gdgt_fps_grin_multitool_cutter.cgf".to_string(),
                material_path: "Objects/fps_weapons/gadgets/grin/multitool/Cutter/gdgt_fps_grin_multitool_cutter_bloodline_mat.mtl".to_string(),
                deformer_type: String::new(),
            },
        ];

        assert!(!has_multiple_geometry_variants(&variants));
    }

    #[test]
    fn unclaimed_sub_geometry_fallback_preserves_default_geometry() {
        assert!(!should_use_unclaimed_sub_geometry_fallback(Some(
            "Objects/fps_weapons/attachments/magazines/behr/mgzn_s03_behr_5rb_01.cgf"
        )));
        assert!(should_use_unclaimed_sub_geometry_fallback(None));
    }
}

/// Extract the loadout from an inline EntityClassDefinition Value.
/// Walks: Components[] → SEntityComponentDefaultLoadoutParams → loadout
fn extract_loadout_from_value<'v, 'a>(entity_val: &'v Value<'a>) -> Option<&'v Value<'a>> {
    let components = get_array_field(entity_val, "Components")?;
    for comp in components {
        if let Value::Object { type_name, .. } = comp
            && *type_name == "SEntityComponentDefaultLoadoutParams"
        {
            return get_object_field(comp, "loadout");
        }
    }
    None
}

/// Lowercased port names that a loadout names, filled or empty.
fn authored_ports(loadout: &Value) -> HashSet<String> {
    get_array_field(loadout, "entries")
        .into_iter()
        .flatten()
        .filter_map(|entry| get_string_field(entry, "itemPortName"))
        .map(str::to_ascii_lowercase)
        .collect()
}

/// The item port container components of `record`. References stay GUIDs: a port
/// can reference items whose whole graph is over the materialization limit, and
/// the query then fails for every port of the record.
fn item_port_containers<'a>(db: &'a Database<'a>, record: &Record) -> Vec<Value<'a>> {
    db.compile_path::<Value>(record.struct_id(), "Components[SItemPortContainerComponentParams]")
        .and_then(|compiled| db.query_no_references(&compiled, record))
        .unwrap_or_else(|error| {
            log::warn!("item ports of {}: {error}", db.resolve_string2(record.name_offset));
            Vec::new()
        })
}

/// The items that the ports of `record` name themselves
/// (`SItemPortDef.defaultItem`), as a manual loadout.
fn default_item_loadout<'a>(db: &'a Database<'a>, record: &Record) -> Value<'a> {
    let object = |type_name, fields| Value::Object { type_name, fields, record_id: None };
    let containers = item_port_containers(db, record);
    let entries = containers
        .iter()
        .filter_map(|container| get_array_field(container, "Ports"))
        .flatten()
        .filter_map(|port| {
            let item = get_guid_field(get_object_field(port, "defaultItem")?, "entityClass")?;
            let port_name = get_string_field(port, "Name").filter(|name| !name.is_empty())?;
            Some(object(
                "SItemPortLoadoutEntryParams",
                vec![("itemPortName", Value::String(port_name)), ("entityClassReference", Value::Guid(item))],
            ))
        })
        .collect();
    object("SItemPortLoadoutManualParams", vec![("entries", Value::Array(entries))])
}

/// Collect the class default loadout of `record`, except on `authored` ports:
/// the entry that attaches the item wins there, also when it leaves the port empty.
/// A port that neither names, not even as empty, holds its own default item.
fn collect_default_entries(
    idx: &EntityIndex,
    record: &Record,
    authored: &HashSet<String>,
    out: &mut Vec<LoadoutNode>,
    depth: usize,
) {
    let mut named_ports = authored.clone();
    // The Value includes nested loadout entries, so one query covers the tree.
    if let Ok(compiled) = idx.db.compile_path::<Value>(
        record.struct_id(),
        "Components[SEntityComponentDefaultLoadoutParams]",
    ) && let Ok(components) = idx.db.query_no_references(&compiled, record)
    {
        for component in &components {
            if let Some(loadout) = get_object_field(component, "loadout") {
                collect_entries_recursive(idx, Some(record), loadout, authored, out, depth);
                named_ports.extend(authored_ports(loadout));
            }
        }
    }
    let default_items = default_item_loadout(idx.db, record);
    collect_entries_recursive(idx, Some(record), &default_items, &named_ports, out, depth);
}

/// The record that the entry's `entityClassReference` points to.
fn referenced_record<'a>(idx: &EntityIndex<'a>, entry: &Value) -> Option<&'a Record> {
    get_guid_field(entry, "entityClassReference")
        .or_else(|| get_object_field(entry, "entityClassReference").and_then(get_record_id))
        .and_then(|guid| idx.db.record_by_id(&guid))
}

/// Item ports of `record`: lowercase name -> accepted attachment types.
fn item_port_types(db: &Database, record: &Record) -> HashMap<String, Vec<String>> {
    item_port_containers(db, record)
        .iter()
        .filter_map(|component| get_array_field(component, "Ports"))
        .flatten()
        .filter_map(|port| {
            let types = get_array_field(port, "Types").into_iter().flatten();
            let types = types.filter_map(|t| match get_field(t, "Type") {
                Some(Value::Enum(name)) => Some((*name).to_owned()),
                _ => None,
            });
            let types = types.collect();
            Some((get_string_field(port, "Name")?.to_ascii_lowercase(), types))
        })
        .collect()
}

/// Whether the item has the type that a port accepts.
fn has_accepted_type(db: &Database, item: &Record, accepted: &[String]) -> bool {
    db.compile_path::<String>(item.struct_id(), "Components[SAttachableComponentParams].AttachDef.Type")
        .and_then(|compiled| db.query_single::<String>(&compiled, item))
        .ok()
        .flatten()
        .is_some_and(|item_type| accepted.contains(&item_type))
}

/// Whether an entry that names one item and references another means the
/// referenced one. Neither field is always the current one: a gun or missile
/// name is left over on a gimbal mount, but a ship variant names its own part
/// and still references the part of its base ship. So the name wins, unless
/// only the referenced item fits the port of `parent`, or it has more of the
/// ports that the entry's `nested` loadout fills.
fn reference_fits_better(
    idx: &EntityIndex,
    parent: Option<&Record>,
    port_name: &str,
    nested: &HashSet<String>,
    named: &Record,
    referenced: &Record,
) -> bool {
    if named.id == referenced.id {
        return false;
    }
    let parent_ports = parent.map(|item| item_port_types(idx.db, item)).unwrap_or_default();
    if let Some(accepted) = parent_ports.get(&port_name.to_ascii_lowercase())
        && has_accepted_type(idx.db, referenced, accepted)
        && !has_accepted_type(idx.db, named, accepted)
    {
        return true;
    }
    let filled_ports = |item| {
        let ports = item_port_types(idx.db, item);
        nested.iter().filter(|port| ports.contains_key(*port)).count()
    };
    filled_ports(referenced) > filled_ports(named)
}

/// Walk a loadout Value tree recursively, collecting LoadoutNodes.
/// `parent` is the item whose ports the entries fill, when it is known.
/// Entries on a port in `skip_ports` (lowercase) are left out.
/// The `loadout_value` is a SItemPortLoadoutManualParams with an `entries` array.
/// Each entry may have its own nested `loadout` field, and may reference child
/// entities via either `entityClassName` (string) or `entityClassReference` (inline record).
fn collect_entries_recursive(
    idx: &EntityIndex,
    parent: Option<&Record>,
    loadout_value: &Value,
    skip_ports: &HashSet<String>,
    out: &mut Vec<LoadoutNode>,
    depth: usize,
) {
    if depth >= MAX_LOADOUT_DEPTH {
        return;
    }

    let entries = match get_array_field(loadout_value, "entries") {
        Some(e) => e,
        None => return,
    };

    let indent = "  ".repeat(depth + 1);

    for entry in entries {
        let port_name = get_string_field(entry, "itemPortName").unwrap_or("");
        if skip_ports.contains(&port_name.to_ascii_lowercase()) {
            continue;
        }
        let mut class_name = get_string_field(entry, "entityClassName").unwrap_or("");
        let nested_loadout = get_object_field(entry, "loadout");
        let authored = nested_loadout.map(authored_ports).unwrap_or_default();
        let named = idx.find_record(class_name);
        let referenced = referenced_record(idx, entry);
        if let (Some(named), Some(referenced)) = (named, referenced)
            && reference_fits_better(idx, parent, port_name, &authored, named, referenced)
        {
            class_name = "";
        }

        // Recurse into the entry's own nested loadout (from the parent's Value tree)
        let mut grandchildren = Vec::new();
        if let Some(nested_loadout) = nested_loadout {
            let item = if class_name.is_empty() { referenced } else { named };
            collect_entries_recursive(idx, item, nested_loadout, &HashSet::new(), &mut grandchildren, depth + 1);
        }

        if !class_name.is_empty() {
            // Path A: entityClassName — O(1) lookup via EntityIndex
            let direct_record = idx.find_record(class_name);
            let alias = if direct_record.is_none() && !idx.loadout_aliases.is_empty() {
                idx.loadout_aliases.get(&class_name.to_lowercase())
            } else {
                None
            };
            let Some(child_record) = direct_record.or_else(|| alias.map(|alias| alias.record)) else {
                log::warn!("{indent}loadout: {port_name} -> {class_name} (entity not found in EntityIndex)");
                continue;
            };
            collect_default_entries(idx, child_record, &authored, &mut grandchildren, depth + 1);
            let (mut child_geom, child_mtl) = idx.query_geometry_paths(child_record);
            if let Some(alias) = alias {
                log::info!(
                    "{indent}loadout: {port_name} -> {class_name} via {}",
                    idx.db.resolve_string2(alias.record.name_offset)
                );
                if let Some(geometry_path) = &alias.geometry_path {
                    child_geom = Some(geometry_path.clone());
                }
            }
            log::debug!(
                "{indent}loadout: {port_name} -> {class_name} ({})",
                if child_geom.is_some() { "has geometry" } else { "no geometry" }
            );
            out.push(LoadoutNode {
                record: *child_record,
                entity_name: class_name.to_owned(),
                item_port_name: port_name.to_owned(),
                helper_bone_name: None,
                no_rotation: false,
                offset_position: [0.0; 3],
                offset_rotation: [0.0; 3],
                offset_in_owner_frame: false,
                detach_direction: [0.0; 3],
                port_flags: String::new(),
                port_tags: String::new(),
                geometry_tag: None,
                geometry_path: child_geom,
                material_path: child_mtl,
                unpainted: None,
                children: grandchildren,
            });
        } else if let Some(ref_val) = get_object_field(entry, "entityClassReference") {
            // Path B: entityClassReference materialized as Object (may be shallow).
            // Try extracting geometry from Value; fall back to targeted record query.
            let mut ref_geom = extract_geometry_from_value(ref_val);
            let mut ref_mtl = extract_material_from_value(ref_val);

            // Also walk the referenced entity's own loadout for further children
            if let Some(ref_loadout) = extract_loadout_from_value(ref_val) {
                collect_entries_recursive(idx, referenced, ref_loadout, &authored, &mut grandchildren, depth + 1);
            }

            // Resolve the entity record. Prefer the record_id stamped by the
            // materializer (always correct), fall back to className name lookup.
            let record_from_id = get_record_id(ref_val)
                .and_then(|guid| idx.db.record_by_id(&guid));

            let ref_name = if let Some(rec) = record_from_id {
                // Use the actual record name from the DataCore
                let full_name = idx.db.resolve_string2(rec.name_offset);
                full_name.rsplit('.').next().unwrap_or(full_name).to_owned()
            } else {
                get_string_field(ref_val, "className")
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_owned())
                    .or_else(|| {
                        ref_geom.as_ref().map(|p| {
                            p.rsplit(['/', '\\'])
                                .next()
                                .unwrap_or(p)
                                .split('.')
                                .next()
                                .unwrap_or(p)
                                .to_owned()
                        })
                    })
                    .unwrap_or_else(|| format!("<ref@{port_name}>"))
            };

            // Use record_id record first, then try name lookup as fallback
            let record = record_from_id.or_else(|| idx.find_record(&ref_name));

            // If geometry or material wasn't in the Value (truncated by depth
            // limit), try a targeted record query via EntityIndex.
            if ref_geom.is_none() || ref_mtl.is_none() {
                if let Some(rec) = record {
                    let (g, m) = idx.query_geometry_paths(rec);
                    if ref_geom.is_none() {
                        ref_geom = g;
                    }
                    if ref_mtl.is_none() {
                        ref_mtl = m;
                    }
                }
            }

            let has_geom = ref_geom.is_some();
            log::debug!(
                "{indent}loadout: {port_name} -> {ref_name} (ref, {})",
                if has_geom {
                    "has geometry"
                } else {
                    "no geometry"
                }
            );

            if let Some(rec) = record {
                out.push(LoadoutNode {
                    record: *rec,
                    entity_name: ref_name,
                    item_port_name: port_name.to_owned(),
                    helper_bone_name: None,
                    no_rotation: false,
                    offset_position: [0.0; 3],
                    offset_rotation: [0.0; 3],
                    offset_in_owner_frame: false,
                    detach_direction: [0.0; 3],
                    port_flags: String::new(),
                    port_tags: String::new(),
                    geometry_tag: None,
                    geometry_path: ref_geom,
                    material_path: ref_mtl,
                    unpainted: None,
                    children: grandchildren,
                });
            } else if has_geom {
                // No record found but we have geometry from the reference —
                // use a dummy record (geometry path is what matters for export)
                log::debug!("{indent}  (no record for '{ref_name}', using ref geometry)");
                out.push(LoadoutNode {
                    record: match idx.db.records().first() {
                        Some(r) => *r,
                        None => continue, // skip node if DB has no records
                    },
                    entity_name: ref_name,
                    item_port_name: port_name.to_owned(),
                    helper_bone_name: None,
                    no_rotation: false,
                    offset_position: [0.0; 3],
                    offset_rotation: [0.0; 3],
                    offset_in_owner_frame: false,
                    detach_direction: [0.0; 3],
                    port_flags: String::new(),
                    port_tags: String::new(),
                    geometry_tag: None,
                    geometry_path: ref_geom,
                    material_path: ref_mtl,
                    unpainted: None,
                    children: grandchildren,
                });
            }
        } else if let Some(guid) = get_guid_field(entry, "entityClassReference") {
            // Path C: entityClassReference truncated to Guid by depth limit.
            // Look up the referenced record, query geometry, and resolve its loadout.
            if let Some(ref_record) = idx.db.record_by_id(&guid) {
                let ref_name = idx.db.resolve_string2(ref_record.name_offset);
                let short_name = ref_name.rsplit('.').next().unwrap_or(ref_name).to_string();
                let (ref_geom, ref_mtl) = idx.query_geometry_paths(ref_record);

                collect_default_entries(idx, ref_record, &authored, &mut grandchildren, depth + 1);

                let has_geom = ref_geom.is_some();
                log::debug!(
                    "{indent}loadout: {port_name} -> {short_name} (ref/guid, {})",
                    if has_geom {
                        "has geometry"
                    } else {
                        "no geometry"
                    }
                );
                out.push(LoadoutNode {
                    record: *ref_record,
                    entity_name: short_name,
                    item_port_name: port_name.to_owned(),
                    helper_bone_name: None,
            no_rotation: false,
            offset_position: [0.0; 3],
            offset_rotation: [0.0; 3],
            offset_in_owner_frame: false,
            detach_direction: [0.0; 3],
            port_flags: String::new(),
            port_tags: String::new(),
            geometry_tag: None,
                    geometry_path: ref_geom,
                    material_path: ref_mtl,
                    unpainted: None,
                    children: grandchildren,
                });
            }
        }
        // else: both entityClassName and entityClassReference are empty — skip
    }
}
