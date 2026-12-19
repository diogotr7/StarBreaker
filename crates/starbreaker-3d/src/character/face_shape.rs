//! The data of a live face shape (the add-on's face sliders).
//!
//! The neutral face of a character is linear in its DNA matrix (one weight
//! for each (head, face part), [`super::dna_matrix`]): the head, eyes and
//! teeth move by a weighted sum of their `.dna` slot-18 moves, each joint's
//! rest translation by a weighted sum of slot-15 offsets (rotations do not
//! change, so its world offset is linear too), and each wrap-fitted part by a
//! fixed weighting of the head's move ([`super::wrap`]). [`HeadAssets::face_shape`]
//! writes these as sparse tables in one binary file ([`DATA_FILE`], little
//! endian arrays) and describes them in a JSON block (`character.face_shape`,
//! `docs/decomposed-export-contract.md`):
//!
//! - each shaped mesh (head, eyes, teeth): base positions and authored
//!   normals (before the identity), weld group of each vertex (for the normal
//!   transfer of [`super::normals`]), and its moves by control;
//! - each fitted mesh (hair, brows, lashes, beard, scalp, eye details, the
//!   face choices): base positions, the head vertex weights of each vertex
//!   and its skin on the moving joints (it follows their offsets, WOR-2671);
//! - each joint's world offset by control;
//! - the head's per-vertex face part weights (slot 22: the anchor of a part);
//! - the face parts and selectable heads ([`super::face_regions`]), the head
//!   names (slot 2) and the file's own blend values.
//!
//! A control is `head × regions + region` (the DNA matrix cell); head 0 is
//! the base head and has no moves.

use serde_json::{Map, Value, json};
use starbreaker_chf::Dna;
use starbreaker_dna::{DnaFile, NeutralMorphs};

use super::face_regions::Region;
use super::head_skin::{BindPoseSkeleton, HeadMesh};
use super::identity_context::HeadAssets;
use super::items::HeadItemMesh;
use super::wrap::HeadDeltaField;
use super::{CharacterError, apply, cdf, shared};
use starbreaker_common::NameHash;
use std::collections::HashMap;

/// The data file of a package's face shape, in its package folder.
pub const DATA_FILE: &str = "face_shape.bin";

/// What [`HeadAssets::face_shape`] writes.
pub struct FaceShape {
    /// The `character.face_shape` block of `scene.json`.
    pub block: Value,
    /// The bytes of [`DATA_FILE`].
    pub data: Vec<u8>,
}

/// What the game data says about the face parts and heads.
pub struct FaceShapeInput<'a> {
    /// `starbreaker_entity_name` of the head mesh (the package's root entity).
    pub head_entity: &'a str,
    pub regions: &'a [Region],
    pub selectable: &'a [u32],
}

/// The arrays of the data file and their table.
#[derive(Default)]
struct Arrays {
    data: Vec<u8>,
    table: Map<String, Value>,
}

impl Arrays {
    /// Append an array; `size` bytes per element. Each array starts on a
    /// 4-byte boundary.
    fn put(&mut self, name: &str, dtype: &str, shape: &[usize], size: usize, bytes: impl IntoIterator<Item = u8>) -> String {
        while self.data.len() % 4 != 0 {
            self.data.push(0);
        }
        let offset = self.data.len();
        self.data.extend(bytes);
        debug_assert_eq!(self.data.len() - offset, shape.iter().product::<usize>() * size, "{name}");
        self.table.insert(name.to_owned(), json!({"offset": offset, "dtype": dtype, "shape": shape}));
        name.to_owned()
    }

    /// Head vertex indices: `<u2` when every index fits, else `<u4`.
    fn index(&mut self, name: &str, values: &[u32]) -> String {
        if values.iter().all(|&v| v <= u16::MAX as u32) {
            self.put(name, "<u2", &[values.len()], 2, values.iter().flat_map(|&v| (v as u16).to_le_bytes()))
        } else {
            self.u32(name, &[values.len()], values.iter().copied())
        }
    }

    /// Weights in 0..=1 as `<u2` fractions of 65535.
    fn fraction(&mut self, name: &str, values: impl ExactSizeIterator<Item = f64>) -> String {
        let n = values.len();
        self.put(name, "<u2/65535", &[n], 2, values.flat_map(|w| ((w * 65535.0).round() as u16).to_le_bytes()))
    }

