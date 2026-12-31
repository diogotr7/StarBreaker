//! GlbBuilder: centralized GLB construction state.
//!
//! GlbBuilder is used by `write_glb` for all mesh packing, texture embedding,
//! material creation, and NMC node hierarchy building. There is a single unified
//! code path for all export scenarios — single entities, assembled scenes, and interiors.
//!
//! Per-vertex accessors live in [`VertexAccessors`], the single source of
//! primitive attributes and morph targets for the flat and NMC paths. Rig data
//! (`Mesh::skin`, `Mesh::morph_targets`) is packed by `pack_rig`; skins are
//! bound per mesh node in `finalize` (`bind_skins`): joints by name, inverse
//! binds from the node hierarchy, placeholders for missing joints and an
//! anchor joint for vertices without influence.

use std::collections::{BTreeMap, HashMap};
use std::hash::Hash;

use gltf_json as json;
use json::validation::Checked;

use crate::error::Error;
use crate::nmc::NodeMeshCombo;
use crate::pipeline::tint_palette_hash;
use crate::types::{LayerGlossMap, MaterialTextures, Mesh, SubMesh, TextureTransformInfo};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct PackedTextureKey {
    byte_len: usize,
    content_hash: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct TextureRegion {
    offset: usize,
    len: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct PackedInteriorMeshKey {
    cgf_index: usize,
    palette_hash: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct MaterialIdentity {
    material_json: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum SceneMaterialModeKey {
    None,
    Colors,
    Textures,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct SceneMeshReuseKey {
    geometry_hash: u64,
    materials_hash: u64,
    textures_hash: u64,
    palette_hash: u64,
    material_mode: SceneMaterialModeKey,
    preserve_textureless_decal_primitives: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct SceneGeometryReuseKey {
    geometry_hash: u64,
    include_tangents: bool,
}

struct BuiltMaterial {
    material: json::Material,
    identity: MaterialIdentity,
}

/// Every per-vertex accessor of a packed geometry: the single source of
/// primitive attributes and morph targets, so the flat and NMC paths emit the
/// same attributes.
#[derive(Clone, Default)]
pub(crate) struct VertexAccessors {
    pub position: u32,
    pub uv0: Option<u32>,
    pub uv1: Option<u32>,
    pub normal: Option<u32>,
    pub color: Option<u32>,
    pub tangent: Option<u32>,
    /// `(JOINTS_n, WEIGHTS_n)` per influence set.
    pub skin_sets: Vec<(u32, u32)>,
    /// `(POSITION, NORMAL)` deltas per morph target.
    pub morph_targets: Vec<(u32, Option<u32>)>,
    pub morph_target_names: Vec<String>,
}

impl VertexAccessors {
    /// The attributes of one primitive. The vertex colour goes to `COLOR_0` only
    /// if it is paint, because a glTF viewer multiplies that into the base colour;
    /// else to the custom attribute `_COLOR_0`, which viewers do not draw.
    fn attributes(&self, color_is_paint: bool) -> BTreeMap<Checked<json::mesh::Semantic>, json::Index<json::Accessor>> {
        use json::mesh::Semantic;
        let mut attributes = BTreeMap::new();
        let mut put = |semantic: Semantic, accessor: Option<u32>| {
            if let Some(accessor) = accessor {
                attributes.insert(Checked::Valid(semantic), json::Index::new(accessor));
            }
        };
        put(Semantic::Positions, Some(self.position));
        put(Semantic::TexCoords(0), self.uv0);
        put(Semantic::TexCoords(1), self.uv1);
        put(Semantic::Normals, self.normal);
        let color = if color_is_paint { Semantic::Colors(0) } else { Semantic::Extras("COLOR_0".into()) };
        put(color, self.color);
        put(Semantic::Tangents, self.tangent);
        for (set, &(joints, weights)) in self.skin_sets.iter().enumerate() {
            put(Semantic::Joints(set as u32), Some(joints));
            put(Semantic::Weights(set as u32), Some(weights));
        }
        attributes
    }

    fn targets(&self) -> Option<Vec<json::mesh::MorphTarget>> {
        (!self.morph_targets.is_empty()).then(|| {
            self.morph_targets
                .iter()
                .map(|&(positions, normals)| json::mesh::MorphTarget {
                    positions: Some(json::Index::new(positions)),
                    normals: normals.map(json::Index::new),
                    tangents: None,
                })
                .collect()
        })
    }

    /// Default morph weights (all zero) for the glTF mesh.
    fn mesh_weights(&self) -> Option<Vec<f32>> {
        (!self.morph_targets.is_empty()).then(|| vec![0.0; self.morph_targets.len()])
    }

    /// `extras.targetNames` (the convention Blender's importer reads).
    fn mesh_extras(&self) -> Option<Box<serde_json::value::RawValue>> {
        if self.morph_target_names.is_empty() {
            return None;
        }
        serde_json::value::to_raw_value(&serde_json::json!({ "targetNames": self.morph_target_names })).ok()
    }
}

#[derive(Clone)]
struct PackedGeometryInfo {
    vertex: VertexAccessors,
    submesh_idx_accessors: Vec<u32>,
}

/// Holds all mutable state for building a GLB file.
pub(crate) struct GlbBuilder {
    pub bin: Vec<u8>,
    pub buffer_views: Vec<json::buffer::View>,
    pub accessors: Vec<json::Accessor>,
    pub materials_json: Vec<json::Material>,
    /// Decomposed GLBs preserve sidecar slot order, including unused gaps.
    pub preserve_material_slots: bool,
    pub images_json: Vec<json::Image>,
    pub textures_json: Vec<json::Texture>,
    pub samplers_json: Vec<json::texture::Sampler>,
    pub meshes_json: Vec<json::Mesh>,
    pub nodes_json: Vec<json::Node>,
    tex_cache: TexCache,
    /// The roughness texture of a layered paint, by its gloss texture and gloss factor.
    layer_roughness_cache: HashMap<(PackedTextureKey, u32), Option<TextureRegion>>,
    tex_json_dedup: HashMap<TextureRegion, u32>,
    mat_dedup: HashMap<MaterialIdentity, u32>,
    scene_mesh_cache: HashMap<SceneMeshReuseKey, PackedMeshInfo>,
    geometry_cache: HashMap<SceneGeometryReuseKey, PackedGeometryInfo>,
    /// Maps lowercased node/entity name → glTF node index.
    pub node_name_to_idx: HashMap<String, u32>,
    /// Skinned geometry: POSITION accessor → the skin's joint names (bound to
    /// nodes per mesh node in `finalize`).
    skinned_geometry: HashMap<u32, Vec<String>>,
    skins_json: Vec<json::Skin>,
    /// Skeleton bone node → (the node the skeleton hangs under, the bone's
    /// bind-pose world in that node's space). Skins bind to this, not to the
    /// (possibly posed) node hierarchy.
    bone_bind: HashMap<u32, (u32, glam::Mat4)>,
    /// glTF mesh index → its morph target names (for weight animation).
    pub(super) morph_names: HashMap<u32, Vec<String>>,
    pub(super) animations_json: Vec<json::Animation>,
}

/// Texture dedup cache: maps a packed texture identity to its binary-buffer region.
type TexCache = HashMap<PackedTextureKey, TextureRegion>;

/// Result of packing a single entity's mesh into the builder.
#[derive(Clone)]
pub(crate) struct PackedMeshInfo {
    /// `None` when every submesh is left out: glTF wants a primitive in each mesh.
    pub mesh_idx: Option<u32>,
    /// True only for the pack call that appended the flat mesh. Cache hits reuse
    /// an existing mesh and must not remove it when building an NMC hierarchy.
    pub newly_added_flat_mesh: bool,
    pub vertex: VertexAccessors,
    /// Per-submesh: the deduplicated glTF material index.
    pub submesh_mat_indices: Vec<u32>,
    /// Per-submesh: the index accessor for this submesh, or None if skipped (e.g. NoDraw).
    pub submesh_idx_accessors: Vec<Option<u32>>,
    /// Per-submesh: whether the vertex colour is written as `COLOR_0`.
    pub submesh_color_is_paint: Vec<bool>,
}

/// Convert a 4×4 column-major matrix to a flat [f32; 16] for glTF.
pub(crate) fn flatten_4x4(m: &[[f32; 4]; 4]) -> [f32; 16] {
    [
        m[0][0], m[0][1], m[0][2], m[0][3], m[1][0], m[1][1], m[1][2], m[1][3], m[2][0], m[2][1],
        m[2][2], m[2][3], m[3][0], m[3][1], m[3][2], m[3][3],
    ]
}

/// A game tangent as a glTF `TANGENT`, with `w` negated.
///
/// The decoders in `dequant` give `cross(N, T) * w` = the game's bitangent,
/// which points down the image. The GLB normal map is in glTF order (see
/// `load_gltf_normal_texture`, WOR-714), and glTF wants `cross(N, T) * w` to
/// point up the image, so the sign flips here. Only the GLB uses this;
/// `Mesh.tangents` keeps the game's sign.
pub(crate) fn gltf_tangent(t: &[f32; 4]) -> [f32; 4] {
    [t[0], t[1], t[2], -t[3]]
}

/// Build a glTF 4x4 column-major matrix from an item port offset (position + Euler degrees).
pub(crate) fn offset_to_gltf_matrix(
    position: [f32; 3],
    rotation_deg: [f32; 3],
) -> Option<[f32; 16]> {
    let has_pos = position[0] != 0.0 || position[1] != 0.0 || position[2] != 0.0;
    let has_rot = rotation_deg[0] != 0.0 || rotation_deg[1] != 0.0 || rotation_deg[2] != 0.0;
    if !has_pos && !has_rot {
        return None;
    }

    let rx = rotation_deg[0].to_radians();
    let ry = rotation_deg[1].to_radians();
    let rz = rotation_deg[2].to_radians();

    let rot = glam::Quat::from_euler(glam::EulerRot::XYZ, rx, ry, rz);
    let trans = glam::Vec3::from(position);
    let m = glam::Mat4::from_rotation_translation(rot, trans);
    Some(m.to_cols_array())
}

impl GlbBuilder {
    pub fn new() -> Self {
        Self {
            bin: Vec::new(),
            buffer_views: Vec::new(),
            accessors: Vec::new(),
            materials_json: Vec::new(),
            preserve_material_slots: false,
            images_json: Vec::new(),
            textures_json: Vec::new(),
            samplers_json: Vec::new(),
            meshes_json: Vec::new(),
            nodes_json: Vec::new(),
            tex_cache: HashMap::new(),
            layer_roughness_cache: HashMap::new(),
            tex_json_dedup: HashMap::new(),
            mat_dedup: HashMap::new(),
            scene_mesh_cache: HashMap::new(),
            geometry_cache: HashMap::new(),
            node_name_to_idx: HashMap::new(),
            skinned_geometry: HashMap::new(),
            skins_json: Vec::new(),
            bone_bind: HashMap::new(),
            morph_names: HashMap::new(),
            animations_json: Vec::new(),
        }
    }

    fn pack_geometry(&mut self, mesh: &Mesh, include_tangents: bool) -> PackedGeometryInfo {
        // Parity guard (docs/superpowers/plans/2026-10-14-glb-blend-parity.md): no `..` — a new Mesh field must be written
        // here or named as a gap.
        let Mesh {
            positions: _,
            indices: _,
            uvs: _,
            secondary_uvs: _,
            normals: _,
            tangents: _,
            colors: _,
            submeshes: _,   // primitives are emitted per submesh by the caller
            model_min: _,   // glTF bounds are recomputed from positions
            model_max: _,
            scaling_min: _, // dequantization only
            scaling_max: _,
            skin: _,          // JOINTS_n / WEIGHTS_n + a skin bound per node in `finalize`
            morph_targets: _, // primitive targets + extras.targetNames
        } = mesh;
        // Ensure 4-byte alignment
        while !self.bin.len().is_multiple_of(4) {
            self.bin.push(0);
        }

        // Pack positions
        let pos_offset = self.bin.len();
        for p in &mesh.positions {
            self.bin.extend_from_slice(&p[0].to_le_bytes());
            self.bin.extend_from_slice(&p[1].to_le_bytes());
            self.bin.extend_from_slice(&p[2].to_le_bytes());
        }
        let pos_len = self.bin.len() - pos_offset;

        // Pack UVs
        let uv_offset = self.bin.len();
        let mut uv_len = 0;
        if let Some(uvs) = &mesh.uvs {
            for uv in uvs {
                self.bin.extend_from_slice(&uv[0].to_le_bytes());
                self.bin.extend_from_slice(&uv[1].to_le_bytes());
            }
            uv_len = self.bin.len() - uv_offset;
        }

        // Pack second UV set
        let secondary_uv_offset = self.bin.len();
        let mut secondary_uv_len = 0;
        if let Some(uvs) = &mesh.secondary_uvs {
            for uv in uvs {
                self.bin.extend_from_slice(&uv[0].to_le_bytes());
                self.bin.extend_from_slice(&uv[1].to_le_bytes());
            }
            secondary_uv_len = self.bin.len() - secondary_uv_offset;
        }

        // Pack normals
        let normal_offset = self.bin.len();
        let mut normal_len = 0;
        if let Some(normals) = &mesh.normals {
            for n in normals {
                self.bin.extend_from_slice(&n[0].to_le_bytes());
                self.bin.extend_from_slice(&n[1].to_le_bytes());
                self.bin.extend_from_slice(&n[2].to_le_bytes());
            }
            normal_len = self.bin.len() - normal_offset;
        }

        // Pack tangents (optional)
        let tangent_offset = self.bin.len();
        let mut tangent_len = 0;
        if include_tangents {
            if let Some(tangents) = &mesh.tangents {
                for t in tangents {
                    let t = gltf_tangent(t);
                    self.bin.extend_from_slice(&t[0].to_le_bytes());
                    self.bin.extend_from_slice(&t[1].to_le_bytes());
                    self.bin.extend_from_slice(&t[2].to_le_bytes());
                    self.bin.extend_from_slice(&t[3].to_le_bytes());
                }
                tangent_len = self.bin.len() - tangent_offset;
            }
        }

        // Pack vertex colors (optional, normalized U8 RGBA)
        let color_offset = self.bin.len();
        let mut color_len = 0;
        if let Some(colors) = &mesh.colors {
            for color in colors {
                self.bin.extend_from_slice(color);
            }
            color_len = self.bin.len() - color_offset;
        }

        // Pad to 4-byte boundary before indices
        while !self.bin.len().is_multiple_of(4) {
            self.bin.push(0);
        }

        // Pack indices
        let idx_offset = self.bin.len();
        let max_index = mesh.indices.iter().copied().max().unwrap_or(0);
        let use_u16 = max_index <= u16::MAX as u32;
        if use_u16 {
            for &i in &mesh.indices {
                self.bin.extend_from_slice(&(i as u16).to_le_bytes());
            }
            while !self.bin.len().is_multiple_of(4) {
                self.bin.push(0);
            }
        } else {
            for &i in &mesh.indices {
                self.bin.extend_from_slice(&i.to_le_bytes());
            }
        }
        let idx_len = if use_u16 {
            mesh.indices.len() * 2
        } else {
            mesh.indices.len() * 4
        };
        let idx_component_type = if use_u16 {
            json::accessor::ComponentType::U16
        } else {
            json::accessor::ComponentType::U32
        };

        // Position bounds
        let mut pos_min = [f32::MAX; 3];
        let mut pos_max = [f32::MIN; 3];
        for p in &mesh.positions {
            for i in 0..3 {
                pos_min[i] = pos_min[i].min(p[i]);
                pos_max[i] = pos_max[i].max(p[i]);
            }
        }

        // Vertex accessors
        let pos_accessor_idx = super::add_vertex_accessor(
            &mut self.buffer_views,
            &mut self.accessors,
            pos_offset,
            pos_len,
            mesh.positions.len(),
            json::accessor::Type::Vec3,
            Some((&pos_min, &pos_max)),
        )
        .unwrap_or(0);

        let uv_accessor_idx = super::add_vertex_accessor(
            &mut self.buffer_views,
            &mut self.accessors,
            uv_offset,
            uv_len,
            mesh.uvs.as_ref().map_or(0, |v| v.len()),
            json::accessor::Type::Vec2,
            None,
        );
        let secondary_uv_accessor_idx = super::add_vertex_accessor(
            &mut self.buffer_views,
            &mut self.accessors,
            secondary_uv_offset,
            secondary_uv_len,
            mesh.secondary_uvs.as_ref().map_or(0, |v| v.len()),
            json::accessor::Type::Vec2,
            None,
        );
        let normal_accessor_idx = super::add_vertex_accessor(
            &mut self.buffer_views,
            &mut self.accessors,
            normal_offset,
            normal_len,
            mesh.normals.as_ref().map_or(0, |v| v.len()),
            json::accessor::Type::Vec3,
            None,
        );
        let color_accessor_idx = if color_len == 0 {
            None
        } else {
            let color_bv_idx = self.buffer_views.len() as u32;
            self.buffer_views.push(json::buffer::View {
                buffer: json::Index::new(0),
                byte_offset: Some(json::validation::USize64(color_offset as u64)),
                byte_length: json::validation::USize64(color_len as u64),
                byte_stride: None,
                target: Some(Checked::Valid(json::buffer::Target::ArrayBuffer)),
                name: None,
                extensions: None,
                extras: Default::default(),
            });
            let color_acc_idx = self.accessors.len() as u32;
            self.accessors.push(json::Accessor {
                buffer_view: Some(json::Index::new(color_bv_idx)),
                byte_offset: Some(json::validation::USize64(0)),
                count: json::validation::USize64(mesh.colors.as_ref().map_or(0, |v| v.len()) as u64),
                component_type: Checked::Valid(json::accessor::GenericComponentType(
                    json::accessor::ComponentType::U8,
                )),
                type_: Checked::Valid(json::accessor::Type::Vec4),
                min: None,
                max: None,
                name: None,
                normalized: true,
                sparse: None,
                extensions: None,
                extras: Default::default(),
            });
            Some(color_acc_idx)
        };
        let tangent_accessor_idx = super::add_vertex_accessor(
            &mut self.buffer_views,
            &mut self.accessors,
            tangent_offset,
            tangent_len,
            mesh.tangents.as_ref().map_or(0, |v| v.len()),
            json::accessor::Type::Vec4,
            None,
        );

        let (skin_sets, morph_targets) = self.pack_rig(mesh);
        if mesh.skin.is_some() {
            self.skinned_geometry.insert(
                pos_accessor_idx,
                mesh.skin.as_ref().map(|s| s.joint_names.clone()).unwrap_or_default(),
            );
        }

        // Index buffer view
        let idx_bv_idx = self.buffer_views.len() as u32;
        self.buffer_views.push(json::buffer::View {
            buffer: json::Index::new(0),
            byte_offset: Some(json::validation::USize64(idx_offset as u64)),
            byte_length: json::validation::USize64(idx_len as u64),
            byte_stride: None,
            target: Some(Checked::Valid(json::buffer::Target::ElementArrayBuffer)),
            name: None,
            extensions: None,
            extras: Default::default(),
        });

        let mut submesh_idx_accessors = Vec::with_capacity(mesh.submeshes.len());
        for sub in &mesh.submeshes {
            let idx_byte_offset = if use_u16 {
                sub.first_index as u64 * 2
            } else {
                sub.first_index as u64 * 4
            };
            let acc_idx = self.accessors.len() as u32;
            self.accessors.push(json::Accessor {
                buffer_view: Some(json::Index::new(idx_bv_idx)),
                byte_offset: Some(json::validation::USize64(idx_byte_offset)),
                count: json::validation::USize64(sub.num_indices as u64),
                component_type: Checked::Valid(json::accessor::GenericComponentType(
                    idx_component_type,
                )),
                type_: Checked::Valid(json::accessor::Type::Scalar),
                min: None,
                max: None,
                name: None,
                normalized: false,
                sparse: None,
                extensions: None,
                extras: Default::default(),
            });
            submesh_idx_accessors.push(acc_idx);
        }

        PackedGeometryInfo {
            vertex: VertexAccessors {
                position: pos_accessor_idx,
                uv0: uv_accessor_idx,
                uv1: secondary_uv_accessor_idx,
                normal: normal_accessor_idx,
                color: color_accessor_idx,
                tangent: tangent_accessor_idx,
                skin_sets,
                morph_targets,
                morph_target_names: mesh.morph_targets.iter().map(|t| t.name.clone()).collect(),
            },
            submesh_idx_accessors,
        }
    }

    /// Append bytes at a 4-byte boundary and return their offset.
    pub(super) fn push_aligned(&mut self, bytes: &[u8]) -> usize {
        while !self.bin.len().is_multiple_of(4) {
            self.bin.push(0);
        }
        let offset = self.bin.len();
        self.bin.extend_from_slice(bytes);
        offset
    }

    /// One accessor over `count` elements at `offset` in its own view.
    pub(super) fn push_accessor(
        &mut self,
        offset: usize,
        byte_length: usize,
        count: usize,
        component: json::accessor::ComponentType,
        type_: json::accessor::Type,
        target: Option<json::buffer::Target>,
        min_max: Option<([f32; 3], [f32; 3])>,
    ) -> u32 {
        let view = self.buffer_views.len() as u32;
        self.buffer_views.push(json::buffer::View {
            buffer: json::Index::new(0),
            byte_offset: Some(json::validation::USize64(offset as u64)),
            byte_length: json::validation::USize64(byte_length as u64),
            byte_stride: None,
            target: target.map(Checked::Valid),
            name: None,
            extensions: None,
            extras: Default::default(),
        });
        let accessor = self.accessors.len() as u32;
        let to_json = |v: [f32; 3]| serde_json::Value::Array(v.iter().map(|&x| serde_json::Value::from(x)).collect());
        self.accessors.push(json::Accessor {
            buffer_view: Some(json::Index::new(view)),
            byte_offset: Some(json::validation::USize64(0)),
            count: json::validation::USize64(count as u64),
            component_type: Checked::Valid(json::accessor::GenericComponentType(component)),
            type_: Checked::Valid(type_),
            min: min_max.map(|(min, _)| to_json(min)),
            max: min_max.map(|(_, max)| to_json(max)),
            name: None,
            normalized: false,
            sparse: None,
            extensions: None,
            extras: Default::default(),
        });
        accessor
    }

    /// Skin sets (`JOINTS_n` / `WEIGHTS_n`, strongest influences first; a
    /// vertex without influence binds to the anchor joint, index
    /// `joint_names.len()`) and morph-target accessors.
    fn pack_rig(&mut self, mesh: &Mesh) -> (Vec<(u32, u32)>, Vec<(u32, Option<u32>)>) {
        use json::accessor::{ComponentType, Type};
        use json::buffer::Target;
        let count = mesh.positions.len();
        let mut skin_sets = Vec::new();
        if let Some(skin) = mesh.skin.as_ref().filter(|_| count > 0) {
            let anchor = skin.joint_names.len() as u16;
            let sorted: Vec<Vec<(u16, f32)>> = skin
                .joints
                .iter()
                .zip(&skin.weights)
                .map(|(joints, weights)| {
                    let mut influences: Vec<(u16, f32)> = joints
                        .iter()
                        .zip(weights)
                        .filter(|(_, w)| **w > 0.0)
                        .map(|(&j, &w)| (j, w))
                        .collect();
                    influences.sort_by(|a, b| b.1.total_cmp(&a.1));
                    if influences.is_empty() {
                        influences.push((anchor, 1.0));
                    }
                    influences
                })
                .collect();
            let sets = sorted.iter().map(Vec::len).max().unwrap_or(1).div_ceil(4);
            for set in 0..sets {
                let slot = |v: &Vec<(u16, f32)>, k: usize| v.get(set * 4 + k).copied().unwrap_or((0, 0.0));
                let joints: Vec<u8> = sorted.iter().flat_map(|v| (0..4).flat_map(move |k| slot(v, k).0.to_le_bytes())).collect();
                let weights: Vec<u8> = sorted.iter().flat_map(|v| (0..4).flat_map(move |k| slot(v, k).1.to_le_bytes())).collect();
                let j_off = self.push_aligned(&joints);
                let j_acc = self.push_accessor(j_off, joints.len(), count, ComponentType::U16, Type::Vec4, Some(Target::ArrayBuffer), None);
                let w_off = self.push_aligned(&weights);
                let w_acc = self.push_accessor(w_off, weights.len(), count, ComponentType::F32, Type::Vec4, Some(Target::ArrayBuffer), None);
                skin_sets.push((j_acc, w_acc));
            }
        }
        let mut morph_targets = Vec::new();
        for target in mesh.morph_targets.iter().filter(|_| count > 0) {
            let mut vec3 = |data: &[[f32; 3]], bounds: bool| {
                let bytes: Vec<u8> = data.iter().flatten().flat_map(|x| x.to_le_bytes()).collect();
                let min_max = bounds.then(|| {
                    let mut min = [f32::MAX; 3];
                    let mut max = [f32::MIN; 3];
                    for d in data {
                        for axis in 0..3 {
                            min[axis] = min[axis].min(d[axis]);
                            max[axis] = max[axis].max(d[axis]);
                        }
                    }
                    (min, max)
                });
                let offset = self.push_aligned(&bytes);
                self.push_accessor(offset, bytes.len(), data.len(), ComponentType::F32, Type::Vec3, Some(Target::ArrayBuffer), min_max)
            };
            // glTF requires min/max on (morph) POSITION accessors.
            let positions = vec3(&target.position_deltas, true);
            let normals = target.normal_deltas.as_ref().map(|n| vec3(n, false));
            morph_targets.push((positions, normals));
        }
        (skin_sets, morph_targets)
    }

    /// Bind each node that renders skinned geometry to a glTF skin: joints are
    /// the skeleton nodes matched by name; a joint without a node gets an
    /// identity placeholder under the mesh node, and the anchor joint (for
    /// vertices without influence) is one too, so both keep their bind pose.
    /// Inverse binds map the mesh's bind space into each joint:
    /// `inverse(jointBindWorld) * meshNodeWorld`, where a skeleton bone's bind
    /// world is its `bind_world_*` under the skeleton's attach node (a posed
    /// skeleton then deforms the mesh).
    fn bind_skins(&mut self) {
        if self.skinned_geometry.is_empty() {
            return;
        }
        for node_idx in 0..self.nodes_json.len() {
            let Some(mesh) = self.nodes_json[node_idx].mesh else { continue };
            let position = self.meshes_json[mesh.value()]
                .primitives
                .first()
                .and_then(|p| p.attributes.get(&Checked::Valid(json::mesh::Semantic::Positions)))
                .map(|accessor| accessor.value() as u32);
            let Some(names) = position.and_then(|p| self.skinned_geometry.get(&p)).cloned() else { continue };

            let mut joints: Vec<u32> = Vec::with_capacity(names.len() + 1);
            for name in &names {
                let resolved = self
                    .node_name_to_idx
                    .get(&name.to_lowercase())
                    .copied()
                    .filter(|&j| j as usize != node_idx && !joints.contains(&j));
                let joint = match resolved {
                    Some(joint) => joint,
                    None => {
                        log::warn!("skin joint '{name}' has no node; it keeps its bind pose at the mesh node");
                        self.push_child_node(node_idx, name.clone())
                    }
                };
                joints.push(joint);
            }
            let node_name = self.nodes_json[node_idx].name.clone().unwrap_or_else(|| format!("node_{node_idx}"));
            joints.push(self.push_child_node(node_idx, format!("{node_name}_skin_anchor")));

            let mesh_world = glam::Mat4::from_cols_array(&self.compute_node_world_matrix(node_idx));
            let ibm_bytes: Vec<u8> = joints
                .iter()
                .flat_map(|&j| {
                    // A skeleton bone binds at its bind pose under its attach
                    // node; placeholders and the anchor at their node.
                    let joint_bind = match self.bone_bind.get(&j) {
                        Some(&(attach, bind)) => {
                            glam::Mat4::from_cols_array(&self.compute_node_world_matrix(attach as usize)) * bind
                        }
                        None => glam::Mat4::from_cols_array(&self.compute_node_world_matrix(j as usize)),
                    };
                    (joint_bind.inverse() * mesh_world).to_cols_array()
                })
                .flat_map(|x| x.to_le_bytes())
                .collect();
            let offset = self.push_aligned(&ibm_bytes);
            let ibm = self.push_accessor(
                offset,
                ibm_bytes.len(),
                joints.len(),
                json::accessor::ComponentType::F32,
                json::accessor::Type::Mat4,
                None,
                None,
            );
            let skin_idx = self.skins_json.len() as u32;
            self.skins_json.push(json::Skin {
                name: Some(format!("{node_name}_skin")),
                inverse_bind_matrices: Some(json::Index::new(ibm)),
                joints: joints.into_iter().map(json::Index::new).collect(),
                skeleton: None,
                extensions: None,
                extras: Default::default(),
            });
            self.nodes_json[node_idx].skin = Some(json::Index::new(skin_idx));
        }
    }

    /// A new identity node named `name` under `parent`.
    fn push_child_node(&mut self, parent: usize, name: String) -> u32 {
        let idx = self.nodes_json.len() as u32;
        self.nodes_json.push(json::Node { name: Some(name), ..Default::default() });
        self.append_child_to_node(parent as u32, idx);
        idx
    }

    /// Compute a node's world-space transform by walking up the parent chain.
    /// Uses the glTF column-major matrices stored in nodes.
    pub fn compute_node_world_matrix(&self, node_idx: usize) -> [f32; 16] {
        let nodes = &self.nodes_json;
        // Build parent map from children arrays
        let mut parent_of: Vec<Option<usize>> = vec![None; nodes.len()];
        for (i, n) in nodes.iter().enumerate() {
            if let Some(ref children) = n.children {
                for c in children {
                    let ci = c.value() as usize;
                    if ci < parent_of.len() {
                        parent_of[ci] = Some(i);
                    }
                }
            }
        }

        // Accumulate world transform by multiplying matrices up the chain
        let identity = [
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ];

        fn mat4_mul(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
            let mut r = [0.0f32; 16];
            for i in 0..4 {
                for j in 0..4 {
                    for k in 0..4 {
                        r[j * 4 + i] += a[k * 4 + i] * b[j * 4 + k];
                    }
                }
            }
            r
        }

        // Collect chain from node to root (cap at node count to break cycles)
        let mut chain = vec![node_idx];
        let mut cur = node_idx;
        while let Some(p) = parent_of[cur] {
            if chain.len() >= nodes.len() {
                log::warn!("cycle in node parent chain at node {cur}, breaking");
                break;
            }
            chain.push(p);
            cur = p;
        }

        // Multiply from root down
        let mut world = identity;
        for &idx in chain.iter().rev() {
            let local = nodes[idx].matrix.as_ref().map(|m| *m).unwrap_or(identity);
            world = mat4_mul(&world, &local);
        }

        world
    }

    /// Compute a node's world-space translation by walking up the parent chain.
    /// Uses the glTF column-major matrices stored in nodes.
    pub fn compute_node_world_translation(&self, node_idx: usize) -> [f32; 3] {
        let world = self.compute_node_world_matrix(node_idx);
        [world[12], world[13], world[14]]
    }

    /// The node of entity `owner` that `node_idx` belongs to: the nearest node of
    /// that name at or above it. `node_name_to_idx` keeps only the first of
    /// several equal items (twelve identical guns), so a name lookup cannot tell
    /// them apart. A mesh root can repeat the entity name; the entity's own node
    /// is the upper one.
    pub(crate) fn owner_node(&self, node_idx: usize, owner: &str) -> Option<usize> {
        let mut parent_of = vec![None; self.nodes_json.len()];
        for (parent, node) in self.nodes_json.iter().enumerate() {
            for child in node.children.iter().flatten() {
                parent_of[child.value()] = Some(parent);
            }
        }
        let named = |idx: &usize| {
            self.nodes_json[*idx].name.as_deref().is_some_and(|name| name.eq_ignore_ascii_case(owner))
        };
        std::iter::successors(Some(node_idx), |&idx| parent_of[idx])
            .take(self.nodes_json.len())
            .skip_while(|idx| !named(idx))
            .take_while(named)
            .last()
    }

    /// World rotation that a `noRotation` child of `owner` keeps: that of the
    /// item it is part of. The flag drops only the rotation of the port helper.
    /// Identity for a port of the root entity.
    pub(crate) fn owner_rotation(&self, node_idx: usize, owner: &str) -> glam::Quat {
        self.owner_node(node_idx, owner).map_or(glam::Quat::IDENTITY, |idx| {
            glam::Quat::from_mat4(&glam::Mat4::from_cols_array(&self.compute_node_world_matrix(idx)))
        })
    }

    /// Append `child_idx` as a child of `parent_idx` in the node list.
    pub fn append_child_to_node(&mut self, parent_idx: u32, child_idx: u32) {
        if parent_idx == child_idx {
            log::warn!("skipping self-referencing node attachment at index {parent_idx}");
            return;
        }
        if let Some(node) = self.nodes_json.get_mut(parent_idx as usize) {
            if let Some(ref mut children_arr) = node.children {
                children_arr.push(json::Index::new(child_idx));
            } else {
                node.children = Some(vec![json::Index::new(child_idx)]);
            }
        }
    }

    /// Attach skeleton bone nodes to the first scene root, registering them in the name map.
    ///
    /// Bones whose names are already registered (e.g. by a previously-emitted NMC
    /// node) are skipped entirely — emitting a second flat node with the bone's
    /// world-space matrix would create a duplicate sibling at the scene root,
    /// shadow-attached to entity wrappers via the name lookup, and cause
    /// hardpoint child entities to inherit identity rotation instead of the
    /// NMC's local rotation. NMC nodes always take priority.
    pub fn attach_skeleton_bones(
        &mut self,
        bones: &[crate::skeleton::Bone],
        scene_nodes: &[json::Index<json::Node>],
    ) {
        let Some(attach) = scene_nodes.first().map(|n| n.value() as u32) else {
            return;
        };
        let quat = |q: [f32; 4]| glam::Quat::from_xyzw(q[1], q[2], q[3], q[0]); // stored [w, x, y, z]
        let matrix = |q: [f32; 4], t: [f32; 3]| glam::Mat4::from_rotation_translation(quat(q), glam::Vec3::from(t));
        let gltf_matrix = |m: glam::Mat4| {
            let cols = m.to_cols_array();
            let rows: [[f32; 4]; 3] = [
                [cols[0], cols[4], cols[8], cols[12]],
                [cols[1], cols[5], cols[9], cols[13]],
                [cols[2], cols[6], cols[10], cols[14]],
            ];
            if super::is_identity_or_zero(&rows) { None } else { Some(super::mat3x4_to_gltf(&rows)) }
        };

        // Bone index → the node we created for it (bones already registered by
        // name, e.g. as NMC nodes, are skipped and get none).
        let mut created: Vec<Option<u32>> = vec![None; bones.len()];
        for (index, bone) in bones.iter().enumerate() {
            if bone.name.is_empty() {
                continue;
            }
            let lower_name = bone.name.to_lowercase();
            // Skip bones whose names are already registered (e.g. by an NMC
            // node). Otherwise we would emit a duplicate node that shadows the
            // NMC node when child entities resolve their ``parent_node_name``
            // via ``node_name_to_idx``.
            if self.node_name_to_idx.contains_key(&lower_name) {
                continue;
            }
            let node_idx = self.nodes_json.len() as u32;
            self.nodes_json.push(json::Node { name: Some(bone.name.clone()), ..Default::default() });
            self.node_name_to_idx.insert(lower_name, node_idx);
            self.bone_bind.insert(node_idx, (attach, matrix(bone.bind_world_rotation, bone.bind_world_position)));
            created[index] = Some(node_idx);
        }
        // Joint hierarchy: a bone whose parent bone we created hangs under it
        // with its local (possibly posed) transform; any other bone hangs
        // under the attach node with its world transform.
        for (index, bone) in bones.iter().enumerate() {
            let Some(node_idx) = created[index] else { continue };
            let parent_node = bone
                .parent_index
                .and_then(|p| created.get(p as usize).copied().flatten())
                .filter(|&p| p != node_idx);
            let (parent, local) = match parent_node {
                Some(parent) => (parent, matrix(bone.local_rotation, bone.local_position)),
                None => (attach, matrix(bone.world_rotation, bone.world_position)),
            };
            self.nodes_json[node_idx as usize].matrix = gltf_matrix(local);
            self.append_child_to_node(parent, node_idx);
        }
    }

    /// Attach a single child entity (with optional mesh + NMC) into the scene graph.
    pub fn attach_child_entity(
        &mut self,
        mut child: crate::types::EntityPayload,
        scene_nodes: &[json::Index<json::Node>],
        material_mode: crate::pipeline::MaterialMode,
        fallback_palette: Option<&crate::mtl::TintPalette>,
        load_textures: &mut dyn FnMut(
            Option<&crate::mtl::MtlFile>,
            Option<&crate::mtl::TintPalette>,
        ) -> Option<crate::types::MaterialTextures>,
        resolved_local_matrix: Option<[f32; 16]>,
    ) -> u32 {
        if child.offset_position != [0.0; 3] || child.offset_rotation != [0.0; 3] {
            log::info!(
                "  glb '{}': parent_node='{}' offset pos=[{:.2},{:.2},{:.2}] rot=[{:.1},{:.1},{:.1}]",
                child.entity_name,
                child.parent_node_name,
                child.offset_position[0],
                child.offset_position[1],
                child.offset_position[2],
                child.offset_rotation[0],
                child.offset_rotation[1],
                child.offset_rotation[2],
            );
        }
        let has_mesh = !child.mesh.positions.is_empty();

        // Pack mesh data (skip for NMC-only entities with no geometry).
        let child_packed = if has_mesh {
            let resolved_palette = child.palette.as_ref().or(fallback_palette);
            let loaded_textures = if child.textures.is_some() {
                None
            } else {
                load_textures(child.materials.as_ref(), resolved_palette)
            };
            let packed = self.pack_mesh(
                &child.mesh,
                child.materials.as_ref(),
                child.textures.as_ref().or(loaded_textures.as_ref()),
                resolved_palette,
                Some(&child.entity_name),
                material_mode,
                false,
            );
            child.textures = None;
            child.mesh.positions = Vec::new();
            child.mesh.uvs = None;
            child.mesh.secondary_uvs = None;
            child.mesh.normals = None;
            child.mesh.tangents = None;
            child.mesh.colors = None;
            child.mesh.indices = Vec::new();
            Some(packed)
        } else {
            None
        };

        // Build child node(s): if the child has NMC, create its full sub-hierarchy.
        // Otherwise, a single flat node with the mesh.
        let child_root_idx = if let Some(ref child_nmc) = child.nmc {
            if !child_nmc.nodes.is_empty() {
                let child_node_base = self.nodes_json.len() as u32;
                let child_root_nodes = self.build_nmc_hierarchy(
                    child_packed.as_ref().unwrap_or(&PackedMeshInfo {
                        mesh_idx: None,
                        newly_added_flat_mesh: false,
                        vertex: VertexAccessors::default(),
                        submesh_mat_indices: Vec::new(),
                        submesh_idx_accessors: Vec::new(),
                        submesh_color_is_paint: Vec::new(),
                    }),
                    child_nmc,
                    &child.mesh.submeshes,
                    has_mesh,
                );

                // Log NMC node debug info
                for (_i, nmc_node) in child_nmc.nodes.iter().enumerate() {
                    log::debug!(
                        "  NMC node '{}' (entity '{}') type={} b2w=[{:.3},{:.3},{:.3},{:.3}][{:.3},{:.3},{:.3},{:.3}][{:.3},{:.3},{:.3},{:.3}]",
                        nmc_node.name,
                        child.entity_name,
                        nmc_node.geometry_type,
                        nmc_node.bone_to_world[0][0],
                        nmc_node.bone_to_world[0][1],
                        nmc_node.bone_to_world[0][2],
                        nmc_node.bone_to_world[0][3],
                        nmc_node.bone_to_world[1][0],
                        nmc_node.bone_to_world[1][1],
                        nmc_node.bone_to_world[1][2],
                        nmc_node.bone_to_world[1][3],
                        nmc_node.bone_to_world[2][0],
                        nmc_node.bone_to_world[2][1],
                        nmc_node.bone_to_world[2][2],
                        nmc_node.bone_to_world[2][3],
                    );
                }

                let mut bone_node_indices: Vec<json::Index<json::Node>> = Vec::new();
                if !super::hierarchy_covers_bones(Some(child_nmc), &child.bones) {
                    // Create bone attachment nodes for this entity's skeleton.
                    for bone in &child.bones {
                        if bone.name.is_empty() {
                            continue;
                        }
                        let lower = bone.name.to_lowercase();
                        if self.node_name_to_idx.contains_key(&lower) {
                            continue; // NMC node already registered this name
                        }
                        let bone_idx = self.nodes_json.len() as u32;
                        let [qw, qx, qy, qz] = bone.world_rotation;
                        let rot = glam::Quat::from_xyzw(qx, qy, qz, qw);
                        let trans = glam::Vec3::from(bone.world_position);
                        let m = glam::Mat4::from_rotation_translation(rot, trans);
                        self.nodes_json.push(json::Node {
                            name: Some(bone.name.clone()),
                            matrix: Some(m.to_cols_array()),
                            ..Default::default()
                        });
                        self.node_name_to_idx.insert(lower, bone_idx);
                        bone_node_indices.push(json::Index::new(bone_idx));
                    }
                }

                // Create a wrapper node for the child entity containing its NMC root nodes + bone nodes
                let wrapper_idx = self.nodes_json.len() as u32;
                // Only register if the name isn't already taken (e.g., by a parent NMC node
                // with the same name — vehicle XML wheel parts use bone names as entity names).
                let lower_name = child.entity_name.to_lowercase();
                if !self.node_name_to_idx.contains_key(&lower_name) {
                    self.node_name_to_idx.insert(lower_name, wrapper_idx);
                }
                let mut wrapper_children: Vec<json::Index<json::Node>> = child_root_nodes
                    .iter()
                    .map(|&i| json::Index::new(child_node_base + i))
                    .collect();
                wrapper_children.extend(bone_node_indices);
                let offset_matrix = resolved_local_matrix.or(offset_to_gltf_matrix(
                    child.offset_position,
                    child.offset_rotation,
                ));
                self.nodes_json.push(json::Node {
                    name: Some(child.entity_name.clone()),
                    children: if wrapper_children.is_empty() {
                        None
                    } else {
                        Some(wrapper_children)
                    },
                    ..Default::default()
                });
                if let Some(m) = offset_matrix {
                    self.nodes_json[wrapper_idx as usize].matrix = Some(m);
                }
                wrapper_idx
            } else {
                // Empty NMC — use flat mesh
                let idx = self.nodes_json.len() as u32;
                let lower_name = child.entity_name.to_lowercase();
                if !self.node_name_to_idx.contains_key(&lower_name) {
                    self.node_name_to_idx.insert(lower_name, idx);
                }
                let offset_matrix = resolved_local_matrix.or(offset_to_gltf_matrix(
                    child.offset_position,
                    child.offset_rotation,
                ));
                self.nodes_json.push(json::Node {
                    name: Some(child.entity_name.clone()),
                    mesh: child_packed
                        .as_ref()
                        .and_then(|cp| cp.mesh_idx)
                        .map(json::Index::new),
                    matrix: offset_matrix,
                    ..Default::default()
                });
                idx
            }
        } else {
            // No NMC — single flat node
            let idx = self.nodes_json.len() as u32;
            let lower_name = child.entity_name.to_lowercase();
            if !self.node_name_to_idx.contains_key(&lower_name) {
                self.node_name_to_idx.insert(lower_name, idx);
            }
            let offset_matrix = resolved_local_matrix.or(offset_to_gltf_matrix(
                child.offset_position,
                child.offset_rotation,
            ));
            self.nodes_json.push(json::Node {
                name: Some(child.entity_name.clone()),
                mesh: child_packed
                    .as_ref()
                    .and_then(|cp| cp.mesh_idx)
                    .map(json::Index::new),
                matrix: offset_matrix,
                ..Default::default()
            });
            idx
        };

        let child_node_idx = child_root_idx;

        // Find parent NMC node and attach. Fall back to parent entity node, then root.
        let parent_idx = self
            .node_name_to_idx
            .get(&child.parent_node_name.to_lowercase())
            .copied()
            .or_else(|| {
                self.node_name_to_idx
                    .get(&child.parent_entity_name.to_lowercase())
                    .copied()
            });

        if parent_idx.is_none() {
            log::warn!(
                "no node for '{}' (parent '{}'), attaching to root",
                child.parent_node_name,
                child.parent_entity_name
            );
        }

        let target_idx = parent_idx
            .or_else(|| scene_nodes.first().map(|n| n.value() as u32))
            .unwrap_or(0);

        if child.no_rotation && resolved_local_matrix.is_none() {
            // noRotation: attach to scene root at the parent position with the owner
            // item's rotation (not the port helper's), then apply the item port offset
            // on top (which may include its own rotation).
            // An offset authored in the parent entity's frame starts from that
            // entity's node instead of the port helper, which it already includes.
            let frame_idx = if child.offset_in_owner_frame {
                self.owner_node(target_idx as usize, &child.parent_entity_name)
                    .map(|idx| idx as u32)
                    .or_else(|| self.node_name_to_idx.get(&child.parent_entity_name.to_lowercase()).copied())
                    .or_else(|| scene_nodes.first().map(|n| n.value() as u32))
                    .unwrap_or(0)
            } else {
                target_idx
            };
            let world_translation = self.compute_node_world_translation(frame_idx as usize);
            let parent_trans = glam::Mat4::from_rotation_translation(
                self.owner_rotation(target_idx as usize, &child.parent_entity_name),
                world_translation.into(),
            );
            let final_matrix = if let Some(offset_m) =
                offset_to_gltf_matrix(child.offset_position, child.offset_rotation)
            {
                let offset_mat = glam::Mat4::from_cols_array(&offset_m);
                parent_trans * offset_mat
            } else {
                parent_trans
            };
            let child_node = &mut self.nodes_json[child_node_idx as usize];
            child_node.matrix = Some(final_matrix.to_cols_array());
            // Attach to the first scene root node instead of the parent.
            let root_idx = scene_nodes.first().map(|n| n.value() as u32).unwrap_or(0);
            self.append_child_to_node(root_idx, child_node_idx);
        } else {
            self.append_child_to_node(target_idx, child_node_idx);
        }

        child_node_idx
    }

    /// Pack and attach interior CGF meshes as instanced nodes.
    /// Returns the scene nodes created for each interior container, plus all lights.
    pub fn attach_interiors(
        &mut self,
        interiors: &crate::pipeline::LoadedInteriors,
        material_mode: crate::pipeline::MaterialMode,
        fallback_palette: Option<&crate::mtl::TintPalette>,
        load_textures: &mut dyn FnMut(
            Option<&crate::mtl::MtlFile>,
            Option<&crate::mtl::TintPalette>,
        ) -> Option<crate::types::MaterialTextures>,
        load_interior_mesh: &mut dyn FnMut(
            &crate::pipeline::InteriorCgfEntry,
        ) -> Option<(
            crate::types::Mesh,
            Option<crate::mtl::MtlFile>,
            Option<NodeMeshCombo>,
        )>,
    ) -> (Vec<json::Index<json::Node>>, Vec<crate::types::LightInfo>) {
        // Cache loaded meshes by CGF index (mesh data + materials from P4k).
        // Mesh loading is expensive; packing with different palettes is cheap.
        let mut mesh_cache: Vec<Option<(crate::types::Mesh, Option<crate::mtl::MtlFile>)>> =
            vec![None; interiors.unique_cgfs.len()];

        // Cache packed glTF mesh indices by (cgf_index, palette_key).
        // Same CGF + same palette = reuse. Different palette = separate mesh.
        // `None`: the CGF did not load, or has nothing to draw.
        let mut packed_cache: HashMap<PackedInteriorMeshKey, Option<u32>> = HashMap::new();

        let mut all_lights: Vec<crate::types::LightInfo> = Vec::new();
        let mut container_scene_nodes: Vec<json::Index<json::Node>> = Vec::new();

        for container in &interiors.containers {
            let palette = container.palette.as_ref().or(fallback_palette);

            let container_node_idx = self.nodes_json.len() as u32;
            self.nodes_json.push(json::Node {
                name: Some(format!("interior_{}", container.name)),
                matrix: Some(flatten_4x4(&container.container_transform)),
                ..Default::default()
            });

            let mut container_children = Vec::new();

            for placement in &container.placements {
                let mesh_array_idx = placement.mesh_index;
                let transform = &placement.transform;
                let placement_palette = placement.palette.as_ref();
                // Per-placement palette override (loadout-attached gadgets)
                // takes precedence over the container's palette; fall back to
                // the container palette otherwise.
                let effective_palette = placement_palette.or(palette);
                let palette_key = tint_palette_hash(effective_palette);
                // Get or pack the mesh for this (cgf, palette) pair.
                let cache_key = PackedInteriorMeshKey {
                    cgf_index: mesh_array_idx,
                    palette_hash: palette_key,
                };
                let gltf_mesh_idx = if let Some(&idx) = packed_cache.get(&cache_key) {
                    idx
                } else {
                    // Load mesh data (cached by CGF index).
                    if mesh_cache[mesh_array_idx].is_none() {
                        mesh_cache[mesh_array_idx] =
                            load_interior_mesh(&interiors.unique_cgfs[mesh_array_idx])
                                .map(|(mesh, mtl, _nmc)| (mesh, mtl));
                    }
                    let Some((ref mesh, ref mtl)) = mesh_cache[mesh_array_idx] else {
                        packed_cache.insert(cache_key, None);
                        continue;
                    };
                    let textures = load_textures(mtl.as_ref(), effective_palette);
                    let packed = self.pack_mesh(
                        mesh,
                        mtl.as_ref(),
                        textures.as_ref(),
                        effective_palette,
                        Some(&interiors.unique_cgfs[mesh_array_idx].name),
                        material_mode,
                        false,
                    );
                    packed_cache.insert(cache_key, packed.mesh_idx);
                    packed.mesh_idx
                };

                let Some(gltf_mesh_idx) = gltf_mesh_idx else {
                    continue;
                };
                let node_idx = self.nodes_json.len() as u32;
                self.nodes_json.push(json::Node {
                    mesh: Some(json::Index::new(gltf_mesh_idx)),
                    matrix: Some(flatten_4x4(transform)),
                    ..Default::default()
                });
                container_children.push(json::Index::new(node_idx));
            }

            // Add light nodes
            for light in &container.lights {
                let light_idx = all_lights.len();
                all_lights.push(light.clone());

                let node_idx = self.nodes_json.len() as u32;
                let pos = light.position;
                let rot = light.rotation;
                self.nodes_json.push(json::Node {
                    name: Some(light.name.clone()),
                    translation: Some([pos[0] as f32, pos[1] as f32, pos[2] as f32]),
                    rotation: Some(json::scene::UnitQuaternion([
                        rot[1] as f32,
                        rot[2] as f32,
                        rot[3] as f32,
                        rot[0] as f32,
                    ])),
                    extensions: Some(json::extensions::scene::Node {
                        khr_lights_punctual: Some(
                            json::extensions::scene::khr_lights_punctual::KhrLightsPunctual {
                                light: json::Index::new(light_idx as u32),
                            },
                        ),
                        others: Default::default(),
                    }),
                    ..Default::default()
                });
                container_children.push(json::Index::new(node_idx));
            }

            if !container_children.is_empty() {
                self.nodes_json[container_node_idx as usize].children = Some(container_children);
            }
            match self.interior_container_parent(container) {
                Some(parent_idx) => self.append_child_to_node(parent_idx, container_node_idx),
                None => container_scene_nodes.push(json::Index::new(container_node_idx)),
            }
        }

        (container_scene_nodes, all_lights)
    }

    /// Node an interior container hangs under: the helper it is authored on
    /// (`parent_node_name`, matched like the NMC helper lookup that produced its
    /// helper-relative transform), else its owning entity's node. `None` leaves
    /// the container a scene root: it has no parent, or none of them has a node.
    fn interior_container_parent(
        &self,
        container: &crate::pipeline::InteriorContainerData,
    ) -> Option<u32> {
        let helper = container.parent_node_name.as_deref().filter(|name| !name.is_empty());
        let owner = container.parent_entity_name.as_deref().filter(|name| !name.is_empty());
        let parent = helper
            .and_then(|helper| {
                self.node_name_to_idx.get(&helper.to_lowercase()).copied().or_else(|| {
                    self.nodes_json.iter().position(|node| {
                        node.name
                            .as_deref()
                            .is_some_and(|name| crate::pipeline::helper_node_name_matches(name, helper))
                    })
                    .map(|idx| idx as u32)
                })
            })
            .or_else(|| owner.and_then(|owner| self.node_name_to_idx.get(&owner.to_lowercase()).copied()));
        if parent.is_none() && (helper.is_some() || owner.is_some()) {
            log::warn!(
                "no node for interior container '{}' (helper {:?}, owner {:?}), attaching to root",
                container.name,
                helper,
                owner
            );
        }
        parent
    }

    /// Pack a mesh's vertex data, textures, and materials into the builder.
    /// Returns a PackedMeshInfo with accessor/material indices for building primitives.
    pub fn pack_mesh(
        &mut self,
        mesh: &Mesh,
        materials: Option<&crate::mtl::MtlFile>,
        textures: Option<&MaterialTextures>,
        palette: Option<&crate::mtl::TintPalette>,
        mesh_name: Option<&str>,
        material_mode: crate::pipeline::MaterialMode,
        preserve_textureless_decal_primitives: bool,
    ) -> PackedMeshInfo {
        let include_tangents = material_mode.include_tangents();
        let experimental_textures = material_mode.experimental();
        let reuse_key = build_scene_mesh_reuse_key(
            mesh,
            materials,
            textures,
            palette,
            material_mode,
            preserve_textureless_decal_primitives,
        );
        if let Some(packed) = self.scene_mesh_cache.get(&reuse_key) {
            return packed.clone();
        }
        let geometry_key = SceneGeometryReuseKey {
            geometry_hash: hash_mesh_for_reuse(mesh, include_tangents),
            include_tangents,
        };
        let geometry = if let Some(cached) = self.geometry_cache.get(&geometry_key) {
            cached.clone()
        } else {
            let packed = self.pack_geometry(mesh, include_tangents);
            self.geometry_cache.insert(geometry_key, packed.clone());
            packed
        };

        // Embed textures with content-based dedup.
        let mut texture_regions: Vec<Option<TextureRegion>> = Vec::new();
        let mut normal_regions: Vec<Option<TextureRegion>> = Vec::new();
        let mut roughness_regions: Vec<Option<TextureRegion>> = Vec::new();
        let mut emissive_regions: Vec<Option<TextureRegion>> = Vec::new();
        let mut occlusion_regions: Vec<Option<TextureRegion>> = Vec::new();
        if let Some(tex) = textures {
            for png_opt in &tex.diffuse {
                texture_regions.push(pack_texture_deduped(
                    png_opt.as_deref(),
                    &mut self.bin,
                    &mut self.tex_cache,
                ));
            }
            for png_opt in &tex.normal {
                normal_regions.push(pack_texture_deduped(
                    png_opt.as_deref(),
                    &mut self.bin,
                    &mut self.tex_cache,
                ));
            }
            for (i, png_opt) in tex.roughness.iter().enumerate() {
                let layer = materials.and_then(|m| m.materials.get(i)?.layers.first());
                let layer_gloss = tex.layer_gloss.get(i).and_then(Option::as_ref);
                roughness_regions.push(match layer.zip(layer_gloss) {
                    Some((layer, gloss)) => match &gloss.map {
                        LayerGlossMap::Picture(picture) => {
                            self.pack_layer_roughness(layer, picture, gloss.large_map, palette)
                        }
                        LayerGlossMap::Mean(_) => None,
                    },
                    None => pack_texture_deduped(png_opt.as_deref(), &mut self.bin, &mut self.tex_cache),
                });
            }
            for png_opt in &tex.emissive {
                emissive_regions.push(pack_texture_deduped(
                    png_opt.as_deref(),
                    &mut self.bin,
                    &mut self.tex_cache,
                ));
            }
            for png_opt in &tex.occlusion {
                occlusion_regions.push(pack_texture_deduped(
                    png_opt.as_deref(),
                    &mut self.bin,
                    &mut self.tex_cache,
                ));
            }
        }

        // Texture → glTF mappings
        let has_any_texture = texture_regions
            .iter()
            .chain(normal_regions.iter())
            .chain(roughness_regions.iter())
            .chain(emissive_regions.iter())
            .chain(occlusion_regions.iter())
            .any(|r| r.is_some());
        if has_any_texture && self.samplers_json.is_empty() {
            self.samplers_json.push(json::texture::Sampler {
                mag_filter: Some(Checked::Valid(json::texture::MagFilter::Linear)),
                min_filter: Some(Checked::Valid(json::texture::MinFilter::Linear)),
                wrap_s: Checked::Valid(json::texture::WrappingMode::Repeat),
                wrap_t: Checked::Valid(json::texture::WrappingMode::Repeat),
                name: None,
                extensions: None,
                extras: Default::default(),
            });
        }

        let submaterial_texture_idx = regions_to_gltf_textures_deduped(
            &texture_regions,
            &mut self.buffer_views,
            &mut self.images_json,
            &mut self.textures_json,
            &mut self.tex_json_dedup,
        );
        let submaterial_normal_idx = regions_to_gltf_textures_deduped(
            &normal_regions,
            &mut self.buffer_views,
            &mut self.images_json,
            &mut self.textures_json,
            &mut self.tex_json_dedup,
        );
        let submaterial_roughness_idx = regions_to_gltf_textures_deduped(
            &roughness_regions,
            &mut self.buffer_views,
            &mut self.images_json,
            &mut self.textures_json,
            &mut self.tex_json_dedup,
        );
        let submaterial_emissive_idx = regions_to_gltf_textures_deduped(
            &emissive_regions,
            &mut self.buffer_views,
            &mut self.images_json,
            &mut self.textures_json,
            &mut self.tex_json_dedup,
        );
        let submaterial_occlusion_idx = regions_to_gltf_textures_deduped(
            &occlusion_regions,
            &mut self.buffer_views,
            &mut self.images_json,
            &mut self.textures_json,
            &mut self.tex_json_dedup,
        );

        // Build materials with dedup
        let submesh_mat_indices = build_materials(
            self.preserve_material_slots,
            &mesh.submeshes,
            materials,
            palette,
            textures,
            &submaterial_texture_idx,
            &submaterial_normal_idx,
            &submaterial_roughness_idx,
            &submaterial_emissive_idx,
            &submaterial_occlusion_idx,
            &mut self.materials_json,
            &mut self.mat_dedup,
            experimental_textures,
            preserve_textureless_decal_primitives,
        );

        // Build mesh primitives (skip NoDraw and textureless decal submeshes unless preserved)
        let mut primitives = Vec::new();
        let mut submesh_idx_accessors: Vec<Option<u32>> = Vec::with_capacity(mesh.submeshes.len());
        let submesh_color_is_paint: Vec<bool> = mesh
            .submeshes
            .iter()
            .map(|sub| {
                // A decomposed mesh keeps `COLOR_0` (its file format): its materials are in the sidecar.
                self.preserve_material_slots
                    || materials
                        .and_then(|m| m.materials.get(sub.material_id as usize))
                        .is_some_and(super::vertex_color::is_paint)
            })
            .collect();
        for (i, sub) in mesh.submeshes.iter().enumerate() {
            let mtl_sub = materials.and_then(|m| m.materials.get(sub.material_id as usize));
            if mtl_sub.is_some_and(|m| m.should_hide()) {
                submesh_idx_accessors.push(None);
                continue;
            }
            // Decals without a base color texture are just solid rectangles covering the hull.
            // Their alpha cutout comes entirely from the texture — skip when textures are off.
            if !preserve_textureless_decal_primitives && mtl_sub.is_some_and(|m| m.is_decal()) {
                let has_tex = submaterial_texture_idx
                    .get(sub.material_id as usize)
                    .is_some_and(|t| t.is_some());
                if !has_tex {
                    submesh_idx_accessors.push(None);
                    continue;
                }
            }
            let acc_idx = geometry.submesh_idx_accessors[i];
            submesh_idx_accessors.push(Some(acc_idx));

            let attributes = geometry.vertex.attributes(submesh_color_is_paint[i]);

            primitives.push(json::mesh::Primitive {
                attributes,
                indices: Some(json::Index::new(acc_idx)),
                material: Some(json::Index::new(submesh_mat_indices[i])),
                mode: Checked::Valid(json::mesh::Mode::Triangles),
                targets: geometry.vertex.targets(),
                extensions: None,
                extras: Default::default(),
            });
        }

        let mesh_idx = (!primitives.is_empty()).then(|| {
            let mesh_idx = self.meshes_json.len() as u32;
            if !geometry.vertex.morph_target_names.is_empty() {
                self.morph_names.insert(mesh_idx, geometry.vertex.morph_target_names.clone());
            }
            self.meshes_json.push(json::Mesh {
                primitives,
                weights: geometry.vertex.mesh_weights(),
                name: mesh_name.map(String::from),
                extensions: None,
                extras: geometry.vertex.mesh_extras(),
            });
            mesh_idx
        });

        let packed = PackedMeshInfo {
            mesh_idx,
            newly_added_flat_mesh: false,
            vertex: geometry.vertex.clone(),
            submesh_mat_indices,
            submesh_idx_accessors,
            submesh_color_is_paint,
        };

        self.scene_mesh_cache.insert(reuse_key, packed.clone());
        PackedMeshInfo {
            newly_added_flat_mesh: mesh_idx.is_some(),
            ..packed
        }
    }

    /// Build an NMC node hierarchy from a packed mesh.
    /// Removes a newly packed flat mesh, creates per-NMC-node meshes and glTF nodes.
    /// Returns the root node indices for this entity.
    /// Registers node names in `node_name_to_idx`.
    pub fn build_nmc_hierarchy(
        &mut self,
        packed: &PackedMeshInfo,
        nmc: &NodeMeshCombo,
        submeshes: &[crate::types::SubMesh],
        has_mesh: bool,
    ) -> Vec<u32> {
        // A cache hit did not append a flat mesh. Its existing index may be in
        // use by an earlier node, so only remove the mesh from this pack call.
        if let Some(flat_mesh_idx) = packed.mesh_idx.filter(|_| has_mesh && packed.newly_added_flat_mesh) {
            assert_eq!(flat_mesh_idx as usize + 1, self.meshes_json.len());
            self.meshes_json.pop();
            self.morph_names.remove(&flat_mesh_idx);
            // The cached mesh index is no longer valid after the pop. Geometry
            // and material dedup caches remain available for the next pack.
            self.scene_mesh_cache
                .retain(|_, cached| cached.mesh_idx != packed.mesh_idx);
        }

        // Group submeshes by NMC node.
        let mut node_submeshes: Vec<Vec<usize>> = vec![vec![]; nmc.nodes.len()];
        for (i, sub) in submeshes.iter().enumerate() {
            let nidx = sub.node_parent_index as usize;
            if nidx < nmc.nodes.len() {
                node_submeshes[nidx].push(i);
            }
        }
        log::debug!(
            "  NMC hierarchy: {} nodes, {} submeshes, has_mesh={}, root='{}'",
            nmc.nodes.len(),
            submeshes.len(),
            has_mesh,
            nmc.nodes.first().map(|n| n.name.as_str()).unwrap_or("?"),
        );

        // Create per-NMC-node meshes.
        let mut node_mesh_idx: Vec<Option<u32>> = vec![None; nmc.nodes.len()];
        if has_mesh {
            for (nmc_idx, submesh_indices) in node_submeshes.iter().enumerate() {
                let mut primitives = Vec::new();
                for &si in submesh_indices {
                    // Skip submeshes that were excluded during packing (e.g. NoDraw).
                    let Some(idx_acc) = packed.submesh_idx_accessors[si] else { continue };
                    let attributes = packed.vertex.attributes(packed.submesh_color_is_paint[si]);
                    primitives.push(json::mesh::Primitive {
                        attributes,
                        indices: Some(json::Index::new(idx_acc)),
                        material: Some(json::Index::new(packed.submesh_mat_indices[si])),
                        mode: Checked::Valid(json::mesh::Mode::Triangles),
                        targets: packed.vertex.targets(),
                        extensions: None,
                        extras: Default::default(),
                    });
                }
                if primitives.is_empty() {
                    continue;
                }
                node_mesh_idx[nmc_idx] = Some(self.meshes_json.len() as u32);
                if !packed.vertex.morph_target_names.is_empty() {
                    self.morph_names.insert(self.meshes_json.len() as u32, packed.vertex.morph_target_names.clone());
                }
                self.meshes_json.push(json::Mesh {
                    primitives,
                    weights: packed.vertex.mesh_weights(),
                    name: Some(nmc.nodes[nmc_idx].name.clone()),
                    extensions: None,
                    extras: packed.vertex.mesh_extras(),
                });
            }
        }

        // Compute parent-child relationships.
        let mut children_map: Vec<Vec<u32>> = vec![vec![]; nmc.nodes.len()];
        let mut root_nodes: Vec<u32> = vec![];
        for (i, node) in nmc.nodes.iter().enumerate() {
            match node.parent_index {
                Some(parent) if (parent as usize) < nmc.nodes.len() => {
                    children_map[parent as usize].push(i as u32);
                }
                _ => root_nodes.push(i as u32),
            }
        }

        // Create glTF nodes.
        let node_base = self.nodes_json.len() as u32;
        for (i, nmc_node) in nmc.nodes.iter().enumerate() {
            let child_indices: Vec<json::Index<json::Node>> = children_map[i]
                .iter()
                .map(|&c| json::Index::new(node_base + c))
                .collect();
            let matrix = if super::is_identity_or_zero(&nmc_node.bone_to_world) {
                None
            } else {
                Some(super::mat3x4_to_gltf(&nmc_node.bone_to_world))
            };
            let node_idx = self.nodes_json.len() as u32;
            if !nmc_node.name.is_empty() {
                self.node_name_to_idx
                    .insert(nmc_node.name.to_lowercase(), node_idx);
            }
            self.nodes_json.push(json::Node {
                name: Some(nmc_node.name.clone()),
                mesh: node_mesh_idx[i].map(json::Index::new),
                matrix,
                children: if child_indices.is_empty() {
                    None
                } else {
                    Some(child_indices)
                },
                ..Default::default()
            });
        }

        root_nodes
    }

    /// Finalize the GLB: add coordinate root, serialize JSON + binary to GLB bytes.
    /// `lights` is the list of KHR_lights_punctual lights (empty for no lights).
    pub fn finalize(
        mut self,
        scene_nodes: Vec<json::Index<json::Node>>,
        lights: Vec<crate::types::LightInfo>,
        metadata: &super::GlbMetadata,
    ) -> Result<Vec<u8>, Error> {
        self.bind_skins();

        // Wrap all content under CryEngine Z-up → glTF Y-up rotation root.
        let coord_root_idx = self.nodes_json.len() as u32;
        self.nodes_json.push(json::Node {
            name: Some("CryEngine_Z_up".into()),
            children: Some(scene_nodes),
            matrix: Some([
                1.0, 0.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0,
            ]),
            ..Default::default()
        });

        let scenes_json = vec![json::Scene {
            nodes: vec![json::Index::new(coord_root_idx)],
            name: None,
            extensions: None,
            extras: Default::default(),
        }];

        let mut extensions_used = Vec::new();
        if self.materials_json.iter().any(|material| {
            material
                .extensions
                .as_ref()
                .and_then(|extensions| extensions.transmission.as_ref())
                .is_some()
        }) {
            extensions_used.push("KHR_materials_transmission".to_string());
        }
        if self.materials_json.iter().any(|material| {
            material
                .extensions
                .as_ref()
                .and_then(|extensions| extensions.ior.as_ref())
                .is_some()
        }) {
            extensions_used.push("KHR_materials_ior".to_string());
        }
        if self.materials_json.iter().any(|material| {
            material
                .extensions
                .as_ref()
                .and_then(|extensions| extensions.volume.as_ref())
                .is_some()
        }) {
            extensions_used.push("KHR_materials_volume".to_string());
        }
        if self.materials_json.iter().any(|material| {
            material
                .extensions
                .as_ref()
                .and_then(|extensions| extensions.emissive_strength.as_ref())
                .is_some()
        }) {
            extensions_used.push("KHR_materials_emissive_strength".to_string());
        }
        if self.materials_json.iter().any(|material| {
            material
                .extensions
                .as_ref()
                .is_some_and(|extensions| extensions.others.contains_key(CLEAR_COAT_EXTENSION))
        }) {
            extensions_used.push(CLEAR_COAT_EXTENSION.to_string());
        }
        if self
            .materials_json
            .iter()
            .any(material_uses_texture_transform)
        {
            extensions_used.push("KHR_texture_transform".to_string());
        }

        // KHR_lights_punctual
        use json::extensions::scene::khr_lights_punctual as klp;
        let root_extensions = if !lights.is_empty() {
            extensions_used.push("KHR_lights_punctual".to_string());
            let gltf_lights: Vec<klp::Light> = lights
                .iter()
                .map(|l| {
                    let (type_, spot) =
                        if let (Some(inner), Some(outer)) = (l.inner_angle, l.outer_angle) {
                            (
                                Checked::Valid(klp::Type::Spot),
                                Some(klp::Spot {
                                    inner_cone_angle: inner.to_radians(),
                                    outer_cone_angle: outer.to_radians(),
                                }),
                            )
                        } else {
                            (Checked::Valid(klp::Type::Point), None)
                        };
                    Ok::<_, serde_json::Error>(klp::Light {
                        // Neutral renderer colour when the source is unknown;
                        // extras preserve null instead of inventing an authored RGB.
                        color: match l.color {
                            Some(color) => color,
                            None => {
                                log::warn!(
                                    "Light {:?} has unknown colour; glTF uses neutral white",
                                    l.name
                                );
                                [1.0; 3]
                            }
                        },
                        // glTF requires a numeric intensity. Leave an unresolved source
                        // dark in the renderer; extras retain the unknown value.
                        intensity: match l.intensity {
                            Some(value) => value,
                            None => {
                                log::warn!(
                                    "Light {:?} has unknown intensity; glTF proxy disabled",
                                    l.name
                                );
                                0.0
                            }
                        },
                        name: Some(l.name.clone()),
                        range: l.radius.filter(|r| *r > 0.0),
                        type_,
                        spot,
                        extensions: None,
                        extras: Some(serde_json::value::to_raw_value(l)?),
                    })
                })
                .collect::<Result<_, _>>()?;
            Some(json::extensions::root::Root {
                khr_lights_punctual: Some(json::extensions::root::KhrLightsPunctual {
                    lights: gltf_lights,
                }),
                others: Default::default(),
            })
        } else {
            None
        };

        let asset_extras = {
            let mut map = serde_json::Map::new();
            map.insert(
                "generator_version".into(),
                serde_json::json!(env!("CARGO_PKG_VERSION")),
            );
            if metadata.export_options.kind != "Decomposed" {
                if let Ok(d) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
                    map.insert(
                        "export_timestamp_unix".into(),
                        serde_json::json!(d.as_secs()),
                    );
                }
            }
            let eo = &metadata.export_options;
            map.insert(
                "export_options".into(),
                serde_json::json!({
                    "kind": eo.kind,
                    "material_mode": eo.material_mode,
                    "format": eo.format,
                    "lod_level": eo.lod_level,
                    "texture_mip": eo.texture_mip,
                    "include_attachments": eo.include_attachments,
                    "include_interior": eo.include_interior,
                }),
            );
            Some(
                serde_json::value::RawValue::from_string(serde_json::to_string(
                    &serde_json::Value::Object(map),
                )?)?
                .into(),
            )
        };

        let root = json::Root {
            asset: json::Asset {
                generator: Some("starbreaker-gltf".into()),
                version: "2.0".into(),
                extras: asset_extras,
                ..Default::default()
            },
            buffers: vec![json::Buffer {
                byte_length: json::validation::USize64(self.bin.len() as u64),
                uri: None,
                name: None,
                extensions: None,
                extras: Default::default(),
            }],
            buffer_views: self.buffer_views,
            accessors: self.accessors,
            meshes: self.meshes_json,
            materials: self.materials_json,
            images: self.images_json,
            textures: self.textures_json,
            samplers: self.samplers_json,
            nodes: self.nodes_json,
            skins: self.skins_json,
            animations: self.animations_json,
            scenes: scenes_json,
            scene: Some(json::Index::new(0)),
            extensions_used,
            extensions: root_extensions,
            ..Default::default()
        };

        serialize_glb(&root, &self.bin)
    }
}

/// Serialize a [`serde_json::Map`] into a [`RawValue`] for glTF extras.
///
/// Returns `None` if serialization fails (should never happen for in-memory JSON
/// values without non-finite floats).
fn map_to_raw_value(
    map: serde_json::Map<String, serde_json::Value>,
) -> Option<Box<serde_json::value::RawValue>> {
    let s = serde_json::to_string(&serde_json::Value::Object(map))
        .map_err(|e| log::warn!("failed to serialize extras map: {e}"))
        .ok()?;
    serde_json::value::RawValue::from_string(s)
        .map_err(|e| log::warn!("failed to create RawValue from extras JSON: {e}"))
        .ok()
}

fn string_value_to_json(value: &str) -> serde_json::Value {
    if value.eq_ignore_ascii_case("true") {
        return serde_json::Value::Bool(true);
    }
    if value.eq_ignore_ascii_case("false") {
        return serde_json::Value::Bool(false);
    }
    if let Ok(integer) = value.parse::<i64>() {
        return serde_json::json!(integer);
    }
    if let Ok(float) = value.parse::<f64>() {
        return serde_json::json!(float);
    }
    serde_json::json!(value)
}

fn authored_attributes_json(attributes: &[crate::mtl::AuthoredAttribute]) -> serde_json::Value {
    serde_json::Value::Array(
        attributes
            .iter()
            .map(|attribute| {
                serde_json::json!({
                    "name": attribute.name,
                    "value": attribute.value,
                })
            })
            .collect(),
    )
}

fn authored_blocks_json(blocks: &[crate::mtl::AuthoredBlock]) -> serde_json::Value {
    serde_json::Value::Array(blocks.iter().map(authored_block_json).collect())
}

fn authored_block_json(block: &crate::mtl::AuthoredBlock) -> serde_json::Value {
    serde_json::json!({
        "tag": block.tag,
        "attributes": authored_attributes_json(&block.attributes),
        "children": authored_blocks_json(&block.children),
    })
}

fn raw_public_params_json(params: &[crate::mtl::PublicParam]) -> serde_json::Value {
    serde_json::Value::Array(
        params
            .iter()
            .map(|param| {
                serde_json::json!({
                    "name": param.name,
                    "value": param.value,
                })
            })
            .collect(),
    )
}

fn palette_finish_entry_json(entry: &crate::mtl::TintPaletteFinishEntry) -> serde_json::Value {
    serde_json::json!({
        "specular": entry.specular,
        "glossiness": entry.glossiness,
    })
}

fn resolved_palette_finish_json(
    palette: &crate::mtl::TintPalette,
    channel: u8,
    is_glass: bool,
) -> Option<serde_json::Value> {
    let entry = match channel {
        1 => Some(&palette.finish.primary),
        2 => Some(&palette.finish.secondary),
        3 => Some(&palette.finish.tertiary),
        _ if is_glass => Some(&palette.finish.glass),
        _ => None,
    }?;

    if entry.specular.is_some() || entry.glossiness.is_some() {
        Some(palette_finish_entry_json(entry))
    } else {
        None
    }
}

fn resolved_layer_material_json(material: &crate::mtl::ResolvedLayerMaterial) -> serde_json::Value {
    serde_json::json!({
        "name": material.name,
        "shader": material.shader,
        "shader_family": material.shader_family,
        "authored_attributes": authored_attributes_json(&material.authored_attributes),
        "authored_public_params": raw_public_params_json(&material.public_params),
        "authored_child_blocks": authored_blocks_json(&material.authored_child_blocks),
    })
}

fn hash_vec2(hasher: &mut std::hash::DefaultHasher, values: &[f32; 2]) {
    values[0].to_bits().hash(hasher);
    values[1].to_bits().hash(hasher);
}

fn hash_vec3(hasher: &mut std::hash::DefaultHasher, values: &[f32; 3]) {
    values[0].to_bits().hash(hasher);
    values[1].to_bits().hash(hasher);
    values[2].to_bits().hash(hasher);
}

fn hash_optional_vec3(hasher: &mut std::hash::DefaultHasher, values: Option<&[f32; 3]>) {
    values.is_some().hash(hasher);
    if let Some(values) = values {
        hash_vec3(hasher, values);
    }
}

fn hash_optional_f32(hasher: &mut std::hash::DefaultHasher, value: Option<f32>) {
    value.is_some().hash(hasher);
    if let Some(value) = value {
        value.to_bits().hash(hasher);
    }
}

fn hash_palette_finish_entry(
    hasher: &mut std::hash::DefaultHasher,
    entry: &crate::mtl::TintPaletteFinishEntry,
) {
    hash_optional_vec3(hasher, entry.specular.as_ref());
    hash_optional_f32(hasher, entry.glossiness);
}

fn hash_authored_attributes(
    hasher: &mut std::hash::DefaultHasher,
    attributes: &[crate::mtl::AuthoredAttribute],
) {
    use std::hash::Hash;

    attributes.len().hash(hasher);
    for attribute in attributes {
        attribute.name.hash(hasher);
        attribute.value.hash(hasher);
    }
}

fn hash_authored_blocks(
    hasher: &mut std::hash::DefaultHasher,
    blocks: &[crate::mtl::AuthoredBlock],
) {
    use std::hash::Hash;

    blocks.len().hash(hasher);
    for block in blocks {
        block.tag.hash(hasher);
        hash_authored_attributes(hasher, &block.attributes);
        hash_authored_blocks(hasher, &block.children);
    }
}

fn hash_vec4(hasher: &mut std::hash::DefaultHasher, values: &[f32; 4]) {
    values[0].to_bits().hash(hasher);
    values[1].to_bits().hash(hasher);
    values[2].to_bits().hash(hasher);
    values[3].to_bits().hash(hasher);
}

fn hash_optional_bytes(hasher: &mut std::hash::DefaultHasher, bytes: Option<&[u8]>) {
    match bytes {
        Some(bytes) => {
            true.hash(hasher);
            bytes.len().hash(hasher);
            bytes.hash(hasher);
        }
        None => false.hash(hasher),
    }
}

fn hash_optional_transform(
    hasher: &mut std::hash::DefaultHasher,
    transform: Option<&TextureTransformInfo>,
) {
    use std::hash::Hash;

    match transform {
        Some(transform) => {
            true.hash(hasher);
            transform.tex_coord.hash(hasher);
            hash_vec2(hasher, &transform.scale);
        }
        None => false.hash(hasher),
    }
}

fn scene_material_mode_key(material_mode: crate::pipeline::MaterialMode) -> SceneMaterialModeKey {
    match material_mode {
        crate::pipeline::MaterialMode::None => SceneMaterialModeKey::None,
        crate::pipeline::MaterialMode::Colors => SceneMaterialModeKey::Colors,
        crate::pipeline::MaterialMode::Textures => SceneMaterialModeKey::Textures,
        crate::pipeline::MaterialMode::All => SceneMaterialModeKey::All,
    }
}

fn hash_mesh_for_reuse(mesh: &Mesh, include_tangents: bool) -> u64 {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::hash::DefaultHasher::new();

    // Parity guard (docs/superpowers/plans/2026-10-14-glb-blend-parity.md): no `..` — every Mesh field that reaches the
    // glTF must be part of the reuse key.
    let Mesh {
        positions: _,
        indices: _,
        uvs: _,
        secondary_uvs: _,
        normals: _,
        tangents: _,
        colors: _,
        submeshes: _,
        model_min: _,   // not written (bounds recomputed from positions)
        model_max: _,
        scaling_min: _, // dequantization only
        scaling_max: _,
        skin,
        morph_targets,
    } = mesh;
    match skin {
        Some(skin) => {
            true.hash(&mut hasher);
            skin.joint_names.hash(&mut hasher);
            skin.joints.hash(&mut hasher);
            for weights in &skin.weights {
                for w in weights {
                    w.to_bits().hash(&mut hasher);
                }
            }
        }
        None => false.hash(&mut hasher),
    }
    morph_targets.len().hash(&mut hasher);
    for target in morph_targets {
        target.name.hash(&mut hasher);
        for d in &target.position_deltas {
            hash_vec3(&mut hasher, d);
        }
        match &target.normal_deltas {
            Some(normals) => {
                true.hash(&mut hasher);
                for d in normals {
                    hash_vec3(&mut hasher, d);
                }
            }
            None => false.hash(&mut hasher),
        }
    }

    mesh.positions.len().hash(&mut hasher);
    for position in &mesh.positions {
        hash_vec3(&mut hasher, position);
    }

    match &mesh.uvs {
        Some(uvs) => {
            true.hash(&mut hasher);
            uvs.len().hash(&mut hasher);
            for uv in uvs {
                hash_vec2(&mut hasher, uv);
            }
        }
        None => false.hash(&mut hasher),
    }

    match &mesh.secondary_uvs {
        Some(uvs) => {
            true.hash(&mut hasher);
            uvs.len().hash(&mut hasher);
            for uv in uvs {
                hash_vec2(&mut hasher, uv);
            }
        }
        None => false.hash(&mut hasher),
    }

    match &mesh.normals {
        Some(normals) => {
            true.hash(&mut hasher);
            normals.len().hash(&mut hasher);
            for normal in normals {
                hash_vec3(&mut hasher, normal);
            }
        }
        None => false.hash(&mut hasher),
    }

    include_tangents.hash(&mut hasher);
    if include_tangents {
        match &mesh.tangents {
            Some(tangents) => {
                true.hash(&mut hasher);
                tangents.len().hash(&mut hasher);
                for tangent in tangents {
                    hash_vec4(&mut hasher, tangent);
                }
            }
            None => false.hash(&mut hasher),
        }
    }

    match &mesh.colors {
        Some(colors) => {
            true.hash(&mut hasher);
            colors.len().hash(&mut hasher);
            for color in colors {
                color.hash(&mut hasher);
            }
        }
        None => false.hash(&mut hasher),
    }

    mesh.indices.len().hash(&mut hasher);
    mesh.indices.hash(&mut hasher);

    mesh.submeshes.len().hash(&mut hasher);
    for submesh in &mesh.submeshes {
        // Parity guard: no `..` — every SubMesh field that reaches the glTF
        // must be part of the reuse key.
        let SubMesh {
            zone,
            material_name,
            material_id,
            source_material_id,
            first_index,
            num_indices,
            first_vertex,
            num_vertices,
            node_parent_index,
        } = submesh;
        material_name.hash(&mut hasher);
        material_id.hash(&mut hasher);
        source_material_id.hash(&mut hasher);
        first_index.hash(&mut hasher);
        num_indices.hash(&mut hasher);
        first_vertex.hash(&mut hasher);
        num_vertices.hash(&mut hasher);
        node_parent_index.hash(&mut hasher);
        zone.hash(&mut hasher);
    }

    hasher.finish()
}

fn hash_materials_for_reuse(materials: Option<&crate::mtl::MtlFile>) -> u64 {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::hash::DefaultHasher::new();
    match materials {
        Some(materials) => {
            true.hash(&mut hasher);
            materials.source_path.hash(&mut hasher);
            hash_authored_attributes(&mut hasher, &materials.material_set.attributes);
            materials.material_set.public_params.len().hash(&mut hasher);
            for param in &materials.material_set.public_params {
                param.name.hash(&mut hasher);
                param.value.hash(&mut hasher);
            }
            hash_authored_blocks(&mut hasher, &materials.material_set.child_blocks);
            materials.paint_override.is_some().hash(&mut hasher);
            if let Some(paint_override) = materials.paint_override.as_ref() {
                paint_override.paint_item_name.hash(&mut hasher);
                paint_override.subgeometry_tag.hash(&mut hasher);
                paint_override.subgeometry_index.hash(&mut hasher);
                paint_override.material_path.hash(&mut hasher);
            }
            materials.materials.len().hash(&mut hasher);
            for material in &materials.materials {
                material.name.hash(&mut hasher);
                material.shader.hash(&mut hasher);
                hash_vec3(&mut hasher, &material.diffuse);
                material.opacity.to_bits().hash(&mut hasher);
                material.alpha_test.to_bits().hash(&mut hasher);
                material.string_gen_mask.hash(&mut hasher);
                material.is_nodraw.hash(&mut hasher);
                hash_vec3(&mut hasher, &material.specular);
                material.shininess.to_bits().hash(&mut hasher);
                hash_vec3(&mut hasher, &material.emissive);
                material.glow.to_bits().hash(&mut hasher);
                material.surface_type.hash(&mut hasher);
                material.diffuse_tex.hash(&mut hasher);
                material.normal_tex.hash(&mut hasher);
                material.palette_tint.hash(&mut hasher);
                hash_authored_attributes(&mut hasher, &material.authored_attributes);
                hash_authored_blocks(&mut hasher, &material.authored_child_blocks);

                material.layers.len().hash(&mut hasher);
                for layer in &material.layers {
                    layer.name.hash(&mut hasher);
                    layer.path.hash(&mut hasher);
                    layer.sub_material.hash(&mut hasher);
                    hash_authored_attributes(&mut hasher, &layer.authored_attributes);
                    hash_authored_blocks(&mut hasher, &layer.authored_child_blocks);
                    hash_vec3(&mut hasher, &layer.tint_color);
                    hash_vec3(&mut hasher, &layer.wear_tint);
                    layer.palette_tint.hash(&mut hasher);
                    layer.gloss_mult.to_bits().hash(&mut hasher);
                    layer.wear_gloss.to_bits().hash(&mut hasher);
                    layer.uv_tiling.to_bits().hash(&mut hasher);
                    layer.height_bias.to_bits().hash(&mut hasher);
                    layer.height_scale.to_bits().hash(&mut hasher);
                    layer.snapshot.is_some().hash(&mut hasher);
                    if let Some(snapshot) = layer.snapshot.as_ref() {
                        snapshot.shader.hash(&mut hasher);
                        hash_vec3(&mut hasher, &snapshot.diffuse);
                        hash_vec3(&mut hasher, &snapshot.specular);
                        snapshot.shininess.to_bits().hash(&mut hasher);
                        hash_optional_vec3(&mut hasher, snapshot.wear_specular_color.as_ref());
                        hash_optional_f32(&mut hasher, snapshot.wear_glossiness);
                        snapshot.surface_type.hash(&mut hasher);
                    }
                    layer.resolved_material.is_some().hash(&mut hasher);
                    if let Some(resolved) = layer.resolved_material.as_ref() {
                        resolved.name.hash(&mut hasher);
                        resolved.shader.hash(&mut hasher);
                        resolved.shader_family.hash(&mut hasher);
                        hash_authored_attributes(&mut hasher, &resolved.authored_attributes);
                        resolved.public_params.len().hash(&mut hasher);
                        for param in &resolved.public_params {
                            param.name.hash(&mut hasher);
                            param.value.hash(&mut hasher);
                        }
                        hash_authored_blocks(&mut hasher, &resolved.authored_child_blocks);
                    }
                }

                material.texture_slots.len().hash(&mut hasher);
                for slot in &material.texture_slots {
                    slot.slot.hash(&mut hasher);
                    slot.path.hash(&mut hasher);
                    slot.is_virtual.hash(&mut hasher);
                }

                material.authored_textures.len().hash(&mut hasher);
                for texture in &material.authored_textures {
                    texture.slot.hash(&mut hasher);
                    texture.path.hash(&mut hasher);
                    texture.is_virtual.hash(&mut hasher);
                    hash_authored_attributes(&mut hasher, &texture.attributes);
                    hash_authored_blocks(&mut hasher, &texture.child_blocks);
                }

                material.public_params.len().hash(&mut hasher);
                for param in &material.public_params {
                    param.name.hash(&mut hasher);
                    param.value.hash(&mut hasher);
                }
            }
        }
        None => false.hash(&mut hasher),
    }
    hasher.finish()
}

fn hash_textures_for_reuse(textures: Option<&MaterialTextures>) -> u64 {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::hash::DefaultHasher::new();
    match textures {
        Some(textures) => {
            true.hash(&mut hasher);

            textures.diffuse.len().hash(&mut hasher);
            for diffuse in &textures.diffuse {
                hash_optional_bytes(&mut hasher, diffuse.as_deref());
            }

            textures.normal.len().hash(&mut hasher);
            for normal in &textures.normal {
                hash_optional_bytes(&mut hasher, normal.as_deref());
            }

            textures.roughness.len().hash(&mut hasher);
            for roughness in &textures.roughness {
                hash_optional_bytes(&mut hasher, roughness.as_deref());
            }

            textures.emissive.len().hash(&mut hasher);
            for emissive in &textures.emissive {
                hash_optional_bytes(&mut hasher, emissive.as_deref());
            }

            textures.occlusion.len().hash(&mut hasher);
            for occlusion in &textures.occlusion {
                hash_optional_bytes(&mut hasher, occlusion.as_deref());
            }

            textures.diffuse_transform.len().hash(&mut hasher);
            for transform in &textures.diffuse_transform {
                hash_optional_transform(&mut hasher, transform.as_ref());
            }

            textures.normal_transform.len().hash(&mut hasher);
            for transform in &textures.normal_transform {
                hash_optional_transform(&mut hasher, transform.as_ref());
            }

            textures.roughness_transform.len().hash(&mut hasher);
            for transform in &textures.roughness_transform {
                hash_optional_transform(&mut hasher, transform.as_ref());
            }

            textures.emissive_transform.len().hash(&mut hasher);
            for transform in &textures.emissive_transform {
                hash_optional_transform(&mut hasher, transform.as_ref());
            }

            textures.occlusion_transform.len().hash(&mut hasher);
            for transform in &textures.occlusion_transform {
                hash_optional_transform(&mut hasher, transform.as_ref());
            }

            textures.layered_base.hash(&mut hasher);
            textures.layer_gloss.len().hash(&mut hasher);
            for gloss in &textures.layer_gloss {
                let (picture, mean) = match gloss.as_ref().map(|gloss| &gloss.map) {
                    Some(LayerGlossMap::Picture(picture)) => (Some(picture.as_slice()), None),
                    Some(LayerGlossMap::Mean(mean)) => (None, Some(*mean)),
                    None => (None, None),
                };
                hash_optional_bytes(&mut hasher, picture);
                hash_optional_f32(&mut hasher, mean);
                hash_optional_f32(&mut hasher, gloss.as_ref().map(|gloss| gloss.large_map));
            }
            textures.bundled_fallbacks.len().hash(&mut hasher);
            for fallbacks in &textures.bundled_fallbacks {
                fallbacks.hash(&mut hasher);
            }
        }
        None => false.hash(&mut hasher),
    }
    hasher.finish()
}

fn hash_palette_for_reuse(palette: Option<&crate::mtl::TintPalette>) -> u64 {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::hash::DefaultHasher::new();
    match palette {
        Some(palette) => {
            true.hash(&mut hasher);
            palette.source_name.hash(&mut hasher);
            hash_vec3(&mut hasher, &palette.primary);
            hash_vec3(&mut hasher, &palette.secondary);
            hash_vec3(&mut hasher, &palette.tertiary);
            hash_vec3(&mut hasher, &palette.glass);
            hash_palette_finish_entry(&mut hasher, &palette.finish.primary);
            hash_palette_finish_entry(&mut hasher, &palette.finish.secondary);
            hash_palette_finish_entry(&mut hasher, &palette.finish.tertiary);
            hash_palette_finish_entry(&mut hasher, &palette.finish.glass);
        }
        None => false.hash(&mut hasher),
    }
    hasher.finish()
}

fn build_scene_mesh_reuse_key(
    mesh: &Mesh,
    materials: Option<&crate::mtl::MtlFile>,
    textures: Option<&MaterialTextures>,
    palette: Option<&crate::mtl::TintPalette>,
    material_mode: crate::pipeline::MaterialMode,
    preserve_textureless_decal_primitives: bool,
) -> SceneMeshReuseKey {
    SceneMeshReuseKey {
        geometry_hash: hash_mesh_for_reuse(mesh, material_mode.include_tangents()),
        materials_hash: hash_materials_for_reuse(materials),
        textures_hash: hash_textures_for_reuse(textures),
        palette_hash: hash_palette_for_reuse(palette),
        material_mode: scene_material_mode_key(material_mode),
        preserve_textureless_decal_primitives,
    }
}

/// Serialize a glTF Root + binary buffer into a GLB byte vector.
fn serialize_glb(root: &json::Root, bin: &[u8]) -> Result<Vec<u8>, Error> {
    let mut json_value = serde_json::to_value(root).map_err(|e| Error::Gltf(e.to_string()))?;
    strip_null_texture_transform_texcoords(&mut json_value);
    let json_bytes = serde_json::to_vec(&json_value).map_err(|e| Error::Gltf(e.to_string()))?;

    let json_padding = (4 - json_bytes.len() % 4) % 4;
    let json_padded_len = json_bytes.len() + json_padding;
    let bin_padding = (4 - bin.len() % 4) % 4;
    let bin_padded_len = bin.len() + bin_padding;
    let total_len = 12 + 8 + json_padded_len + 8 + bin_padded_len;

    let mut glb = Vec::with_capacity(total_len);
    glb.extend_from_slice(b"glTF");
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&(total_len as u32).to_le_bytes());

    glb.extend_from_slice(&(json_padded_len as u32).to_le_bytes());
    glb.extend_from_slice(&0x4E4F534Au32.to_le_bytes());
    glb.extend_from_slice(&json_bytes);
    glb.extend(std::iter::repeat_n(b' ', json_padding));

    glb.extend_from_slice(&(bin_padded_len as u32).to_le_bytes());
    glb.extend_from_slice(&0x004E4942u32.to_le_bytes());
    glb.extend_from_slice(bin);
    glb.extend(std::iter::repeat_n(0u8, bin_padding));

    Ok(glb)
}

fn strip_null_texture_transform_texcoords(value: &mut serde_json::Value) {
    fn recurse(value: &mut serde_json::Value, in_texture_transform: bool) {
        match value {
            serde_json::Value::Object(map) => {
                if in_texture_transform
                    && matches!(map.get("texCoord"), Some(serde_json::Value::Null))
                {
                    map.remove("texCoord");
                }
                for (key, child) in map.iter_mut() {
                    recurse(child, key == "KHR_texture_transform");
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    recurse(item, false);
                }
            }
            _ => {}
        }
    }

    recurse(value, false);
}

// ── Shared helpers ───────────────────────────────────────────────────────────

/// Convert packed texture regions to glTF texture entries with region-based dedup.
fn regions_to_gltf_textures_deduped(
    regions: &[Option<TextureRegion>],
    buffer_views: &mut Vec<json::buffer::View>,
    images_json: &mut Vec<json::Image>,
    textures_json: &mut Vec<json::Texture>,
    dedup: &mut HashMap<TextureRegion, u32>,
) -> Vec<Option<u32>> {
    regions
        .iter()
        .map(|region| {
            let region = *region.as_ref()?;
            if let Some(&idx) = dedup.get(&region) {
                return Some(idx);
            }
            let bv_idx = buffer_views.len() as u32;
            buffer_views.push(json::buffer::View {
                buffer: json::Index::new(0),
                byte_offset: Some(json::validation::USize64(region.offset as u64)),
                byte_length: json::validation::USize64(region.len as u64),
                byte_stride: None,
                target: None,
                name: None,
                extensions: None,
                extras: Default::default(),
            });
            let image_idx = images_json.len() as u32;
            images_json.push(json::Image {
                buffer_view: Some(json::Index::new(bv_idx)),
                mime_type: Some(json::image::MimeType("image/png".to_string())),
                name: None,
                uri: None,
                extensions: None,
                extras: Default::default(),
            });
            let tex_idx = textures_json.len() as u32;
            textures_json.push(json::Texture {
                name: None,
                sampler: Some(json::Index::new(0)),
                source: json::Index::new(image_idx),
                extensions: None,
                extras: Default::default(),
            });
            dedup.insert(region, tex_idx);
            Some(tex_idx)
        })
        .collect()
}

fn texture_transform_parts(
    transform: Option<&TextureTransformInfo>,
) -> (u32, Option<json::extensions::texture::Info>) {
    let Some(transform) = transform else {
        return (0, None);
    };

    let needs_transform =
        (transform.scale[0] - 1.0).abs() > 1e-4 || (transform.scale[1] - 1.0).abs() > 1e-4;
    let tex_coord = transform.tex_coord;
    if !needs_transform {
        return (tex_coord, None);
    }

    let mut extension = json::extensions::texture::Info::default();
    extension.texture_transform = Some(json::extensions::texture::TextureTransform {
        offset: json::extensions::texture::TextureTransformOffset([0.0, 0.0]),
        rotation: json::extensions::texture::TextureTransformRotation(0.0),
        scale: json::extensions::texture::TextureTransformScale(transform.scale),
        tex_coord: (tex_coord != 0).then_some(tex_coord),
        extras: Default::default(),
    });
    (tex_coord, Some(extension))
}

fn build_texture_info(
    tex_idx: u32,
    transform: Option<&TextureTransformInfo>,
) -> json::texture::Info {
    let (tex_coord, extensions) = texture_transform_parts(transform);
    json::texture::Info {
        index: json::Index::new(tex_idx),
        tex_coord,
        extensions,
        extras: Default::default(),
    }
}

fn build_normal_texture(
    tex_idx: u32,
    transform: Option<&TextureTransformInfo>,
) -> json::material::NormalTexture {
    let (tex_coord, extensions) = texture_transform_parts(transform);
    // `gltf-json` has no typed transform for a normal texture.
    let extensions = extensions.and_then(|info| info.texture_transform).map(|transform| {
        let mut extension = json::extensions::material::NormalTexture::default();
        extension.others.insert("KHR_texture_transform".to_string(), serde_json::json!(transform));
        extension
    });
    json::material::NormalTexture {
        index: json::Index::new(tex_idx),
        scale: 1.0,
        tex_coord,
        extensions,
        extras: Default::default(),
    }
}

/// The scale of `transform` is not written: for a layered material it is the
/// repeat of the layer, and the shaders read the mask over the mesh with none.
fn build_occlusion_texture(
    tex_idx: u32,
    transform: Option<&TextureTransformInfo>,
) -> json::material::OcclusionTexture {
    let tex_coord = transform.map(|transform| transform.tex_coord).unwrap_or(0);
    json::material::OcclusionTexture {
        index: json::Index::new(tex_idx),
        strength: json::material::StrengthFactor(1.0),
        tex_coord,
        extensions: None,
        extras: Default::default(),
    }
}

fn material_uses_texture_transform(material: &json::Material) -> bool {
    material
        .pbr_metallic_roughness
        .base_color_texture
        .as_ref()
        .and_then(|texture| texture.extensions.as_ref())
        .is_some()
        || material
            .pbr_metallic_roughness
            .metallic_roughness_texture
            .as_ref()
            .and_then(|texture| texture.extensions.as_ref())
            .is_some()
        || material
            .emissive_texture
            .as_ref()
            .and_then(|texture| texture.extensions.as_ref())
            .is_some()
        || material
            .normal_texture
            .as_ref()
            .and_then(|texture| texture.extensions.as_ref())
            .is_some()
        || material
            .occlusion_texture
            .as_ref()
            .and_then(|texture| texture.extensions.as_ref())
            .is_some()
}

/// Build deduplicated glTF materials for a set of submeshes.
fn build_materials(
    preserve_slots: bool,
    submeshes: &[SubMesh],
    materials: Option<&crate::mtl::MtlFile>,
    palette: Option<&crate::mtl::TintPalette>,
    textures: Option<&MaterialTextures>,
    submaterial_texture_idx: &[Option<u32>],
    submaterial_normal_idx: &[Option<u32>],
    submaterial_roughness_idx: &[Option<u32>],
    submaterial_emissive_idx: &[Option<u32>],
    submaterial_occlusion_idx: &[Option<u32>],
    materials_json: &mut Vec<json::Material>,
    mat_dedup: &mut HashMap<MaterialIdentity, u32>,
    experimental_textures: bool,
    preserve_textureless_decal_primitives: bool,
) -> Vec<u32> {
    if preserve_slots {
        if let Some(materials) = materials {
            // Seed through the highest referenced sidecar slot, including gaps.
            // These synthetic descriptors allocate materials, never geometry.
            let slot_count = submeshes.iter().map(|s| s.material_id as usize + 1).max().unwrap_or(0);
            let slots: Vec<_> = materials.materials.iter().take(slot_count).enumerate().map(|(i, material)| SubMesh { zone: None,
                material_id: i as u32,
                source_material_id: Some(i as u32),
                material_name: Some(material.name.clone()),
                first_index: 0, num_indices: 0, first_vertex: 0, num_vertices: 0,
                node_parent_index: 0,
            }).collect();
            let base_index = materials_json.len() as u32;
            for sub in &slots {
                let BuiltMaterial { mut material, .. } = build_material(
                    sub, Some(materials), palette, textures,
                    submaterial_texture_idx, submaterial_normal_idx, submaterial_roughness_idx,
                    submaterial_emissive_idx, submaterial_occlusion_idx,
                    experimental_textures, preserve_textureless_decal_primitives,
                );
                let name = &materials.materials[sub.material_id as usize].name;
                let stem = materials.source_path.as_deref()
                    .and_then(|p| p.rsplit(['\\', '/']).next())
                    .map(|file| file.strip_suffix(".mtl").unwrap_or(file));
                material.name = Some(match stem {
                    Some(stem) => format!("{stem}_{name}_{:02}", sub.material_id),
                    None => format!("{name}_{:02}", sub.material_id),
                });
                materials_json.push(material);
            }
            return submeshes.iter().map(|s| base_index + s.material_id).collect();
        }
    }
    submeshes
        .iter()
        .map(|sub| {
            let BuiltMaterial { material, identity } = build_material(
                sub,
                materials,
                palette,
                textures,
                submaterial_texture_idx,
                submaterial_normal_idx,
                submaterial_roughness_idx,
                submaterial_emissive_idx,
                submaterial_occlusion_idx,
                experimental_textures,
                preserve_textureless_decal_primitives,
            );
            if let Some(&idx) = mat_dedup.get(&identity) {
                idx
            } else {
                let idx = materials_json.len() as u32;
                materials_json.push(material);
                mat_dedup.insert(identity, idx);
                idx
            }
        })
        .collect()
}

fn material_metallic_factor(material: &crate::mtl::SubMaterial) -> f32 {
    material
        .layers
        .iter()
        .fold(material.metallic(), |metallic, layer| {
            metallic.max(
                layer
                    .snapshot
                    .as_ref()
                    .map(|snapshot| snapshot.metallic)
                    .unwrap_or(0.0),
            )
        })
}

/// `gltf-json` has no type for this extension.
const CLEAR_COAT_EXTENSION: &str = "KHR_materials_clearcoat";

/// Build a single glTF material from a submesh's material properties.
fn build_material(
    sub: &SubMesh,
    materials: Option<&crate::mtl::MtlFile>,
    palette: Option<&crate::mtl::TintPalette>,
    textures: Option<&MaterialTextures>,
    submaterial_texture_idx: &[Option<u32>],
    submaterial_normal_idx: &[Option<u32>],
    submaterial_roughness_idx: &[Option<u32>],
    submaterial_emissive_idx: &[Option<u32>],
    submaterial_occlusion_idx: &[Option<u32>],
    experimental_textures: bool,
    preserve_textureless_decal_primitives: bool,
) -> BuiltMaterial {
    let mtl_sub = materials.and_then(|m| m.materials.get(sub.material_id as usize));
    let texture_set = textures;
    // The surface layer, when the base colour texture is made from the layers.
    let layered_base = texture_set
        .filter(|t| t.layered_base.get(sub.material_id as usize) == Some(&true))
        .filter(|_| matches!(submaterial_texture_idx.get(sub.material_id as usize), Some(Some(_))))
        .and(mtl_sub)
        .and_then(|m| m.layers.first());
    // The texture is the shade of a relief decal: black, with the darkening in alpha.
    let is_relief_shade = matches!(submaterial_texture_idx.get(sub.material_id as usize), Some(Some(_)))
        && mtl_sub.is_some_and(crate::shader_graph::relief_decal::is_relief_multiply);
    let palette_channel_name = |channel: u8| -> Option<&'static str> {
        match channel {
            1 => Some("primary"),
            2 => Some("secondary"),
            3 => Some("tertiary"),
            _ => None,
        }
    };

    let (base_color_factor, alpha_mode, alpha_cutoff_value, double_sided, mat_name) =
        if let Some(m) = mtl_sub {
            let ac = texture_set
                .and_then(|t| t.alpha.get(sub.material_id as usize).copied().flatten())
                .unwrap_or_else(|| m.alpha_config());
            // The opacity that the material's pass blends with (WOR-2133).
            let alpha = crate::shader_graph::pass_opacity::pass_opacity(m)
                * crate::shader_graph::pass_opacity::decal_colour_opacity(m);
            let (gltf_alpha_mode, cutoff) = match ac {
                crate::mtl::AlphaConfig::Opaque => (json::material::AlphaMode::Opaque, None),
                crate::mtl::AlphaConfig::Blend => (json::material::AlphaMode::Blend, None),
                crate::mtl::AlphaConfig::Mask(v) => (json::material::AlphaMode::Mask, Some(v)),
            };
            let base_name = if m.name.is_empty() {
                sub.material_name.clone().unwrap_or_default()
            } else {
                m.name.clone()
            };
            // CGF-Converter compatible naming: {mtl_stem}_mtl_{material_name}_0{material_id}
            let name = {
                let mtl_stem = materials.and_then(|mtl| {
                    mtl.source_path.as_ref().and_then(|p| {
                        let file = p.rsplit(['\\', '/']).next()?;
                        Some(file.strip_suffix(".mtl").unwrap_or(file).to_string())
                    })
                });
                if let Some(stem) = mtl_stem {
                    Some(format!("{stem}_mtl_{base_name}_0{}", sub.material_id))
                } else if base_name.is_empty() {
                    None
                } else {
                    Some(base_name)
                }
            };
            let palette_color = palette.and_then(|p| match m.palette_tint {
                1 => Some(p.primary),
                2 => Some(p.secondary),
                3 => Some(p.tertiary),
                _ if m.is_glass() => Some(p.glass),
                _ => None,
            });
            let layer_color = m
                .layers
                .first()
                .map(|l| l.tint_color)
                .filter(|t| *t != [1.0, 1.0, 1.0]);
            let has_texture = matches!(submaterial_texture_idx.get(sub.material_id as usize), Some(Some(_)));
            let color = match layered_base {
                _ if is_relief_shade => [0.0; 3],
                _ if has_texture && crate::stencil_decal::ignores_diffuse(m) => [1.0; 3],
                // The texture holds the layers' own colours.
                Some(layer) => crate::layer_paint::palette_colour(layer, palette),
                None => palette_color
                    .or(m.metal_base_color())
                    .or(layer_color)
                    .unwrap_or(m.diffuse),
            };
            (
                [color[0], color[1], color[2], alpha],
                gltf_alpha_mode,
                cutoff,
                m.is_double_sided(),
                name,
            )
        } else {
            // No submaterial: a default material, named per material id so each
            // id keeps its own material (the `.blend` writer's one slot per id).
            (
                [0.8, 0.8, 0.8, 1.0],
                json::material::AlphaMode::Opaque,
                None,
                false,
                Some(sub.material_name.clone().unwrap_or_else(|| format!("material_{:02}", sub.material_id))),
            )
        };

    let alpha_cutoff = alpha_cutoff_value.map(json::material::AlphaCutoff);

    let diffuse_transform = texture_set
        .and_then(|textures| textures.diffuse_transform.get(sub.material_id as usize))
        .and_then(|transform| transform.as_ref());
    let normal_transform = texture_set
        .and_then(|textures| textures.normal_transform.get(sub.material_id as usize))
        .and_then(|transform| transform.as_ref());
    let roughness_transform = texture_set
        .and_then(|textures| textures.roughness_transform.get(sub.material_id as usize))
        .and_then(|transform| transform.as_ref());
    let emissive_transform = texture_set
        .and_then(|textures| textures.emissive_transform.get(sub.material_id as usize))
        .and_then(|transform| transform.as_ref());
    let occlusion_transform = texture_set
        .and_then(|textures| textures.occlusion_transform.get(sub.material_id as usize))
        .and_then(|transform| transform.as_ref());
    let bundled_fallbacks = texture_set
        .and_then(|textures| textures.bundled_fallbacks.get(sub.material_id as usize))
        .cloned()
        .unwrap_or_default();

    let base_color_texture_idx = submaterial_texture_idx
        .get(sub.material_id as usize)
        .copied()
        .flatten();
    let base_color_texture =
        base_color_texture_idx.map(|tex_idx| build_texture_info(tex_idx, diffuse_transform));
    // A material with a direct diffuse map has a normal map of its own, and a layered
    // paint has that of its surface layer, each with its own repeat (`normal_transform`).
    // Any other normal map has no picture that it belongs to.
    let allow_detail_textures = experimental_textures
        || layered_base.is_some()
        || mtl_sub.is_some_and(|m| m.diffuse_tex.is_some());
    let normal_texture_idx = if allow_detail_textures {
        submaterial_normal_idx
            .get(sub.material_id as usize)
            .copied()
            .flatten()
    } else {
        None
    };
    let normal_texture = if allow_detail_textures {
        normal_texture_idx.map(|tex_idx| build_normal_texture(tex_idx, normal_transform))
    } else {
        None
    };

    // A layered paint with no roughness texture has the mean of its gloss texture.
    let layer_gloss = texture_set.and_then(|t| t.layer_gloss.get(sub.material_id as usize)?.as_ref());
    let layer_roughness = layered_base.zip(layer_gloss).and_then(|(layer, gloss)| match gloss.map {
        LayerGlossMap::Picture(_) => None,
        LayerGlossMap::Mean(mean) => {
            let factor = crate::layer_paint::gloss(layer, palette)? * gloss.large_map;
            Some((1.0 - mean * factor).sqrt())
        }
    });
    let (roughness, metallic) = mtl_sub
        .map(|m| (layer_roughness.unwrap_or_else(|| m.roughness()), layered_base.map_or_else(|| material_metallic_factor(m), crate::layer_paint::metallic)))
        .unwrap_or((0.5, 0.0));
    let (roughness, metallic) = if is_relief_shade { (1.0, 0.0) } else { (roughness, metallic) };
    let is_glass = mtl_sub.map(|m| m.is_glass()).unwrap_or(false);

    // The roughness texture of a layered paint has the repeat and the gloss of the game
    // (`layer_gloss`). That of any other material holds the gloss map alone, which can make
    // specular noise, so it is only in the experimental mode; the others have one roughness.
    let roughness_texture = submaterial_roughness_idx
        .get(sub.material_id as usize)
        .copied()
        .flatten()
        .filter(|_| experimental_textures || layered_base.is_some())
        .map(|tex_idx| build_texture_info(tex_idx, roughness_transform));
    let roughness_factor = if roughness_texture.is_some() {
        1.0
    } else {
        roughness
    };

    let emissive_texture_idx = submaterial_emissive_idx
        .get(sub.material_id as usize)
        .copied()
        .flatten();
    let emissive_texture =
        emissive_texture_idx.map(|tex_idx| build_texture_info(tex_idx, emissive_transform));

    let occlusion_texture_idx = submaterial_occlusion_idx
        .get(sub.material_id as usize)
        .copied()
        .flatten();
    let occlusion_texture =
        occlusion_texture_idx.map(|tex_idx| build_occlusion_texture(tex_idx, occlusion_transform));

    let mut emissive = mtl_sub
        .filter(|_| !is_relief_shade)
        .map(|m| m.emissive_factor())
        .unwrap_or([0.0, 0.0, 0.0]);
    if emissive_texture.is_some() && emissive == [0.0, 0.0, 0.0] {
        emissive = [1.0, 1.0, 1.0];
    }
    let emissive_strength = emissive.iter().copied().fold(0.0f32, f32::max);
    let emissive_strength_ext =
        (emissive_strength > 1.0).then(|| json::extensions::material::EmissiveStrength {
            emissive_strength: json::extensions::material::EmissiveStrengthFactor(
                emissive_strength,
            ),
        });
    if emissive_strength > 1.0 {
        emissive = [
            emissive[0] / emissive_strength,
            emissive[1] / emissive_strength,
            emissive[2] / emissive_strength,
        ];
    }

    let transmission_factor = mtl_sub
        .and_then(|material| material.public_param_f32(&["Transmission", "GlassTransmission"]))
        .unwrap_or(if is_glass { 0.96 } else { 0.0 })
        .clamp(0.0, 1.0);
    let ior = mtl_sub
        .and_then(|material| material.public_param_f32(&["IOR", "GlassIOR", "RefractiveIndex"]))
        .unwrap_or(1.5)
        .clamp(1.0, 2.5);
    let thickness_factor = mtl_sub
        .and_then(|material| {
            material.public_param_f32(&["Thickness", "GlassThickness", "RefractionDepth"])
        })
        .unwrap_or(0.02)
        .max(0.0);
    let attenuation_distance = mtl_sub
        .and_then(|material| {
            material.public_param_f32(&["AttenuationDistance", "AbsorptionDistance"])
        })
        .unwrap_or(0.25)
        .max(0.001);
    let attenuation_color = mtl_sub
        .and_then(|material| {
            material.public_param_rgb(&["AbsorptionColor", "AttenuationColor", "TintColor"])
        })
        .or_else(|| palette.map(|palette| palette.glass))
        .unwrap_or([1.0, 1.0, 1.0]);

    let mut mat_extensions = json::extensions::material::Material::default();
    if is_glass {
        mat_extensions.transmission = Some(json::extensions::material::Transmission {
            transmission_factor: json::extensions::material::TransmissionFactor(
                transmission_factor,
            ),
            transmission_texture: None,
            extras: Default::default(),
        });
        mat_extensions.ior = Some(json::extensions::material::Ior {
            ior: json::extensions::material::IndexOfRefraction(ior),
            extras: Default::default(),
        });
        mat_extensions.volume = Some(json::extensions::material::Volume {
            thickness_factor: json::extensions::material::ThicknessFactor(thickness_factor),
            thickness_texture: None,
            attenuation_distance: json::extensions::material::AttenuationDistance(
                attenuation_distance,
            ),
            attenuation_color: json::extensions::material::AttenuationColor(attenuation_color),
            extras: Default::default(),
        });
    }
    mat_extensions.emissive_strength = emissive_strength_ext;
    if layered_base.is_some_and(crate::layer_paint::has_clear_coat) {
        // The game's coat is a mirror. Its F0 is 0.02; glTF fixes 0.04, and the
        // factor stays the game's coat amount.
        mat_extensions.others.insert(
            CLEAR_COAT_EXTENSION.to_string(),
            serde_json::json!({ "clearcoatFactor": 1.0, "clearcoatRoughnessFactor": 0.0 }),
        );
    }
    let mat_extensions = if mat_extensions.transmission.is_some()
        || mat_extensions.ior.is_some()
        || mat_extensions.volume.is_some()
        || mat_extensions.emissive_strength.is_some()
        || !mat_extensions.others.is_empty()
    {
        Some(mat_extensions)
    } else {
        None
    };

    let mat_extras = {
        let mut map = serde_json::Map::new();
        if let Some(m) = mtl_sub {
            if !m.name.is_empty() {
                map.insert("source_name".into(), serde_json::json!(m.name));
            }
            if !m.shader.is_empty() {
                map.insert("shader".into(), serde_json::json!(m.shader));
            }
            if m.diffuse != [1.0, 1.0, 1.0] {
                map.insert("diffuse".into(), serde_json::json!(m.diffuse));
            }
            if m.specular != [0.04, 0.04, 0.04] {
                map.insert("specular".into(), serde_json::json!(m.specular));
            }
            if (m.shininess - 128.0).abs() > f32::EPSILON {
                map.insert("shininess".into(), serde_json::json!(m.shininess));
            }
            if m.emissive != [0.0, 0.0, 0.0] {
                map.insert("emissive".into(), serde_json::json!(m.emissive));
            }
            if m.glow != 0.0 {
                map.insert("glow".into(), serde_json::json!(m.glow));
            }
            if (m.opacity - 1.0).abs() > f32::EPSILON {
                map.insert("opacity".into(), serde_json::json!(m.opacity));
            }
            if !m.surface_type.is_empty() {
                map.insert("surface_type".into(), serde_json::json!(m.surface_type));
            }
            if !m.string_gen_mask.is_empty() {
                map.insert(
                    "string_gen_mask".into(),
                    serde_json::json!(m.string_gen_mask),
                );
            }
            if let Some(ref tex) = m.diffuse_tex {
                map.insert("diffuse_tex".into(), serde_json::json!(tex));
            }
            if let Some(ref tex) = m.normal_tex {
                map.insert("normal_tex".into(), serde_json::json!(tex));
            }
            if m.palette_tint > 0 {
                map.insert("palette_tint".into(), serde_json::json!(m.palette_tint));
            }
            if !m.layers.is_empty() {
                let layers_json: Vec<serde_json::Value> = m
                    .layers
                    .iter()
                    .map(|l| {
                        let mut lm = serde_json::Map::new();
                        if !l.path.is_empty() {
                            lm.insert("path".into(), serde_json::json!(l.path));
                        }
                        if l.tint_color != [1.0, 1.0, 1.0] {
                            lm.insert("tint_color".into(), serde_json::json!(l.tint_color));
                        }
                        if l.palette_tint > 0 {
                            lm.insert("palette_tint".into(), serde_json::json!(l.palette_tint));
                        }
                        if (l.uv_tiling - 1.0).abs() > f32::EPSILON {
                            lm.insert("uv_tiling".into(), serde_json::json!(l.uv_tiling));
                        }
                        serde_json::Value::Object(lm)
                    })
                    .collect();
                map.insert("layers".into(), serde_json::Value::Array(layers_json));
            }

            let decoded_flags = m.decoded_string_gen_mask();
            let semantic_slots = m.semantic_texture_slots();
            let mut semantic = serde_json::Map::new();
            let (activation_state, activation_reason) = if m.is_nodraw {
                ("inactive", "nodraw")
            } else if m.is_decal()
                && base_color_texture_idx.is_none()
                && !preserve_textureless_decal_primitives
            {
                ("inactive", "missing_base_color_texture")
            } else {
                ("active", "visible")
            };
            semantic.insert(
                "shader_family".into(),
                serde_json::json!(m.shader_family_name()),
            );
            semantic.insert("is_hidden".into(), serde_json::json!(m.should_hide()));
            semantic.insert("is_decal".into(), serde_json::json!(m.is_decal()));
            semantic.insert("is_glass".into(), serde_json::json!(m.is_glass()));
            if !bundled_fallbacks.is_empty() {
                semantic.insert(
                    "bundled_fallbacks".into(),
                    serde_json::Value::Array(
                        bundled_fallbacks
                            .iter()
                            .cloned()
                            .map(serde_json::Value::String)
                            .collect(),
                    ),
                );
            }
            semantic.insert(
                "activation_state".into(),
                serde_json::json!({
                    "state": activation_state,
                    "reason": activation_reason,
                }),
            );
            semantic.insert(
                "decoded_string_gen_mask".into(),
                serde_json::json!({
                    "tokens": decoded_flags.tokens,
                    "has_decal": decoded_flags.has_decal,
                    "has_parallax_occlusion_mapping": decoded_flags.has_parallax_occlusion_mapping,
                    "has_stencil_map": decoded_flags.has_stencil_map,
                    "has_iridescence": decoded_flags.has_iridescence,
                    "has_vertex_colors": decoded_flags.has_vertex_colors,
                }),
            );
            if let Some(material_file) = materials {
                if !material_file.material_set.attributes.is_empty()
                    || !material_file.material_set.public_params.is_empty()
                    || !material_file.material_set.child_blocks.is_empty()
                {
                    semantic.insert(
                        "authored_material_set".into(),
                        serde_json::json!({
                            "attributes": authored_attributes_json(&material_file.material_set.attributes),
                            "public_params": raw_public_params_json(&material_file.material_set.public_params),
                            "child_blocks": authored_blocks_json(&material_file.material_set.child_blocks),
                        }),
                    );
                }
            }
            if !m.authored_attributes.is_empty() {
                semantic.insert(
                    "authored_attributes".into(),
                    authored_attributes_json(&m.authored_attributes),
                );
            }
            if !m.public_params.is_empty() {
                semantic.insert(
                    "authored_public_params".into(),
                    raw_public_params_json(&m.public_params),
                );
            }
            if !m.authored_child_blocks.is_empty() {
                semantic.insert(
                    "authored_child_blocks".into(),
                    authored_blocks_json(&m.authored_child_blocks),
                );
            }
            if !semantic_slots.is_empty() {
                let slots_json: Vec<serde_json::Value> = semantic_slots
                    .iter()
                    .map(|binding| {
                        let mut slot_json = serde_json::Map::new();
                        slot_json.insert("slot".into(), serde_json::json!(binding.slot));
                        slot_json.insert("path".into(), serde_json::json!(binding.path));
                        slot_json
                            .insert("is_virtual".into(), serde_json::json!(binding.is_virtual));
                        slot_json.insert("role".into(), serde_json::json!(binding.role.as_str()));
                        if !binding.authored_attributes.is_empty() {
                            slot_json.insert(
                                "authored_attributes".into(),
                                authored_attributes_json(&binding.authored_attributes),
                            );
                        }
                        if !binding.authored_child_blocks.is_empty() {
                            slot_json.insert(
                                "authored_child_blocks".into(),
                                authored_blocks_json(&binding.authored_child_blocks),
                            );
                        }
                        serde_json::Value::Object(slot_json)
                    })
                    .collect();
                semantic.insert("texture_slots".into(), serde_json::Value::Array(slots_json));
            }
            if !m.public_params.is_empty() {
                let mut params = serde_json::Map::new();
                for param in &m.public_params {
                    params.insert(param.name.clone(), string_value_to_json(&param.value));
                }
                semantic.insert("public_params".into(), serde_json::Value::Object(params));
            }
            let mut palette_semantic = serde_json::Map::new();
            if let Some(source_name) = palette.and_then(|palette| palette.source_name.as_ref()) {
                palette_semantic.insert("source_name".into(), serde_json::json!(source_name));
            }
            match m.palette_tint {
                1..=3 => {
                    if let Some(channel_name) = palette_channel_name(m.palette_tint) {
                        palette_semantic.insert(
                            "material_channel".into(),
                            serde_json::json!({
                                "index": m.palette_tint,
                                "name": channel_name,
                            }),
                        );
                    }
                }
                _ if m.is_glass() => {
                    palette_semantic.insert(
                        "material_channel".into(),
                        serde_json::json!({
                            "index": 0,
                            "name": "glass",
                        }),
                    );
                }
                _ => {}
            }
            let resolved_palette_color = palette.and_then(|palette| match m.palette_tint {
                1 => Some(palette.primary),
                2 => Some(palette.secondary),
                3 => Some(palette.tertiary),
                _ if m.is_glass() => Some(palette.glass),
                _ => None,
            });
            if let Some(color) = resolved_palette_color {
                palette_semantic.insert("resolved_color".into(), serde_json::json!(color));
            }
            if let Some(finish) = palette.and_then(|palette| {
                resolved_palette_finish_json(palette, m.palette_tint, m.is_glass())
            }) {
                palette_semantic.insert("resolved_finish".into(), finish);
            }
            let palette_layers: Vec<serde_json::Value> = m
                .layers
                .iter()
                .enumerate()
                .filter_map(|(index, layer)| {
                    let channel_name = palette_channel_name(layer.palette_tint)?;
                    let resolved_color = palette.map(|palette| match layer.palette_tint {
                        1 => palette.primary,
                        2 => palette.secondary,
                        3 => palette.tertiary,
                        _ => unreachable!(),
                    });
                    let mut layer_json = serde_json::Map::new();
                    layer_json.insert("index".into(), serde_json::json!(index));
                    layer_json.insert(
                        "channel".into(),
                        serde_json::json!({
                            "index": layer.palette_tint,
                            "name": channel_name,
                        }),
                    );
                    if let Some(color) = resolved_color {
                        layer_json.insert("resolved_color".into(), serde_json::json!(color));
                    }
                    if let Some(finish) = palette.and_then(|palette| {
                        resolved_palette_finish_json(palette, layer.palette_tint, false)
                    }) {
                        layer_json.insert("resolved_finish".into(), finish);
                    }
                    Some(serde_json::Value::Object(layer_json))
                })
                .collect();
            if !palette_layers.is_empty() {
                palette_semantic.insert("layers".into(), serde_json::Value::Array(palette_layers));
            }
            if !palette_semantic.is_empty() {
                semantic.insert(
                    "palette".into(),
                    serde_json::Value::Object(palette_semantic),
                );
            }

            let mut material_set_identity = serde_json::Map::new();
            if let Some(source_path) = materials.and_then(|mtl| mtl.source_path.as_ref()) {
                material_set_identity.insert("source_path".into(), serde_json::json!(source_path));
                if let Some(file_name) = source_path.rsplit(['\\', '/']).next() {
                    material_set_identity.insert(
                        "source_stem".into(),
                        serde_json::json!(file_name.strip_suffix(".mtl").unwrap_or(file_name)),
                    );
                }
            }
            material_set_identity.insert(
                "submaterial_index".into(),
                serde_json::json!(sub.source_material_id.unwrap_or(sub.material_id)),
            );
            if !m.name.is_empty() {
                material_set_identity.insert("submaterial_name".into(), serde_json::json!(m.name));
            }
            if let Some(slot_name) = sub.material_name.as_ref() {
                material_set_identity.insert("slot_name".into(), serde_json::json!(slot_name));
            }
            if !material_set_identity.is_empty() {
                semantic.insert(
                    "material_set_identity".into(),
                    serde_json::Value::Object(material_set_identity),
                );
            }
            if let Some(paint_override) = materials.and_then(|mtl| mtl.paint_override.as_ref()) {
                semantic.insert(
                    "paint_override".into(),
                    serde_json::json!({
                        "paint_item_name": paint_override.paint_item_name,
                        "subgeometry_tag": paint_override.subgeometry_tag,
                        "subgeometry_index": paint_override.subgeometry_index,
                        "material_path": paint_override.material_path,
                    }),
                );
            }
            if !m.layers.is_empty() {
                let manifest: Vec<serde_json::Value> = m
                    .layers
                    .iter()
                    .enumerate()
                    .map(|(index, layer)| {
                        let snapshot = layer.snapshot.as_ref().map(|snapshot| serde_json::json!({
                            "shader": snapshot.shader,
                            "diffuse": snapshot.diffuse,
                            "specular": snapshot.specular,
                            "shininess": snapshot.shininess,
                            "wear_specular_color": snapshot.wear_specular_color,
                            "wear_glossiness": snapshot.wear_glossiness,
                            "surface_type": snapshot.surface_type,
                            "metallic": snapshot.metallic,
                        }));
                        let resolved_material = layer
                            .resolved_material
                            .as_ref()
                            .map(resolved_layer_material_json);
                        serde_json::json!({
                            "index": index,
                            "name": layer.name,
                            "path": layer.path,
                            "submaterial_name": layer.sub_material,
                            "resolved_material": resolved_material,
                            "authored_attributes": authored_attributes_json(&layer.authored_attributes),
                            "authored_child_blocks": authored_blocks_json(&layer.authored_child_blocks),
                            "tint_color": layer.tint_color,
                            "wear_tint": layer.wear_tint,
                            "palette_tint": layer.palette_tint,
                            "gloss_mult": layer.gloss_mult,
                            "wear_gloss": layer.wear_gloss,
                            "uv_tiling": layer.uv_tiling,
                            "height_bias": layer.height_bias,
                            "height_scale": layer.height_scale,
                            "layer_snapshot": snapshot,
                        })
                    })
                    .collect();
                semantic.insert("layer_manifest".into(), serde_json::Value::Array(manifest));
            }
            map.insert("semantic".into(), serde_json::Value::Object(semantic));
        }
        if map.is_empty() {
            None
        } else {
            map_to_raw_value(map).map(Into::into)
        }
    };

    let material = json::Material {
        pbr_metallic_roughness: json::material::PbrMetallicRoughness {
            base_color_factor: json::material::PbrBaseColorFactor(base_color_factor),
            metallic_factor: json::material::StrengthFactor(metallic),
            roughness_factor: json::material::StrengthFactor(roughness_factor),
            base_color_texture,
            metallic_roughness_texture: roughness_texture,
            extensions: None,
            extras: Default::default(),
        },
        name: mat_name,
        alpha_cutoff,
        alpha_mode: Checked::Valid(alpha_mode),
        double_sided,
        normal_texture,
        occlusion_texture,
        emissive_texture,
        emissive_factor: json::material::EmissiveFactor(emissive),
        extensions: mat_extensions,
        extras: mat_extras,
    };

    let identity = MaterialIdentity {
        material_json: serde_json::to_string(&material)
            .unwrap_or_else(|_| format!("{:?}", material)),
    };

    BuiltMaterial { material, identity }
}

// ── Assembled-path helpers ──────────────────────────────────────────────────

/// Hash-based texture dedup.
/// Uses DefaultHasher over (len, first_64_bytes, last_64_bytes) for low-collision keys.
fn hash_texture_bytes(bytes: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::hash::DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

impl GlbBuilder {
    /// The roughness texture of a layered paint with the palette of this instance.
    fn pack_layer_roughness(
        &mut self,
        layer: &crate::mtl::MatLayer,
        gloss: &[u8],
        large_map: f32,
        palette: Option<&crate::mtl::TintPalette>,
    ) -> Option<TextureRegion> {
        let factor = crate::layer_paint::gloss(layer, palette)? * large_map;
        let picture = PackedTextureKey { byte_len: gloss.len(), content_hash: hash_texture_bytes(gloss) };
        let key = (picture, factor.to_bits());
        if let Some(&region) = self.layer_roughness_cache.get(&key) {
            return region;
        }
        let png = super::layer_gloss::roughness_png(gloss, factor);
        let region = pack_texture_deduped(png.as_deref(), &mut self.bin, &mut self.tex_cache);
        self.layer_roughness_cache.insert(key, region);
        region
    }
}

fn pack_texture_deduped(
    png_bytes: Option<&[u8]>,
    bin: &mut Vec<u8>,
    cache: &mut TexCache,
) -> Option<TextureRegion> {
    let png = png_bytes?;
    let key = PackedTextureKey {
        byte_len: png.len(),
        content_hash: hash_texture_bytes(png),
    };

    if let Some(&cached) = cache.get(&key) {
        return Some(cached);
    }

    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let offset = bin.len();
    bin.extend_from_slice(png);
    let region = TextureRegion {
        offset,
        len: png.len(),
    };
    cache.insert(key, region);
    Some(region)
}
