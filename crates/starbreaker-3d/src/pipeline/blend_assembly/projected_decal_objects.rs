//! The datablocks of the projected decals (`projected_decals.rs`) in `scene.blend`:
//! [`ProjectedDecals::write`] writes the empty of each projector, the decal meshes with their objects, and the
//! report of the package root. The materials come last, with [`ProjectedDecals::write_into`]: the emission sampling
//! of a copy needs the faces of all the decal meshes (`glow_sampling.rs`). They go directly into the file, because a
//! large room has gigabytes of them (WOR-4062).
//!
//! The file then holds, for every paint of the ship: one object for each projector on each object
//! ([`DecalObject`]), one mesh for each different result, and rows in the paint table for what changes with the
//! paint (`paint_table/decals.rs`). An object that the paint of the export does not have is hidden. The file
//! leaves out what no picture shows: faces under a higher solid decal, a decal object with no face left, and
//! mesh layers that no material reads (`projected_decals.rs`, WOR-4056).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use glam::DMat4;
use serde_json::{json, Value};
use starbreaker_blend::projected_decals::axes;
use starbreaker_blend::node_tree::NodeTree;
use starbreaker_blend::{IdPropValue, Properties, PtrAlloc};
use starbreaker_nodes::{new_mesh, to_python_json, SceneObject, Shows, HIDE_RENDER, HIDE_SHADOW, HIDE_VIEWPORT, PROP_DECAL_PROJECTOR};

use super::decal_rules::Role;
use super::instance_glow;
use super::material_source::WRITER;
use super::object_frame::ObjectFrame;
use super::paint_table::{DecalRow, PaintTable};
use super::projected_decals::{FoundDecals, Piece, Projector};
use super::raised_sheets::{raised_copy, raised_name};
use super::scene_materials::{Counted, SceneMaterial, SceneMaterials};
use super::LinkedMeshInstance;
use crate::error::Error;

/// The projected decals of one `scene.blend`.
#[derive(Default)]
pub(super) struct ProjectedDecals {
    /// The datablocks of the objects and meshes, without the materials.
    pub(super) blocks: Vec<u8>,
    /// The address of each object, and whether it is in the interior collection.
    pub(super) objects: Vec<(u64, bool)>,
    /// The name of each material and the material, by address.
    pub(super) copies: BTreeMap<u64, (String, SceneMaterial)>,
    /// The mesh that each decal object shows, and the address of the material that it draws in each slot. A hidden
    /// object is one too.
    pub(super) shown: Vec<(Arc<Piece>, Vec<u64>)>,
    /// `starbreaker_projector_report` in each paint. Empty: the scene has no projector.
    pub(super) reports: Vec<String>,
    /// A decal object that is not the same in each paint -> the address of its mesh in each paint. `None`: it is not there.
    pub(super) in_paints: HashMap<u64, Vec<Option<u64>>>,
    /// No object lost a decal ([`FoundDecals::lost`]). Else the pass stays open.
    pub(super) is_complete: bool,
}

/// The name of the report on the package root.
pub(super) const REPORT_PROPERTY: &str = "starbreaker_projector_report";

fn text(name: &str, value: &str) -> (String, IdPropValue) {
    (name.to_string(), IdPropValue::String(value.to_string()))
}

fn json_text(name: &str, value: &Value) -> (String, IdPropValue) {
    text(name, &to_python_json(value))
}

/// The decal mesh object of one projector on one object of the scene.
struct DecalObject<'a> {
    /// The pieces with a different mesh, first the one that the file shows.
    meshes: Vec<&'a Arc<Piece>>,
    /// For each paint the place in `meshes`, the piece and its slots that are raised sheets. `None`: the paint has
    /// no decal here.
    paints: Vec<Option<(usize, &'a Piece, &'a BTreeSet<u32>)>>,
}

/// Two pieces of one object and one projector have the same mesh. Their materials can be different.
fn is_same_mesh(a: &Piece, b: &Piece) -> bool {
    std::ptr::eq(a, b) || a.materials.len() == b.materials.len() && a.cut.face_names == b.cut.face_names && a.cut.mesh == b.cut.mesh
}

/// The decal objects of all paints: those of the export in its order, then each other one after the first paint that shows it.
fn decal_objects<'a>(paints: &'a [FoundDecals], sheets: &'a [Vec<BTreeSet<u32>>]) -> Vec<DecalObject<'a>> {
    static NONE: BTreeSet<u32> = BTreeSet::new();
    let mut objects: Vec<DecalObject> = Vec::new();
    let mut places: HashMap<(usize, usize), usize> = HashMap::new();
    for (paint, found) in paints.iter().enumerate() {
        for (index, piece) in found.pieces.iter().enumerate() {
            let place = *places.entry((piece.projector, piece.instance)).or_insert_with(|| {
                objects.push(DecalObject { meshes: Vec::new(), paints: vec![None; paints.len()] });
                objects.len() - 1
            });
            let object = &mut objects[place];
            let mesh = object.meshes.iter().position(|other| is_same_mesh(other, piece)).unwrap_or_else(|| {
                object.meshes.push(piece);
                object.meshes.len() - 1
            });
            let raised = sheets.get(paint).and_then(|sheets| sheets.get(index)).unwrap_or(&NONE);
            object.paints[paint] = Some((mesh, piece, raised));
        }
    }
    objects
}

