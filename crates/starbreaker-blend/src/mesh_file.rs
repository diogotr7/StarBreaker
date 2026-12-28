//! A mesh datablock of a `.blend` file as arrays, and back: [`StoredMesh`].
//!
//! [`StoredMesh::read`] takes a mesh from a mesh asset of the exporter, and [`StoredMesh::write`] writes a
//! changed copy of it into another file, as `Mesh.copy()` of a linked mesh does: the settings of the
//! datablock, the vertex groups, the materials and the custom properties stay. The caller gives the
//! addresses of the materials ([`StoredMesh::materials`] has their names) and the custom properties
//! ([`StoredMesh::int_properties`]). [`StoredMesh::new_like`] is a new datablock for a mesh that was
//! cut from another one.
//!
//! It knows the attributes that the exporter writes. Another one is an error, never left out.

use std::collections::{HashMap, HashSet};

use zerocopy::IntoBytes;

use crate::blender_bmesh::{Layer, VertexGroups};
use crate::dna::Record;
use crate::reader::{cstr, i16_at, i32_at, ptr_at, Block, BlendFile};
use crate::relief_hosts::Mesh;
use crate::{
    build_attribute, build_attribute_array, build_bdeformgroup, build_custom_data_layer_mdeformvert, build_mat_ptr_array_from_ptrs,
    build_mdeformvert_array, build_mdeformweight_array, dna::layout, write_block, write_id_name, write_idprop_blocks, IdPropValue, Properties, PtrAlloc,
    ATTR_DOMAIN_CORNER, ATTR_DOMAIN_EDGE, ATTR_DOMAIN_FACE, ATTR_DOMAIN_POINT, ATTR_TYPE_BYTE_COLOR, ATTR_TYPE_FLOAT2, ATTR_TYPE_FLOAT3,
    ATTR_TYPE_FLOAT_COLOR, ATTR_TYPE_INT, ATTR_TYPE_INT16_2D, ATTR_TYPE_INT32_2D, IDP_ARRAY, IDP_INT, SDNA_IDX_ATTRIBUTE,
    SDNA_IDX_ATTRIBUTE_ARRAY, SDNA_IDX_BDEFORMGROUP, SDNA_IDX_CUSTOM_DATA_LAYER, SDNA_IDX_MDEFORMVERT,
};

const ATTR_TYPE_BOOL: i16 = 0;
const ATTR_TYPE_FLOAT: i16 = 5;
const POSITION: &str = "position";
const EDGE_VERTS: &str = ".edge_verts";
const CORNER_VERT: &str = ".corner_vert";
const CORNER_EDGE: &str = ".corner_edge";
const MATERIAL_INDEX: &str = "material_index";
const SHARP_FACE: &str = "sharp_face";
const SHARP_EDGE: &str = "sharp_edge";
const UV_SEAM: &str = "uv_seam";

/// A mesh datablock.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredMesh {
    pub name: String,
    pub mesh: Mesh,
    /// The names of `mesh.arrays.edge_layers` and `mesh.arrays.face_layers`.
    edge_names: Vec<String>,
    face_names: Vec<String>,
    /// The vertex groups by their number.
    pub group_names: Vec<String>,
    /// The name of the material in each slot of the mesh; `None` for an empty slot.
    pub materials: Vec<Option<String>>,
    /// The custom properties: whole numbers and lists of them.
    pub int_properties: Vec<(String, IdPropValue)>,
    /// The bytes of the `Mesh` block, for its settings.
    block: Vec<u8>,
    active_uv: Option<String>,
    default_uv: Option<String>,
    active_color: Option<String>,
    default_color: Option<String>,
}

fn rows<const N: usize, const W: usize, T: Copy + Default>(data: &[u8], read: fn([u8; N]) -> T) -> Vec<[T; W]> {
    let row = |row: &[u8]| std::array::from_fn(|i| read(row[N * i..N * (i + 1)].try_into().expect("N bytes")));
    data.chunks_exact(N * W).map(row).collect()
}

fn single<const N: usize, T: Copy + Default>(data: &[u8], read: fn([u8; N]) -> T) -> Vec<T> {
    data.chunks_exact(N).map(|bytes| read(bytes.try_into().expect("N bytes"))).collect()
}

