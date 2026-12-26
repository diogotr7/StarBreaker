//! The datablocks of the projected decals (`projected_decals.rs`) in `scene.blend`:
//! [`FoundDecals::write`] writes the empty of each projector, the decal meshes with their objects and
//! materials, and the report of the package root.
//!
//! The file then holds what the add-on's `importer/projected_decals.py` leaves.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use glam::DMat4;
use serde_json::{json, Value};
use starbreaker_blend::projected_decals::axes;
use starbreaker_blend::{IdPropValue, Properties, PtrAlloc};
use starbreaker_nodes::{new_mesh, to_python_json, Glows, SceneObject, Shows, HIDE_SHADOW, PROP_DECAL_PROJECTOR};

use super::decal_rules::Role;
use super::instance_glow;
use super::material_source::WRITER;
use super::object_frame::ObjectFrame;
use super::projected_decals::{FoundDecals, Piece, Projector};
use super::raised_sheets::{raised_copy, raised_name};
use super::scene_materials::{Counted, SceneMaterial, SceneMaterials};
use super::LinkedMeshInstance;
use crate::error::Error;

/// The projected decals of one `scene.blend`.
#[derive(Default)]
pub(super) struct ProjectedDecals {
    /// The datablocks of the objects, meshes and materials.
    pub(super) blocks: Vec<u8>,
    /// The address of each object, and whether it is in the interior collection.
    pub(super) objects: Vec<(u64, bool)>,
    /// `starbreaker_projector_report`. `None`: the scene has no projector.
    pub(super) report: Option<String>,
    /// A copy of a glow draws in a decal mesh, and `sample_glows` did not see it.
    pub(super) has_new_glow: bool,
}

fn text(name: &str, value: &str) -> (String, IdPropValue) {
    (name.to_string(), IdPropValue::String(value.to_string()))
}

fn json_text(name: &str, value: &Value) -> (String, IdPropValue) {
    text(name, &to_python_json(value))
}