    fn f32(&mut self, name: &str, shape: &[usize], values: impl IntoIterator<Item = f32>) -> String {
        self.put(name, "<f4", shape, 4, values.into_iter().flat_map(f32::to_le_bytes))
    }

    fn u32(&mut self, name: &str, shape: &[usize], values: impl IntoIterator<Item = u32>) -> String {
        self.put(name, "<u4", shape, 4, values.into_iter().flat_map(u32::to_le_bytes))
    }

    /// A table by control: `<name>_ptr` (controls + 1 offsets), `<name>_index`
    /// and `<name>_delta` (xyz) of each entry. `entries`: (control, index, delta).
    fn by_control(&mut self, name: &str, controls: usize, mut entries: Vec<(usize, u32, [f32; 3])>) -> Value {
        entries.sort_by_key(|e| (e.0, e.1));
        let mut ptr = vec![0u32; controls + 1];
        for e in &entries {
            ptr[e.0 + 1] += 1;
        }
        for c in 0..controls {
            ptr[c + 1] += ptr[c];
        }
        json!({
            "ptr": self.u32(&format!("{name}_ptr"), &[controls + 1], ptr),
            "index": self.index(&format!("{name}_index"), &entries.iter().map(|e| e.1).collect::<Vec<_>>()),
            "delta": self.f32(&format!("{name}_delta"), &[entries.len(), 3], entries.iter().flat_map(|e| e.2)),
        })
    }
}

/// The weld group of each vertex, as [`super::normals`] makes them.
fn weld_ids(positions: &[[f32; 3]]) -> Vec<u32> {
    super::normals::weld_groups(positions).into_iter().map(|g| g as u32).collect()
}

/// The moves of a mesh with its own slot-18 data, by global control.
fn moves(morphs: &NeutralMorphs, regions_per_head: usize) -> Vec<(usize, u32, [f32; 3])> {
    let local = morphs.regions();
    morphs
        .pairs()
        .into_iter()
        .map(|(v, c, d)| {
            let (head, l) = (c as usize / local.len() + 1, c as usize % local.len());
            (head * regions_per_head + local[l], v, d)
        })
        .collect()
}

/// A fitted part's skin on the moving joints (`joint_index`: the index of
/// each in `joints.names`): `ptr` per vertex, `index` joints and `weight`
/// (`<u2/65535`). The part follows `Σ weight · joint offset`, as the rig
/// skins it ([`super::submesh::follow_joint_offsets`]); `null` for a part
/// with no skin weights.
fn skin_table(arrays: &mut Arrays, p: &str, mesh: &HeadMesh, skeleton: &BindPoseSkeleton, joint_index: &HashMap<&str, u32>) -> Value {
    let n = mesh.positions.len();
    if mesh.joints.len() != n || mesh.weights.len() != n {
        return Value::Null;
    }
    let mut ptr = vec![0u32];
    let (mut index, mut weight) = (Vec::new(), Vec::new());
    for vi in 0..n {
        let hi = mesh.joints_hi.get(vi).zip(mesh.weights_hi.get(vi));
        let all = mesh.joints[vi].into_iter().zip(mesh.weights[vi]).chain(hi.into_iter().flat_map(|(j, w)| j.iter().copied().zip(w.iter().copied())));
        for (j, w) in all {
            let k = skeleton.bones.get(j as usize).and_then(|b| joint_index.get(b.name.as_str()));
            if let (Some(&k), true) = (k, w != 0.0) {
                index.push(k);
                weight.push(w as f64);
            }
        }
        ptr.push(index.len() as u32);
    }
    json!({
        "ptr": arrays.u32(&format!("{p}_skin_ptr"), &[n + 1], ptr),
        "index": arrays.index(&format!("{p}_skin_index"), &index),
        "weight": arrays.fraction(&format!("{p}_skin_weight"), weight.into_iter()),
    })
}