fn flags(data: &[u8]) -> Vec<bool> {
    data.iter().map(|&byte| byte != 0).collect()
}

// The arrays of a file are little-endian, and go to it as they are in memory.
const _: () = assert!(cfg!(target_endian = "little"));

fn layer_from(kind: i16, data: &[u8]) -> Option<Layer> {
    Some(match kind {
        ATTR_TYPE_FLOAT => Layer::Float(single(data, f32::from_le_bytes)),
        ATTR_TYPE_FLOAT2 => Layer::Float2(rows(data, f32::from_le_bytes)),
        ATTR_TYPE_FLOAT3 => Layer::Float3(rows(data, f32::from_le_bytes)),
        ATTR_TYPE_FLOAT_COLOR => Layer::FloatColor(rows(data, f32::from_le_bytes)),
        ATTR_TYPE_BYTE_COLOR => Layer::ByteColor(rows(data, u8::from_le_bytes)),
        ATTR_TYPE_INT16_2D => Layer::Short2(rows(data, i16::from_le_bytes)),
        ATTR_TYPE_INT => Layer::Int(single(data, i32::from_le_bytes)),
        ATTR_TYPE_BOOL => Layer::Bool(flags(data)),
        _ => return None,
    })
}

fn layer_data(layer: &Layer) -> (i16, &[u8]) {
    match layer {
        Layer::Float(values) => (ATTR_TYPE_FLOAT, values.as_bytes()),
        Layer::Float2(values) => (ATTR_TYPE_FLOAT2, values.as_bytes()),
        Layer::Float3(values) => (ATTR_TYPE_FLOAT3, values.as_bytes()),
        Layer::FloatColor(values) => (ATTR_TYPE_FLOAT_COLOR, values.as_bytes()),
        Layer::ByteColor(values) => (ATTR_TYPE_BYTE_COLOR, values.as_bytes()),
        Layer::Short2(values) => (ATTR_TYPE_INT16_2D, values.as_bytes()),
        Layer::Int(values) => (ATTR_TYPE_INT, values.as_bytes()),
        Layer::Bool(values) => (ATTR_TYPE_BOOL, values.as_bytes()),
    }
}

impl StoredMesh {
    /// The mesh `name` of `file`.
    pub fn read(file: &BlendFile, name: &str) -> Result<Self, String> {
        let block = file.ids(b"ME").find(|mesh| mesh.id_name() == name).ok_or_else(|| format!("there is no mesh {name}"))?;
        Self::from_block(file, &block).map_err(|error| format!("mesh {name}: {error}"))
    }

    /// The mesh with the address `ptr`.
    pub fn read_at(file: &BlendFile, ptr: u64) -> Result<Self, String> {
        let block = file.block(ptr).filter(|block| &block.code == b"ME\0\0").ok_or_else(|| format!("there is no mesh at {ptr:#x}"))?;
        Self::from_block(file, &block).map_err(|error| format!("mesh {}: {error}", block.id_name()))
    }