impl FoundDecals {
    /// `sheets`: for each piece the slots that are raised sheets. The object then draws a copy of the
    /// material in them (`raised_sheets.rs`).
    pub(super) fn write(
        self, ptrs: &mut PtrAlloc, materials: &mut SceneMaterials, instances: &[LinkedMeshInstance], sheets: &[BTreeSet<u32>],
    ) -> Result<ProjectedDecals, Error> {
        let mut made = ProjectedDecals::default();
        if self.projectors.is_empty() {
            return Ok(made);
        }
        let empties: Vec<u64> = self.projectors.iter().map(|projector| projector.write_empty(ptrs, &mut made.blocks)).collect();
        made.objects.extend(empties.iter().map(|&empty| (empty, true)));
        made.has_new_glow = has_glow(materials, &self.pieces);

        let mut chains: HashMap<usize, u64> = HashMap::new();
        let mut decal_materials: HashMap<(&str, usize), u64> = HashMap::new();
        // The copies for raised sheets; 0: the material draws nothing, and has none.
        let mut raised_materials: HashMap<(&str, usize), u64> = HashMap::new();
        let none = BTreeSet::new();
        for (index, piece) in self.pieces.iter().enumerate() {
            let sheets = sheets.get(index).unwrap_or(&none);
            let projector = &self.projectors[piece.projector];
            let chain = *chains.entry(piece.projector).or_insert_with(|| {
                let of = |&index: &usize| {
                    let Projector { key, name, world, decal, .. } = &self.projectors[index];
                    let material = &decal.as_ref().expect("only a decal that is drawn is in a chain").material;
                    starbreaker_nodes::Projector { key, empty: (name, empties[index]), axes: axes(world), material }
                };
                materials.library.projector_chain(ptrs, &projector.chain.iter().map(of).collect::<Vec<_>>())
            });
            let (mut slots, mut own) = (Vec::new(), Vec::new());
            for (slot, receiver) in (0..).zip(&piece.materials) {
                let known = decal_materials.get(&(&**receiver, piece.projector)).copied();
                let ptr = match known {
                    Some(ptr) => ptr,
                    None => {
                        let ptr = ptrs.alloc();
                        decal_material(ptrs, materials, receiver, chain, &projector.key).write(&mut made.blocks, &format!("{receiver} + {}", projector.name), ptr)?;
                        decal_materials.insert((receiver, piece.projector), ptr);
                        ptr
                    }
                };
                slots.push(ptr);
                own.push(match raised_materials.get(&(&**receiver, piece.projector)) {
                    _ if !sheets.contains(&slot) => 0,
                    Some(ptr) => *ptr,
                    None => {
                        let name = format!("{receiver} + {}", projector.name);
                        let source = decal_material(ptrs, materials, receiver, chain, &projector.key);
                        let ptr = match raised_copy(ptrs, &mut materials.library, &source, &name) {
                            Some(copy) => {
                                let ptr = ptrs.alloc();
                                copy.write(&mut made.blocks, &raised_name(&name), ptr)?;
                                ptr
                            }
                            None => 0,
                        };
                        raised_materials.insert((receiver, piece.projector), ptr);
                        ptr
                    }
                });
            }
            let instance = &instances[piece.instance];
            let object = piece.write(ptrs, &mut made.blocks, projector, instance, (&slots, &own))?;
            made.objects.push((object, instance.is_interior));
        }
        let report = self.report();
        log::info!(
            "[blend] scene.blend has {} projectors, {} refused, with {} decal meshes and {} materials",
            self.projectors.len(), report["refused"], self.pieces.len(), decal_materials.len(),
        );
        made.report = Some(to_python_json(&report));
        Ok(made)
    }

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

/// A slot under a decal has a glow with a texture. Its copy in the decal mesh glows too.
fn has_glow(materials: &SceneMaterials, pieces: &[Piece]) -> bool {
    let receivers: HashSet<&String> = pieces.iter().flat_map(|piece| &piece.materials).collect();
    let mut glows = Glows::new(&materials.library);
    receivers.into_iter().any(|name| glows.of(&materials.materials[name].tree).is_some_and(|textures| !textures.is_empty()))
}

/// A copy of a material with the group at `chain` in front of its lighting. The exporter's mark is not
/// on it, as on each copy of the add-on.
fn decal_material(ptrs: &mut PtrAlloc, materials: &mut SceneMaterials, receiver: &str, chain: u64, key: &str) -> SceneMaterial {
    let source = &materials.materials[receiver];
    let tree = materials.library.projected_decal_tree(ptrs, &source.tree, chain, key);
    let mut properties: Vec<_> = source.properties.values().iter().filter(|(name, _)| name != WRITER).cloned().collect();
    properties.push(text(PROP_DECAL_PROJECTOR, key));
    SceneMaterial {
        tree_ptr: ptrs.alloc(),
        tree,
        cull_back: source.cull_back,
        blended: source.blended,
        properties: Properties::new(ptrs, properties),
        cycles: Properties::default(),
        role: Role::Other,
        counted: Counted::No,
    }
}

impl Projector {
    /// Write the empty that shows the box. Gives its address.
    fn write_empty(&self, ptrs: &mut PtrAlloc, out: &mut Vec<u8>) -> u64 {
        let frame = ObjectFrame::from_matrix(DMat4::from_cols_array_2d(&self.local.map(|column| column.map(f64::from))));
        let refusals = match &self.decal {
            Ok(decal) => &decal.channel_refusals,
            Err(refusals) => refusals,
        };
        let receivers: Vec<Value> = self.receivers.iter().map(|(object, materials)| json!({"object": object, "materials": materials})).collect();
        let empty = SceneObject {
            name: &self.name,
            shows: if self.has_box { Shows::Cube } else { Shows::Axes },
            parent: self.anchor,
            location: frame.location,
            rotation: frame.rotation,
            scale: frame.scale,
            hidden_from: 0,
            wire: false,
            properties: vec![
                text("starbreaker_projector_id", &self.key),
                json_text("starbreaker_projector_source", &self.source),
                json_text("starbreaker_projector_source_refusals", &json!(self.source_refusals)),
                json_text("starbreaker_projector_refusals", &json!(refusals)),
                json_text("starbreaker_projector_assumptions", &json!(self.assumptions)),
                json_text("starbreaker_projector_receivers", &json!(receivers)),
                json_text("starbreaker_projector_receiver_notes", &json!(self.notes)),
            ],
        };
        empty.write(ptrs, out)
    }
}

impl Piece {
    /// Write the mesh and its object, which stands on the object under it. `slots`: the address of the
    /// material in each slot, and of the one that the object draws in its place, or 0. Gives the address of the object.
    fn write(
        &self, ptrs: &mut PtrAlloc, out: &mut Vec<u8>, projector: &Projector, instance: &LinkedMeshInstance, (slots, own): (&[u64], &[u64]),
    ) -> Result<u64, Error> {
        let name = format!("decal {} {}", projector.name, instance.name);
        let mesh = ptrs.alloc();
        let stored = self.source.new_like(new_mesh(), &self.cut.mesh, self.cut.face_names.clone());
        stored.write(out, ptrs, mesh, &name, &self.cut.mesh, slots, &Properties::default()).map_err(Error::Other)?;
        let mut properties = vec![text(PROP_DECAL_PROJECTOR, &projector.key)];
        properties.extend(instance_glow::object_properties(instance.instance_glow.as_deref()));
        let object = SceneObject {
            name: &name,
            shows: Shows::Mesh { ptr: mesh, slots: own },
            parent: self.object,
            location: [0.0; 3],
            rotation: [0.0; 3],
            scale: [1.0; 3],
            // The object under it casts the same shadow.
            hidden_from: HIDE_SHADOW,
            wire: false,
            properties,
        };
        Ok(object.write(ptrs, out))
    }
}