/// Makes the materials of the decal meshes. Each one is there once, in all paints.
struct Maker<'a> {
    ptrs: &'a mut PtrAlloc,
    materials: &'a mut SceneMaterials,
    /// The projectors of the scene, and the address of the empty of each one.
    projectors: &'a [Projector],
    empties: Vec<u64>,
    /// Projector -> the address of its group.
    chains: HashMap<usize, u64>,
    /// Receiver -> its tree with its values in one group, which its decals share.
    receivers: HashMap<String, NodeTree>,
    decals: HashMap<(String, usize), u64>,
    /// The copies for raised sheets. `None`: the material draws nothing, and has none.
    raised: HashMap<(String, usize), Option<(u64, String)>>,
    made: ProjectedDecals,
}

impl Maker<'_> {
    fn chain(&mut self, projector: usize) -> u64 {
        if let Some(&chain) = self.chains.get(&projector) {
            return chain;
        }
        let of = |&index: &usize| {
            let Projector { key, name, world, decal, .. } = &self.projectors[index];
            let material = &decal.as_ref().expect("only a decal that is drawn is in a chain").material;
            starbreaker_nodes::Projector { key, empty: (name, self.empties[index]), axes: axes(world), material }
        };
        let chain = self.projectors[projector].chain.iter().map(of).collect::<Vec<_>>();
        let chain = self.materials.library.projector_chain(self.ptrs, &chain);
        self.chains.insert(projector, chain);
        chain
    }

    fn name(&self, receiver: &str, projector: usize) -> String {
        format!("{receiver} + {}", self.projectors[projector].name)
    }

    /// The material `receiver` with the group of the projector in front of its lighting. The exporter's mark
    /// is not on it, as on each copy.
    fn decal_material(&mut self, receiver: &str, projector: usize) -> SceneMaterial {
        let chain = self.chain(projector);
        let (source, key) = (&self.materials.materials[receiver], &self.projectors[projector].key);
        if !self.receivers.contains_key(receiver) {
            let shared = self.materials.library.shared_receiver(self.ptrs, &source.tree, receiver);
            self.receivers.insert(receiver.to_string(), shared);
        }
        let tree = self.materials.library.projected_decal_tree(self.ptrs, &self.receivers[receiver], chain, key);
        let mut properties: Vec<_> = source.properties.values().iter().filter(|(name, _)| name != WRITER).cloned().collect();
        properties.push(text(PROP_DECAL_PROJECTOR, key));
        SceneMaterial {
            tree_ptr: self.ptrs.alloc(),
            tree,
            cull_back: source.cull_back,
            blended: source.blended,
            properties: Properties::new(self.ptrs, properties),
            cycles: Properties::default(),
            role: Role::Other,
            counted: Counted::No,
        }
    }

    fn add(&mut self, material: SceneMaterial, name: String) -> u64 {
        let ptr = self.ptrs.alloc();
        self.made.copies.insert(ptr, (name, material));
        ptr
    }

    /// The copy of the material `receiver` with the decal in it.
    fn decal(&mut self, receiver: &str, projector: usize) -> u64 {
        let key = (receiver.to_string(), projector);
        if let Some(&ptr) = self.decals.get(&key) {
            return ptr;
        }
        let material = self.decal_material(receiver, projector);
        let ptr = self.add(material, self.name(receiver, projector));
        self.decals.insert(key, ptr);
        ptr
    }

    /// The copy of that one for a raised sheet: its address and its name.
    fn raised(&mut self, receiver: &str, projector: usize) -> Option<(u64, String)> {
        let key = (receiver.to_string(), projector);
        if let Some(known) = self.raised.get(&key) {
            return known.clone();
        }
        let source = self.decal(receiver, projector);
        let (name, source) = &self.made.copies[&source];
        let copy = raised_copy(self.ptrs, &mut self.materials.library, source, name);
        let name = raised_name(name);
        let copy = copy.map(|copy| (self.add(copy, name.clone()), name));
        self.raised.insert(key, copy.clone());
        copy
    }

    /// Write the object with all its meshes, and give it its rows in the `table`.
    fn object(&mut self, object: &DecalObject, instance: &LinkedMeshInstance, table: &mut PaintTable) -> Result<(), Error> {
        let projector = object.meshes[0].projector;
        let name = format!("decal {} {}", self.projectors[projector].name, instance.name);
        let mut addresses = Vec::new();
        let mut shown = None;
        for (place, piece) in object.meshes.iter().enumerate() {
            let slots = piece.materials.iter().map(|receiver| self.decal(receiver, projector)).collect::<Vec<_>>();
            let stored = piece.source.new_like(new_mesh(), &piece.cut.mesh, piece.cut.face_names.clone());
            let name = if place == 0 { name.clone() } else { format!("{name}.{place:03}") };
            let ptr = self.ptrs.alloc();
            stored.write(&mut self.made.blocks, self.ptrs, ptr, &name, &piece.cut.mesh, &slots, &Properties::default()).map_err(Error::Other)?;
            addresses.push(ptr);
            shown.get_or_insert(slots);
        }
        let mut own = vec![0; object.meshes[0].materials.len()];
        let mut rows = Vec::new();
        for (paint, shown) in object.paints.iter().enumerate() {
            let Some((mesh, piece, raised)) = *shown else {
                rows.push(None);
                continue;
            };
            let mut row = DecalRow { mesh, materials: Vec::new(), copies: Vec::new() };
            for (slot, receiver) in (0..).zip(&piece.materials) {
                self.decal(receiver, projector);
                row.materials.push(self.name(receiver, projector));
                let copy = if raised.contains(&slot) { self.raised(receiver, projector) } else { None };
                if let (0, Some((ptr, _))) = (paint, &copy) {
                    own[slot as usize] = *ptr;
                }
                row.copies.push(copy.map(|(_, name)| name));
            }
            rows.push(Some(row));
        }
        let drawn = shown.into_iter().flatten().zip(&own).map(|(slot, &copy)| if copy == 0 { slot } else { copy });
        self.made.shown.push((Arc::clone(object.meshes[0]), drawn.collect()));
        let mut properties = vec![text(PROP_DECAL_PROJECTOR, &self.projectors[projector].key)];
        properties.extend(instance_glow::object_properties(instance.instance_glow.as_deref()));
        properties.extend(table.decal_properties(&rows, &addresses));
        let meshes: Vec<Option<u64>> = object.paints.iter().map(|shown| shown.map(|(mesh, ..)| addresses[mesh])).collect();
        let hidden = if rows[0].is_none() { HIDE_VIEWPORT | HIDE_RENDER } else { 0 };
        // It stands on the object under it.
        let object = SceneObject {
            name: &name,
            shows: Shows::Mesh { ptr: addresses[0], slots: &own },
            parent: object.meshes[0].object,
            location: [0.0; 3],
            rotation: [0.0; 3],
            scale: [1.0; 3],
            turns_with: 0,
            // The object under it casts the same shadow.
            hidden_from: HIDE_SHADOW | hidden,
            index: 0,
            wire: false,
            properties,
            followers: Vec::new(),
        };
        let ptr = object.write(self.ptrs, &mut self.made.blocks);
        self.made.objects.push((ptr, instance.is_interior));
        if meshes.iter().any(|mesh| *mesh != meshes[0]) {
            self.made.in_paints.insert(ptr, meshes);
        }
        Ok(())
    }
}