    fn from_block(file: &BlendFile, block: &Block) -> Result<Self, String> {
        let data = block.data;
        let field = |path: &str| layout("Mesh").offset(path);
        let text = |ptr: u64| file.block(ptr).map(|block| cstr(block.data, 0, block.data.len()).to_string());
        let mut stored = Self {
            name: block.id_name().to_string(),
            mesh: Mesh::default(),
            edge_names: Vec::new(),
            face_names: Vec::new(),
            group_names: file.list(data, field("vertex_group_names")).iter().map(|group| cstr(group.data, 16, 64).to_string()).collect(),
            materials: Vec::new(),
            int_properties: int_properties(file, ptr_at(data, crate::ID_PROPERTIES_OFFSET))?,
            block: data.to_vec(),
            active_uv: text(ptr_at(data, field("active_uv_map_attribute"))),
            default_uv: text(ptr_at(data, field("default_uv_map_attribute"))),
            active_color: text(ptr_at(data, field("active_color_attribute"))),
            default_color: text(ptr_at(data, field("default_color_attribute"))),
        };
        let slots = usize::try_from(i16_at(data, field("totcol"))).map_err(|_| "a negative number of slots")?;
        let pointers = file.ptr_array(ptr_at(data, field("mat")));
        if pointers.len() < slots {
            return Err("it has no material list".into());
        }
        stored.materials = pointers[..slots].iter().map(|&ptr| file.block(ptr).map(|material| material.id_name().to_string())).collect();

        let count = |path: &str| usize::try_from(i32_at(data, field(path))).map_err(|_| format!("a negative {path}"));
        let (points, edges, faces, corners) = (count("totvert")?, count("totedge")?, count("totpoly")?, count("totloop")?);
        let arrays = &mut stored.mesh.arrays;
        arrays.face_offsets = match file.block(ptr_at(data, field("poly_offset_indices"))) {
            Some(offsets) => single(offsets.data, i32::from_le_bytes),
            None if faces == 0 => vec![0],
            None => return Err("it has no faces".into()),
        };
        if count("attribute_storage.dna_attributes_num")? > 0 {
            let heads = file.block(ptr_at(data, field("attribute_storage.dna_attributes"))).ok_or("it has no attributes")?;
            for head in heads.data.chunks_exact(crate::ATTRIBUTE_SIZE) {
                let name = text(ptr_at(head, 0)).ok_or("an attribute has no name")?;
                let (kind, domain) = (i16_at(head, 8), head[10]);
                let array = file.block(ptr_at(head, 16)).ok_or_else(|| format!("attribute {name} has no array"))?;
                let values = file.block(ptr_at(array.data, 0)).map_or(&[][..], |values| values.data);
                let arrays = &mut stored.mesh.arrays;
                match &*name {
                    POSITION => arrays.positions = rows(values, f32::from_le_bytes),
                    EDGE_VERTS => arrays.edges = rows(values, u32::from_le_bytes),
                    CORNER_VERT => arrays.corner_verts = single(values, u32::from_le_bytes),
                    CORNER_EDGE => arrays.corner_edges = single(values, u32::from_le_bytes),
                    MATERIAL_INDEX => arrays.material_index = single(values, i32::from_le_bytes),
                    SHARP_FACE => arrays.sharp_face = flags(values),
                    SHARP_EDGE => arrays.sharp_edge = flags(values),
                    UV_SEAM => arrays.uv_seam = flags(values),
                    _ => {
                        let layer = layer_from(kind, values).ok_or_else(|| format!("attribute {name} has the unknown type {kind}"))?;
                        let (names, layers, wanted) = match domain {
                            ATTR_DOMAIN_POINT => (&mut stored.mesh.vert_names, &mut arrays.vert_layers, points),
                            ATTR_DOMAIN_EDGE => (&mut stored.edge_names, &mut arrays.edge_layers, edges),
                            ATTR_DOMAIN_FACE => (&mut stored.face_names, &mut arrays.face_layers, faces),
                            ATTR_DOMAIN_CORNER => (&mut stored.mesh.corner_names, &mut arrays.corner_layers, corners),
                            _ => return Err(format!("attribute {name} has the unknown domain {domain}")),
                        };
                        if layer.len() != wanted {
                            return Err(format!("attribute {name} has {} values, not {wanted}", layer.len()));
                        }
                        names.push(name);
                        layers.push(layer);
                    }
                }
            }
        }
        let arrays = &mut stored.mesh.arrays;
        let sizes = [(arrays.positions.len(), points), (arrays.edges.len(), edges), (arrays.corner_verts.len(), corners), (arrays.corner_edges.len(), corners), (arrays.face_offsets.len(), faces + 1)];
        if sizes.iter().any(|(have, wanted)| have != wanted) {
            return Err("its arrays do not fit its counts".into());
        }
        arrays.vertex_groups = vertex_groups(file, data, points)?;
        Ok(stored)
    }

    /// The names of the face layers.
    pub fn face_names(&self) -> &[String] {
        &self.face_names
    }

    /// A new datablock for `mesh`, whose layers come from this one. `block`: the `Mesh` block of a new
    /// mesh. It shows the UV map and the colours that this one shows. Where this one names none, it
    /// shows the first ones, as Blender does when a script adds the layers.
    pub fn new_like(&self, block: Record, mesh: &Mesh, face_names: Vec<String>) -> Self {
        let [active_uv, default_uv, active_color, default_color] = self.shown_layers(mesh);
        Self {
            name: self.name.clone(),
            mesh: Mesh::default(),
            edge_names: Vec::new(),
            face_names,
            group_names: Vec::new(),
            materials: Vec::new(),
            int_properties: Vec::new(),
            block: block.into_bytes(),
            active_uv,
            default_uv,
            active_color,
            default_color,
        }
    }