impl HeadAssets {
    /// The face shape data of `chf`'s character with the head `items`
    /// (the parts that [`Self::rig_state`] fits to the head).
    pub(crate) fn face_shape(
        &self,
        chf: &Dna,
        items: &[HeadItemMesh],
        input: &FaceShapeInput<'_>,
    ) -> Result<FaceShape, CharacterError> {
        let dna = DnaFile::read(&self.dna_bytes)?;
        let bpp = dna.header.mesh_blends_per_pool as usize;
        let num_heads = dna.variant_records.len();
        let controls = num_heads * bpp;
        let mut arrays = Arrays::default();
        let mut meshes = Vec::new();
        let mut not_live = Vec::new();

        let shaped = |arrays: &mut Arrays, k: usize, entity: &str, mesh: &HeadMesh, morphs: &NeutralMorphs| {
            let n = mesh.positions.len();
            let p = format!("mesh{k}");
            json!({
                "entity": entity,
                "kind": "shaped",
                "vertices": n,
                "base": arrays.f32(&format!("{p}_base"), &[n, 3], mesh.positions.iter().flatten().copied()),
                // No authored normals: the importer derives them (and the baked export transfers none).
                "normals": (mesh.normals.len() == n).then(|| arrays.f32(&format!("{p}_normals"), &[n, 3], mesh.normals.iter().flatten().copied())),
                "weld": arrays.u32(&format!("{p}_weld"), &[n], weld_ids(&mesh.positions)),
                "moves": arrays.by_control(&format!("{p}_moves"), controls, moves(morphs, bpp)),
            })
        };
        let head = &self.head.mesh;
        meshes.push(shaped(&mut arrays, 0, input.head_entity, head, &dna.neutral_morphs(head.positions.len())?));
        let mut fitted: Vec<(String, &HeadMesh, &BindPoseSkeleton)> = items.iter().map(|i| (shared::stem(&i.item.geometry), &i.mesh, &i.skeleton)).collect();
        for sm in &self.submeshes {
            let entity = shared::stem(&sm.skin_path);
            if sm.deformer == cdf::DeformerKind::WdElastic {
                fitted.push((entity, &sm.mesh, &sm.skeleton));
            } else if let Some(bytes) = &sm.dna {
                let own = DnaFile::read(bytes)?;
                let k = meshes.len();
                meshes.push(shaped(&mut arrays, k, &entity, &sm.mesh, &own.neutral_morphs(sm.mesh.positions.len())?));
            } else {
                // Skinned against its own bind by the rest skeleton: follows the
                // joints, which the add-on moves only with "Apply face shape to rig".
                not_live.push(entity);
            }
        }

        // Joints first: a fitted part's skin names them.
        let joints = self.joint_moves(&dna, bpp, num_heads)?;
        let joint_names: Vec<String> = joints.0;
        let joint_index: HashMap<&str, u32> = joint_names.iter().enumerate().map(|(k, n)| (n.as_str(), k as u32)).collect();

        // Fitted parts: the weights depend on the rest shapes only.
        let zeros = vec![[0.0f32; 3]; head.positions.len()];
        let field = HeadDeltaField::new(&head.positions, &zeros);
        for (entity, mesh, skeleton) in fitted {
            let k = meshes.len();
            let p = format!("mesh{k}");
            let n = mesh.positions.len();
            let weights: Vec<Vec<(u32, f64)>> = mesh.positions.iter().map(|q| field.weights(*q)).collect();
            let mut ptr = Vec::with_capacity(n + 1);
            ptr.push(0u32);
            for w in &weights {
                ptr.push(ptr.last().unwrap() + w.len() as u32);
            }
            meshes.push(json!({
                "entity": entity,
                "kind": "fitted",
                "vertices": n,
                "base": arrays.f32(&format!("{p}_base"), &[n, 3], mesh.positions.iter().flatten().copied()),
                "fit": {
                    "ptr": arrays.u32(&format!("{p}_fit_ptr"), &[n + 1], ptr),
                    "index": arrays.index(&format!("{p}_fit_index"), &weights.iter().flatten().map(|w| w.0).collect::<Vec<_>>()),
                    "weight": arrays.fraction(&format!("{p}_fit_weight"), weights.iter().flatten().map(|w| w.1).collect::<Vec<_>>().into_iter()),
                },
                "skin": skin_table(&mut arrays, &p, mesh, skeleton, &joint_index),
            }));
        }

        let joint_block = arrays.by_control("joints", controls, joints.1);
        let region_weights = dna.region_weights_with_num_vertices(head.positions.len())?;
        let rw = arrays.f32("head_region_weights", &[head.positions.len(), bpp], region_weights);

        let regions: Vec<Value> = (0..bpp)
            .map(|i| match input.regions.get(i) {
                Some(r) => json!({
                    "name": r.name,
                    "label": r.label,
                    "visible": r.visible,
                    "symmetry": r.symmetry.as_ref().and_then(|s| input.regions.iter().position(|o| &o.name == s)).filter(|&k| k < bpp),
                }),
                None => json!({"name": "", "label": "", "visible": true, "symmetry": null}),
            })
            .collect();
        if input.regions.len() < bpp {
            log::warn!("face shape: the customizer names {} face parts, the head file has {bpp}", input.regions.len());
        }
        let mut file = vec![Vec::new(); bpp];
        for (part, slots) in &chf.face_parts {
            if let Some(list) = file.get_mut(*part as u8 as usize) {
                list.extend(slots.iter().map(|b| (b.head_id, b.value)).filter(|b| b.1 != 0).map(|(head, value)| json!([head, value])));
            }
        }
        let block = json!({
            "version": 1,
            "data": DATA_FILE,
            "arrays": arrays.table,
            "heads": dna.variant_names()?,
            "regions": regions,
            "selectable": input.selectable,
            "file": file,
            "meshes": meshes,
            "joints": {"names": joint_names, "moves": joint_block},
            "region_weights": rw,
            "not_live": not_live,
        });
        Ok(FaceShape { block, data: arrays.data })
    }