impl ProjectedDecals {
    /// `paints`: the decals in each paint, first the one of the export. `sheets`: for each paint, and for each of
    /// its pieces, the slots that are raised sheets. The object then draws a copy of the material in them
    /// (`raised_sheets.rs`).
    pub(super) fn write(
        paints: &[FoundDecals], ptrs: &mut PtrAlloc, materials: &mut SceneMaterials, instances: &[LinkedMeshInstance], sheets: &[Vec<BTreeSet<u32>>],
        table: &mut PaintTable,
    ) -> Result<Self, Error> {
        table.add_decals(paints.len());
        let mut made = Self { is_complete: paints.iter().all(|decals| decals.lost.is_empty()), ..Self::default() };
        let exported = &paints[0];
        if exported.projectors.is_empty() {
            return Ok(made);
        }
        let empties: Vec<u64> = (0..exported.projectors.len()).map(|index| write_empty(paints, index, ptrs, &mut made.blocks, table)).collect();
        made.objects.extend(empties.iter().map(|&empty| (empty, true)));
        let objects = decal_objects(paints, sheets);
        let mut maker = Maker {
            ptrs, materials, projectors: &exported.projectors, empties, chains: HashMap::new(), receivers: HashMap::new(), decals: HashMap::new(), raised: HashMap::new(), made,
        };
        for object in &objects {
            maker.object(object, &instances[object.meshes[0].instance], table)?;
        }
        let Maker { mut made, decals, .. } = maker;
        let is_changed = |object: &&DecalObject| object.paints.iter().any(|paint| paint.is_none_or(|(mesh, ..)| mesh != 0));
        log::info!(
            "[blend] scene.blend has {} projectors, {} refused, with {} decal meshes on {} objects and {} materials in {} paints; {} objects have another mesh or none in some paint",
            exported.projectors.len(), exported.projectors.iter().filter(|projector| projector.decal.is_err()).count(),
            objects.iter().map(|object| object.meshes.len()).sum::<usize>(), objects.len(), decals.len(), paints.len(), objects.iter().filter(is_changed).count(),
        );
        made.reports = paints.iter().map(|decals| to_python_json(&decals.report())).collect();
        Ok(made)
    }