    /// The layers that a new datablock for `mesh` shows: the active and the default UV map, then the colours.
    pub fn shown_layers(&self, mesh: &Mesh) -> [Option<String>; 4] {
        let first = |is: fn(&Layer) -> bool| {
            let points = mesh.vert_names.iter().zip(&mesh.arrays.vert_layers);
            let mut layers = points.chain(mesh.corner_names.iter().zip(&mesh.arrays.corner_layers));
            layers.find(|(_, layer)| is(layer)).map(|(name, _)| name.clone())
        };
        let is_there = |name: &&String| mesh.corner_names.contains(name) || mesh.vert_names.contains(name);
        let shown = |own: &Option<String>, first: &Option<String>| own.as_ref().filter(is_there).cloned().or_else(|| first.clone());
        let uv = first(|layer| matches!(layer, Layer::Float2(_)));
        let color = first(|layer| matches!(layer, Layer::ByteColor(_) | Layer::FloatColor(_)));
        [shown(&self.active_uv, &uv), shown(&self.default_uv, &uv), shown(&self.active_color, &color), shown(&self.default_color, &color)]
    }

    /// Write the datablock at `ptr` with the name `name` and the arrays of `mesh`, which came from this
    /// one. `materials`: the address of the material in each slot, 0 for none.
    pub fn write<'a>(&self, out: &mut dyn crate::BlendSink, ptrs: &mut PtrAlloc, ptr: u64, name: &str, mesh: &'a Mesh, materials: &[u64], properties: &Properties) -> Result<(), String> {
        let arrays = &mesh.arrays;
        let mut attributes = Vec::new();
        let mut add = |name: &str, kind: i16, domain: u8, size: usize, data: &'a [u8]| {
            attributes.push((name.to_string(), kind, domain, size, data));
        };
        add(POSITION, ATTR_TYPE_FLOAT3, ATTR_DOMAIN_POINT, arrays.positions.len(), arrays.positions.as_bytes());
        add(EDGE_VERTS, ATTR_TYPE_INT32_2D, ATTR_DOMAIN_EDGE, arrays.edges.len(), arrays.edges.as_bytes());
        add(CORNER_VERT, ATTR_TYPE_INT, ATTR_DOMAIN_CORNER, arrays.corner_verts.len(), arrays.corner_verts.as_bytes());
        add(CORNER_EDGE, ATTR_TYPE_INT, ATTR_DOMAIN_CORNER, arrays.corner_edges.len(), arrays.corner_edges.as_bytes());
        if !arrays.material_index.is_empty() {
            add(MATERIAL_INDEX, ATTR_TYPE_INT, ATTR_DOMAIN_FACE, arrays.material_index.len(), arrays.material_index.as_bytes());
        }
        for (name, domain, values) in
            [(SHARP_FACE, ATTR_DOMAIN_FACE, &arrays.sharp_face), (SHARP_EDGE, ATTR_DOMAIN_EDGE, &arrays.sharp_edge), (UV_SEAM, ATTR_DOMAIN_EDGE, &arrays.uv_seam)]
        {
            if !values.is_empty() {
                add(name, ATTR_TYPE_BOOL, domain, values.len(), values.as_bytes());
            }
        }
        for (domain, names, layers) in [
            (ATTR_DOMAIN_POINT, &mesh.vert_names, &arrays.vert_layers),
            (ATTR_DOMAIN_EDGE, &self.edge_names, &arrays.edge_layers),
            (ATTR_DOMAIN_FACE, &self.face_names, &arrays.face_layers),
            (ATTR_DOMAIN_CORNER, &mesh.corner_names, &arrays.corner_layers),
        ] {
            if names.len() != layers.len() {
                return Err(format!("mesh {name}: {} names for {} attributes", names.len(), layers.len()));
            }
            for (name, layer) in names.iter().zip(layers) {
                let (kind, data) = layer_data(layer);
                add(name, kind, domain, layer.len(), data);
            }
        }

        let mut heads: Vec<[u64; 3]> = attributes.iter().map(|_| std::array::from_fn(|_| ptrs.alloc())).collect();
        // Equal arrays are in the file once. Blender shares them again in RAM, but only inside one datablock.
        // Sort indices by kind and byte length, then by original order to keep the first pointer.
        let mut by_kind_and_len: Vec<_> = attributes
            .iter()
            .enumerate()
            .filter(|(_, (.., data))| !data.is_empty())
            .map(|(index, (_, kind, _, _, data))| ((*kind, data.len()), index))
            .collect();
        by_kind_and_len.sort_unstable();
        // A pair needs one comparison. Hash larger groups to avoid all-pairs byte comparisons.
        for group in by_kind_and_len.chunk_by(|a, b| a.0 == b.0) {
            match group {
                [_, _, _, ..] => {
                    let mut first_with: HashMap<&[u8], u64> = HashMap::new();
                    for &(_, index) in group {
                        heads[index][2] = *first_with.entry(attributes[index].4).or_insert(heads[index][2]);
                    }
                }
                [(_, first), (_, second)] if attributes[*first].4 == attributes[*second].4 => {
                    heads[*second][2] = heads[*first][2];
                }
                _ => {}
            }
        }
        let mut written = HashSet::new();
        let (heads_ptr, offsets_ptr) = (ptrs.alloc(), ptrs.alloc());
        let materials_ptr = if materials.is_empty() { 0 } else { ptrs.alloc() };
        let name_ptr = |ptrs: &mut PtrAlloc, name: &Option<String>| if name.is_some() { ptrs.alloc() } else { 0 };
        let (active_uv_ptr, default_uv_ptr) = (name_ptr(ptrs, &self.active_uv), name_ptr(ptrs, &self.default_uv));
        let (active_color_ptr, default_color_ptr) = (name_ptr(ptrs, &self.active_color), name_ptr(ptrs, &self.default_color));
        let group_ptrs: Vec<u64> = self.group_names.iter().map(|_| ptrs.alloc()).collect();
        let weights = arrays.vertex_groups.as_ref().map(|groups| {
            let of_vertex: Vec<u64> = groups.iter().map(|groups| if groups.is_empty() { 0 } else { ptrs.alloc() }).collect();
            (groups, of_vertex, ptrs.alloc(), ptrs.alloc())
        });

        let faces = arrays.face_offsets.len() - 1;
        let whole = |count: usize| i32::try_from(count).map_err(|_| format!("mesh {name} is too large"));
        let mut data = self.block.clone();
        write_id_name(&mut data, "ME", name);
        let mut block = Record::from_bytes("Mesh", data);
        block
            .ptr("id.properties", properties.root_ptr())
            .ptr("id.lib", 0)
            .i32("totvert", whole(arrays.positions.len())?)
            .i32("totedge", whole(arrays.edges.len())?)
            .i32("totpoly", whole(faces)?)
            .i32("totloop", whole(arrays.corner_verts.len())?)
            .ptr("mat", materials_ptr)
            .i16("totcol", i16::try_from(materials.len()).map_err(|_| format!("mesh {name} has too many slots"))?)
            .ptr("poly_offset_indices", if faces == 0 { 0 } else { offsets_ptr })
            .ptr("attribute_storage.dna_attributes", heads_ptr)
            .i32("attribute_storage.dna_attributes_num", whole(attributes.len())?)
            .ptr("active_uv_map_attribute", active_uv_ptr)
            .ptr("default_uv_map_attribute", default_uv_ptr)
            .ptr("active_color_attribute", active_color_ptr)
            .ptr("default_color_attribute", default_color_ptr)
            .list("vertex_group_names", &group_ptrs)
            .ptr("vdata.layers", weights.as_ref().map_or(0, |(.., layer)| *layer))
            .write(out, b"ME\0\0", ptr);
        if let Some(blocks) = properties.blocks() {
            write_idprop_blocks(out, blocks);
        }
        if materials_ptr != 0 {
            write_block(out, b"DATA", 0, materials_ptr, 1, &build_mat_ptr_array_from_ptrs(materials));
        }
        let table: Vec<u8> =
            attributes.iter().zip(&heads).flat_map(|((_, kind, domain, ..), [name, array, _])| build_attribute(*name, *kind, *domain, *array)).collect();
        write_block(out, b"DATA", SDNA_IDX_ATTRIBUTE, heads_ptr, attributes.len() as u32, &table);
        for ((name, _, _, size, data), [name_ptr, array_ptr, raw_ptr]) in attributes.iter().zip(&heads) {
            write_text(out, *name_ptr, name);
            write_block(out, b"DATA", SDNA_IDX_ATTRIBUTE_ARRAY, *array_ptr, 1, &build_attribute_array(*raw_ptr, *size as i64));
            if written.insert(*raw_ptr) {
                write_block(out, b"DATA", 0, *raw_ptr, 1, data);
            }
        }
        for (ptr, name) in [
            (active_uv_ptr, &self.active_uv),
            (default_uv_ptr, &self.default_uv),
            (active_color_ptr, &self.active_color),
            (default_color_ptr, &self.default_color),
        ] {
            if let Some(name) = name {
                write_text(out, ptr, name);
            }
        }
        if faces > 0 {
            write_block(out, b"DATA", 0, offsets_ptr, 1, arrays.face_offsets.as_bytes());
        }
        for (index, name) in self.group_names.iter().enumerate() {
            let next = group_ptrs.get(index + 1).copied().unwrap_or(0);
            let previous = index.checked_sub(1).map_or(0, |index| group_ptrs[index]);
            write_block(out, b"DATA", SDNA_IDX_BDEFORMGROUP, group_ptrs[index], 1, &build_bdeformgroup(name, next, previous));
        }
        if let Some((groups, of_vertex, verts_ptr, layer_ptr)) = weights {
            let verts: Vec<_> = groups.iter().zip(&of_vertex).map(|(groups, ptr)| (*ptr, groups.len() as u32)).collect();
            // It points at the weights, and a file of its own (`datablock_file`) finds pointers by the struct number.
            write_block(out, b"DATA", SDNA_IDX_CUSTOM_DATA_LAYER, layer_ptr, 1, &build_custom_data_layer_mdeformvert(verts_ptr));
            write_block(out, b"DATA", SDNA_IDX_MDEFORMVERT, verts_ptr, verts.len() as u32, &build_mdeformvert_array(&verts));
            for (groups, ptr) in groups.iter().zip(of_vertex).filter(|(_, ptr)| *ptr != 0) {
                write_block(out, b"DATA", 0, ptr, 1, &build_mdeformweight_array(groups));
            }
        }
        Ok(())
    }
}