    /// Each joint's world offset by control (slot 15 through slot 21's joint
    /// weights, [`super::morphing::compute_neutral_joint_offsets`], chained
    /// down the rest skeleton, whose rotations the identity does not change).
    /// Returns the names of the bones that move and (control, bone, offset).
    #[allow(clippy::type_complexity)]
    fn joint_moves(&self, dna: &DnaFile, bpp: usize, num_heads: usize) -> Result<(Vec<String>, Vec<(usize, u32, [f32; 3])>), CharacterError> {
        let num_joints = self.rig.num_joints as usize;
        let weights = dna.joint_weights(num_joints)?;
        let slot15 = dna.variant_neutral_joints(num_joints)?;
        let mut bones = self.head.skeleton.bones.clone();
        apply::refresh_world_from_locals(&mut bones);
        let by_crc: HashMap<u32, usize> = bones.iter().enumerate().map(|(i, b)| (b.name_crc, i)).collect();
        let joint_bone: Vec<usize> = (0..num_joints)
            .map(|j| {
                let crc = self.rig.skeleton_bone_name_crcs[j];
                by_crc.get(&crc).copied().ok_or(CharacterError::JointMappingFailed { rig_joint_idx: j as u32, crc: NameHash(crc) })
            })
            .collect::<Result<_, _>>()?;
        let mut names: Vec<String> = Vec::new();
        let mut entries = Vec::new();
        for head in 1..num_heads {
            for region in 0..bpp {
                let mut local = vec![[0.0f32; 3]; bones.len()];
                for j in 0..num_joints {
                    let w = weights[j * bpp + region];
                    if w == 0.0 {
                        continue;
                    }
                    let (at, base) = ((head * num_joints + j) * 3, j * 3);
                    for a in 0..3 {
                        local[joint_bone[j]][a] += w * (slot15[at + a] - slot15[base + a]);
                    }
                }
                let mut world = vec![[0.0f32; 3]; bones.len()];
                for i in 0..bones.len() {
                    let parent = bones[i].parent.map(|p| p as usize).filter(|&p| p < i);
                    let (from, turn) = match parent {
                        Some(p) => (world[p], apply::quat_rotate(bones[p].world_rotation, local[i])),
                        None => ([0.0; 3], local[i]),
                    };
                    world[i] = [0, 1, 2].map(|a| from[a] + turn[a]);
                }
                for (i, d) in world.iter().enumerate() {
                    if *d == [0.0; 3] {
                        continue;
                    }
                    let k = match names.iter().position(|n| *n == bones[i].name) {
                        Some(k) => k,
                        None => {
                            names.push(bones[i].name.clone());
                            names.len() - 1
                        }
                    };
                    entries.push((head * bpp + region, k as u32, *d));
                }
            }
        }
        Ok((names, entries))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::character::dna_matrix;

    /// An array of the data file, decoded by its `dtype`, as f32.
    fn f32s(shape: &FaceShape, name: &str) -> Vec<f32> {
        let a = &shape.block["arrays"][name];
        let off = a["offset"].as_u64().unwrap() as usize;
        let len = a["shape"].as_array().unwrap().iter().map(|d| d.as_u64().unwrap() as usize).product::<usize>();
        let d = &shape.data[off..];
        match a["dtype"].as_str().unwrap() {
            "<f4" => d.chunks_exact(4).take(len).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect(),
            "<u4" => d.chunks_exact(4).take(len).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as f32).collect(),
            "<u2" => d.chunks_exact(2).take(len).map(|b| u16::from_le_bytes(b.try_into().unwrap()) as f32).collect(),
            "<u2/65535" => d.chunks_exact(2).take(len).map(|b| u16::from_le_bytes(b.try_into().unwrap()) as f32 / 65535.0).collect(),
            other => panic!("dtype {other}"),
        }
    }
    fn u32s(shape: &FaceShape, name: &str) -> Vec<u32> {
        f32s(shape, name).into_iter().map(|v| v as u32).collect()
    }