    /// Put `blocks` and then the materials in the file, when each glow has its emission sampling.
    pub(super) fn write_into(self, out: &mut dyn starbreaker_blend::BlendSink) -> Result<(), Error> {
        out.extend_from_slice(&self.blocks);
        drop(self.blocks);
        // Each copy is freed when it is written.
        for (ptr, (name, material)) in self.copies {
            material.write(out, &name, ptr)?;
        }
        Ok(())
    }
}

impl FoundDecals {
    /// `projector_report`: each drawn decal rests on the compatibility rule, none is proved.
    fn report(&self) -> Value {
        let count = |reasons: &mut dyn Iterator<Item = &str>| {
            let mut counts: BTreeMap<String, usize> = BTreeMap::new();
            reasons.for_each(|reason| *counts.entry(reason.to_string()).or_default() += 1);
            counts
        };
        let drawn = || self.projectors.iter().filter_map(|projector| projector.decal.as_ref().ok());
        let refused = || self.projectors.iter().filter_map(|projector| projector.decal.as_ref().err());
        // A projector counts once for each reason.
        let notes = |projector: &'_ Projector| {
            let reasons: HashSet<String> = projector.notes.iter().filter_map(|note| note["reason"].as_str()).map(str::to_string).collect();
            reasons
        };
        let notes: Vec<String> = self.projectors.iter().flat_map(notes).collect();
        json!({
            "enabled": true,
            "projectors": self.projectors.len(),
            "proved": 0,
            "compatibility_rule": drawn().count(),
            "decal_meshes": self.pieces.len(),
            "assumed": count(&mut self.projectors.iter().flat_map(|projector| projector.assumptions.iter().copied())),
            "refused": refused().count(),
            "refusals": count(&mut refused().flatten().map(String::as_str)),
            "channel_refused": drawn().filter(|decal| !decal.channel_refusals.is_empty()).count(),
            "channel_refusals": count(&mut drawn().flat_map(|decal| &decal.channel_refusals).map(String::as_str)),
            "receiver_notes": count(&mut notes.iter().map(String::as_str)),
        })
    }
}

/// Write the empty that shows the box of a projector. Gives its address. What it draws on can change with the paint.
fn write_empty(paints: &[FoundDecals], index: usize, ptrs: &mut PtrAlloc, out: &mut Vec<u8>, table: &PaintTable) -> u64 {
    let projector = &paints[0].projectors[index];
    let frame = ObjectFrame::from_matrix(DMat4::from_cols_array_2d(&projector.local.map(|column| column.map(f64::from))));
    let refusals = match &projector.decal {
        Ok(decal) => &decal.channel_refusals,
        Err(refusals) => refusals,
    };
    let receivers = |projector: &Projector| {
        let receivers = projector.receivers.iter().map(|(object, materials)| json!({"object": object, "materials": materials}));
        to_python_json(&Value::Array(receivers.collect()))
    };
    let in_paints = |text: &dyn Fn(&Projector) -> String| paints.iter().map(|decals| text(&decals.projectors[index])).collect::<Vec<_>>();
    let changing = [
        ("starbreaker_projector_receivers", in_paints(&receivers)),
        ("starbreaker_projector_receiver_notes", in_paints(&|projector| to_python_json(&json!(projector.notes)))),
    ];
    let mut properties = vec![
        text("starbreaker_projector_id", &projector.key),
        json_text("starbreaker_projector_source", &projector.source),
        json_text("starbreaker_projector_source_refusals", &json!(projector.source_refusals)),
        json_text("starbreaker_projector_refusals", &json!(refusals)),
        json_text("starbreaker_projector_assumptions", &json!(projector.assumptions)),
    ];
    properties.extend(changing.iter().map(|(name, texts)| text(name, &texts[0])));
    properties.extend(table.changing_texts(&changing));
    let empty = SceneObject {
        name: &projector.name,
        shows: if projector.has_box { Shows::Cube } else { Shows::Axes },
        parent: projector.anchor,
        location: frame.location,
        rotation: frame.rotation,
        scale: frame.scale,
        turns_with: 0,
        hidden_from: 0,
        index: 0,
        wire: false,
        properties,
        followers: Vec::new(),
    };
    empty.write(ptrs, out)
}