fn write_text(out: &mut dyn crate::BlendSink, ptr: u64, text: &str) {
    write_block(out, b"DATA", 0, ptr, 1, format!("{text}\0").as_bytes());
}

fn vertex_groups(file: &BlendFile, mesh: &[u8], points: usize) -> Result<Option<Vec<VertexGroups>>, String> {
    let layer = file.block(ptr_at(mesh, layout("Mesh").offset("vdata.layers")));
    let Some(verts) = layer.and_then(|layer| file.block(ptr_at(layer.data, 96))) else { return Ok(None) };
    let of_vertex = |vert: &[u8]| {
        let count = usize::try_from(i32_at(vert, 8)).ok()?;
        if count == 0 {
            return Some(VertexGroups::default());
        }
        let weights = file.block(ptr_at(vert, 0))?.data.get(..count * crate::MDEFORMWEIGHT_SIZE)?;
        Some(weights.chunks_exact(crate::MDEFORMWEIGHT_SIZE).map(|weight| (i32_at(weight, 0) as u32, crate::reader::f32_at(weight, 4))).collect())
    };
    let groups: Option<Vec<VertexGroups>> = verts.data.chunks_exact(crate::MDEFORMVERT_SIZE).map(of_vertex).collect();
    groups.filter(|groups| groups.len() == points).map(Some).ok_or_else(|| "its vertex groups are damaged".into())
}