    /// `base + Σ coef[control] · move` for a table by control.
    fn moved(shape: &FaceShape, table: &Value, base: &[f32], coef: &[f32]) -> Vec<f32> {
        let (ptr, index, delta) = (u32s(shape, table["ptr"].as_str().unwrap()), u32s(shape, table["index"].as_str().unwrap()), f32s(shape, table["delta"].as_str().unwrap()));
        let mut out = base.to_vec();
        for (c, &cf) in coef.iter().enumerate() {
            if cf == 0.0 {
                continue;
            }
            for e in ptr[c] as usize..ptr[c + 1] as usize {
                for a in 0..3 {
                    out[index[e] as usize * 3 + a] += cf * delta[e * 3 + a];
                }
            }
        }
        out
    }

    fn worst(a: &[f32], b: impl IntoIterator<Item = [f32; 3]>) -> f32 {
        a.chunks_exact(3).zip(b).map(|(p, q)| (0..3).map(|k| (p[k] - q[k]).powi(2)).sum::<f32>().sqrt()).fold(0.0, f32::max)
    }

    /// The data file alone gives the baked rig: each shaped and fitted mesh
    /// and each rest joint, at the file's weights, within 0.1 mm. Skipped
    /// unless Data.p4k is discoverable.
    #[test]
    fn face_shape_data_rebuilds_the_baked_rig() {
        let Some(p4k) = crate::test_p4k::p4k() else { return };
        let dcb = p4k.read_file(r"Data\Game2.dcb").or_else(|_| p4k.read_file(r"Data\Game.dcb")).unwrap();
        let db = starbreaker_datacore::Database::from_bytes(&dcb).unwrap();
        let localization = crate::character::catalogue::localization(p4k);
        for name in ["masculinedefault", "femininedefault"] {
            let bytes = p4k.read_file(&format!(r"Data\Libs\CharacterCustomizer\{name}.chf")).unwrap();
            let chf = starbreaker_chf::ChfFile::from_chf(&bytes).unwrap().parse().unwrap();
            let gender = crate::character::gender_tag(chf.dna.gender_hash);
            let mut defs = crate::character::items::resolve_head_items(&db, &chf.itemport, gender);
            defs.extend(crate::character::items::head_item_variants(&defs));
            let items = crate::character::items::load_head_items(p4k, &defs);
            let assets = HeadAssets::load(p4k, chf.dna.gender_hash, chf.dna.variant_hash).unwrap();
            let regions = crate::character::face_regions::customizer_regions(&db, &localization);
            let selectable = crate::character::face_regions::selectable_heads(&db, gender);
            let shape = assets.face_shape(&chf.dna, &items, &FaceShapeInput { head_entity: name, regions: &regions, selectable: &selectable }).unwrap();
            let rig = assets.rig_state(&chf.dna, true, false, &items).unwrap();
            eprintln!("{name}: data {:.1} MB, {} regions, {} selectable heads, not live {}", shape.data.len() as f64 / 1e6, regions.len(), selectable.len(), shape.block["not_live"]);
            assert!(!selectable.is_empty(), "{name}: no selectable heads");

            // The matrix of the file's weights, as the rig builds it.
            let dna = DnaFile::read(&assets.dna_bytes).unwrap();
            let (bpp, heads) = (dna.header.mesh_blends_per_pool as usize, dna.variant_records.len());
            let w = dna_matrix::chf_weights::compute_chf_weights(&chf.dna, heads, bpp).unwrap();
            let w = dna_matrix::top_k::prune_top_k(&w, heads, bpp).unwrap();
            let coef: Vec<f32> = w.clone();
            assert_eq!(regions.len() >= bpp, true, "{name}: {} customizer regions for {bpp}", regions.len());

            let meshes = shape.block["meshes"].as_array().unwrap();
            let head_base = f32s(&shape, meshes[0]["base"].as_str().unwrap());
            let head = moved(&shape, &meshes[0]["moves"], &head_base, &coef);
            let head_move: Vec<f32> = head.iter().zip(&head_base).map(|(a, b)| a - b).collect();
            let e = worst(&head, rig.head.positions.iter().copied());
            eprintln!("  head: {:.5} mm", e * 1e3);
            assert!(e < 1e-4);
            // Joints: base rest + Σ coef · offset = the rig's rest.
            let mut base_bones = assets.head.skeleton.bones.clone();
            apply::refresh_world_from_locals(&mut base_bones);
            let names: Vec<String> = serde_json::from_value(shape.block["joints"]["names"].clone()).unwrap();
            let start: Vec<f32> = names.iter().flat_map(|n| base_bones.iter().find(|b| &b.name == n).unwrap().world_translation).collect();
            let joints_at = moved(&shape, &shape.block["joints"]["moves"], &start, &coef);
            let joint_move: Vec<f32> = joints_at.iter().zip(&start).map(|(a, b)| a - b).collect();
            let mut skinned_moves = 0usize;
            for m in &meshes[1..] {
                let entity = m["entity"].as_str().unwrap();
                let part = rig.parts.iter().find(|p| p.name == entity).unwrap_or_else(|| panic!("{name}: no part {entity}"));
                let base = f32s(&shape, m["base"].as_str().unwrap());
                let got = if m["kind"] == "shaped" {
                    moved(&shape, &m["moves"], &base, &coef)
                } else {
                    let fit = &m["fit"];
                    let (ptr, index, weight) = (u32s(&shape, fit["ptr"].as_str().unwrap()), u32s(&shape, fit["index"].as_str().unwrap()), f32s(&shape, fit["weight"].as_str().unwrap()));
                    let mut out = base.clone();
                    for v in 0..base.len() / 3 {
                        for e in ptr[v] as usize..ptr[v + 1] as usize {
                            for a in 0..3 {
                                out[v * 3 + a] += weight[e] * head_move[index[e] as usize * 3 + a];
                            }
                        }
                    }
                    // The joint identity, skinned against the part's own bind (WOR-2671).
                    let skin = &m["skin"];
                    if !skin.is_null() {
                        let (ptr, index, weight) = (u32s(&shape, skin["ptr"].as_str().unwrap()), u32s(&shape, skin["index"].as_str().unwrap()), f32s(&shape, skin["weight"].as_str().unwrap()));
                        for v in 0..base.len() / 3 {
                            for e in ptr[v] as usize..ptr[v + 1] as usize {
                                for a in 0..3 {
                                    let d = weight[e] * joint_move[index[e] as usize * 3 + a];
                                    out[v * 3 + a] += d;
                                    skinned_moves += (d.abs() > 1e-4) as usize;
                                }
                            }
                        }
                    }
                    out
                };
                let e = worst(&got, part.mesh.positions.iter().copied());
                eprintln!("  {entity} ({}): {:.5} mm", m["kind"], e * 1e3);
                assert!(e < 1e-4, "{name} {entity}: {e}");
            }

            assert!(skinned_moves > 0, "{name}: no fitted part follows the joint identity");
            let got = joints_at;
            let want = names.iter().map(|n| rig.rest.bones.iter().find(|b| &b.name == n).unwrap().world_translation);
            let e = worst(&got, want);
            eprintln!("  {} joints: {:.5} mm", names.len(), e * 1e3);
            assert!(e < 1e-4);
            // How far the rest-pose controls move the pose from the rest.
            let pose = shared::skeleton_bones(&rig.rest, &rig.posed);
            let off = pose.iter().map(|b| (0..3).map(|k| (b.world_position[k] - b.bind_world_position[k]).powi(2)).sum::<f32>().sqrt()).fold(0.0f32, f32::max);
            eprintln!("  pose off rest: {:.5} mm", off * 1e3);
        }
    }
}