/// The custom properties at `root`. Offsets: `build_idproperty`.
fn int_properties(file: &BlendFile, root: u64) -> Result<Vec<(String, IdPropValue)>, String> {
    let Some(root) = file.block(root) else { return Ok(Vec::new()) };
    file.list(root.data, 96)
        .iter()
        .map(|property| {
            let name = cstr(property.data, 20, 64).to_string();
            let value = match property.data[16] {
                IDP_INT => Some(IdPropValue::Int(i32_at(property.data, 120))),
                IDP_ARRAY if property.data[17] == IDP_INT => {
                    let count = usize::try_from(i32_at(property.data, 128)).ok();
                    let values = file.block(ptr_at(property.data, 88)).map(|values| single(values.data, i32::from_le_bytes)).unwrap_or_default();
                    count.and_then(|count| values.get(..count).map(<[i32]>::to_vec)).map(IdPropValue::IntArray)
                }
                _ => None,
            };
            value.map(|value| (name.clone(), value)).ok_or_else(|| format!("the custom property {name} is no whole number"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BLEND_MAGIC;

    /// Blender reads a shared array again as one (`blo_read_shared_impl`), but only of the same datablock.
    #[test]
    fn mesh_arrays_share_only_the_first_pointer_of_the_same_kind_and_bytes() {
        let mut mesh = Mesh::default();
        mesh.arrays.positions = vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        mesh.arrays.edges = vec![[0, 1], [1, 2], [2, 0]];
        mesh.arrays.corner_verts = vec![0, 1, 2];
        mesh.arrays.corner_edges = vec![0, 1, 2];
        mesh.arrays.face_offsets = vec![0, 3];
        mesh.arrays.sharp_edge = vec![true, false, true];
        mesh.arrays.uv_seam = mesh.arrays.sharp_edge.clone();
        mesh.vert_names = vec!["other integers".into(), "same bytes as corners".into()];
        mesh.arrays.vert_layers = vec![
            Layer::Int(vec![2, 1, 0]),
            Layer::Float([0, 1, 2].map(f32::from_bits).to_vec()),
        ];
        let empty = StoredMesh {
            name: String::new(), mesh: Mesh::default(), edge_names: Vec::new(), face_names: Vec::new(), group_names: Vec::new(), materials: Vec::new(),
            int_properties: Vec::new(), block: vec![0; layout("Mesh").size], active_uv: None, default_uv: None, active_color: None, default_color: None,
        };
        let (mut out, mut ptrs) = (BLEND_MAGIC.to_vec(), PtrAlloc::new(0x1000));
        let ptr = ptrs.alloc();
        empty.write(&mut out, &mut ptrs, ptr, "one", &mesh, &[], &Properties::default()).unwrap();
        let file = BlendFile::parse(&out).unwrap();
        assert_eq!(StoredMesh::read(&file, "one").unwrap().mesh, mesh);
        // The original allocation order reserves three pointers for every attribute,
        // even when its raw data is shared.
        let mut expected_ptrs = PtrAlloc::new(ptr);
        expected_ptrs.alloc();
        let heads: [[u64; 3]; 8] = std::array::from_fn(|_| std::array::from_fn(|_| expected_ptrs.alloc()));
        let (table_ptr, offsets_ptr) = (expected_ptrs.alloc(), expected_ptrs.alloc());
        let first_raw = [0, 1, 2, 2, 4, 4, 6, 7];

        let table = file.block(table_ptr).unwrap();
        assert_eq!(table.sdna, SDNA_IDX_ATTRIBUTE);
        assert_eq!(table.data.len(), heads.len() * crate::ATTRIBUTE_SIZE);
        let mut block_order = vec![ptr, table_ptr];
        let attributes = table.data.chunks_exact(crate::ATTRIBUTE_SIZE);
        for (index, (attribute, &[name_ptr, array_ptr, raw_ptr])) in attributes.zip(&heads).enumerate() {
            assert_eq!(ptr_at(attribute, 0), name_ptr);
            assert_eq!(ptr_at(attribute, 16), array_ptr);
            let first = first_raw[index];
            assert_eq!(ptr_at(file.block(array_ptr).unwrap().data, 0), heads[first][2]);
            block_order.extend([name_ptr, array_ptr]);
            if first == index {
                block_order.push(raw_ptr);
            }
        }
        block_order.push(offsets_ptr);
        assert_eq!(file.blocks().map(|block| block.old_ptr).collect::<Vec<_>>(), block_order);
        assert_eq!(ptrs.alloc(), expected_ptrs.alloc());
    }
}
