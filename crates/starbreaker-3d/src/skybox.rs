//! Bakes a Skybox OC's placed DistanceNebula brushes into a decomposed world asset.
//!
//! Container manifests supply the placement. The ALE places the brushes (one
//! closed box for Nyx and Pyro, many translucent cards for Stanton); `brush`
//! loads their CGFs and surface UVs. The authored material and DDS supply the
//! linear radiance (`texture`). `bake` composites the front faces of every
//! direction back to front as the engine blends them (`sampling`). `star` reads the system star light; `systems` finds
//! and indexes every system sky; `body` places a planet or moon.

mod body;
mod brush;
mod sampling;
mod star;
mod systems;
mod texture;

pub use star::{StarLight, parse_star, system_star};
pub(crate) use body::body_placement;
pub use star::brightness_at;
pub(crate) use star::{container_star, curve_covers, linear_color};
pub(crate) use systems::system_sky;
pub use systems::{SKYBOX_INDEX, export_system_skyboxes, system_name, system_skyboxes};

use std::collections::BTreeMap;

use glam::{DMat4, Vec3};
use quick_xml::Reader;
use quick_xml::events::Event;
use rayon::prelude::*;
use starbreaker_chunks::{ChunkFile, known_types::crch};
use starbreaker_p4k::{MappedP4k, P4kArchive};

use crate::decomposed::{OutputFiles, insert_binary_file, normalize_source_path, replace_extension};
use crate::pipeline::{datacore_path_to_p4k, load_mtl_with_reason};
use crate::socpak::{normalize_socpak_filter_key, normalize_socpak_path, read_child_socpak_refs};
use crate::{Error, IncludedObjects};
use brush::{BrushMesh, distance_to_bounds};
use sampling::{MeshSampler, equirect_direction};
use texture::FaceTexture;

const WIDTH: u32 = 4096;
const HEIGHT: u32 = 2048;

pub(crate) fn is_skybox(p4k: &MappedP4k, path: &str) -> Result<bool, Error> {
    let data = read_archive_file(p4k, &normalize_socpak_path(path))?;
    let archive = P4kArchive::from_bytes(&data).map_err(Error::P4k)?;
    skybox_descriptor(&archive, path)
}

pub(crate) fn export_world(
    p4k: &MappedP4k,
    path: &str,
    files: &mut OutputFiles,
) -> Result<serde_json::Value, Error> {
    let data = read_archive_file(p4k, &normalize_socpak_path(path))?;
    let archive = P4kArchive::from_bytes(&data).map_err(Error::P4k)?;
    if !skybox_descriptor(&archive, path)? {
        return Err(world_error(format!("{path} is not a Skybox OC")));
    }

    let (objects, excludes_starfield) = read_ale(&archive, path)?;
    let [material] = objects.material_paths.as_slice() else {
        return Err(world_error(format!("{path} needs one material set; found {:?}", objects.material_paths)));
    };
    let material = if material.to_ascii_lowercase().ends_with(".mtl") {
        material.clone()
    } else {
        format!("{material}.mtl")
    };
    let materials = load_mtl_with_reason(p4k, &datacore_path_to_p4k(&material)).map_err(world_error)?;
    let placement = system_placement(p4k, path)?;

    let mut meshes = BTreeMap::new();
    let mut faces = BTreeMap::new();
    let mut brushes = Vec::new();
    // A record whose geometry index is 0xFFFF ("none", as for tint palettes)
    // places no mesh; the scene loader skips it too.
    for brush in objects.objects.iter().filter(|brush| brush.cgf_index != u16::MAX) {
        let index = usize::from(brush.cgf_index);
        let geometry = objects.cgf_paths.get(index)
            .ok_or_else(|| world_error(format!("{path} places geometry {index} of {}", objects.cgf_paths.len())))?;
        if let std::collections::btree_map::Entry::Vacant(entry) = meshes.entry(index) {
            entry.insert(BrushMesh::load(p4k, geometry)?);
        }
        let transform = placement * affine(brush.transform);
        if transform.determinant() <= 0.0 {
            return Err(world_error(format!("{geometry} is placed mirrored; its cull side is not known")));
        }
        let triangles = meshes[&index].place(transform, &materials, |slot, face| {
            if let std::collections::btree_map::Entry::Vacant(entry) = faces.entry(slot) {
                entry.insert(FaceTexture::load(p4k, face)?);
            }
            Ok(())
        })?;
        brushes.push(triangles);
    }
    // The engine draws transparent brushes back to front by the camera's
    // distance to each world bounding box; the stable sort keeps ALE order on ties.
    let mut order: Vec<(f64, usize)> = brushes.iter().enumerate()
        .map(|(index, triangles)| (distance_to_bounds(triangles), index))
        .collect();
    order.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut triangles = Vec::new();
    for (layer, (_, index)) in order.into_iter().enumerate() {
        triangles.extend(std::mem::take(&mut brushes[index]).into_iter().map(|mut triangle| {
            triangle.layer = layer;
            triangle
        }));
    }
    if triangles.is_empty() {
        return Err(world_error(format!("no visible sky triangles in {path}")));
    }

    let image = bake(&MeshSampler::new(triangles), &faces)?;
    let container = normalize_source_path(p4k, path);
    let environment = insert_binary_file(files, replace_extension(&container, ".world.exr"), image);
    Ok(serde_json::json!({
        "kind": "skybox",
        "environment": environment,
        "projection": "equirectangular",
        "strength": 1.0,
        "source": {
            "container": container,
            "meshes": meshes.values().map(|mesh| normalize_source_path(p4k, &mesh.geometry)).collect::<Vec<_>>(),
            "material": normalize_source_path(p4k, &material),
        },
        "excludes": if excludes_starfield { &["starfield"][..] } else { &[][..] },
    }))
}

fn bake(sampler: &MeshSampler, faces: &BTreeMap<usize, FaceTexture>) -> Result<Vec<u8>, Error> {
    use exr::prelude::{Encoding, Image, Layer, LayerAttributes, SpecificChannels, Vec2, WritableImage};

    // DistanceNebula blends SrcAlpha/InvSrcAlpha with back-face culling and no
    // depth write: each front face covers what the brushes behind it drew.
    // Directions no brush covers keep the cleared black (the starfield is
    // a separate effect, see `excludes`).
    let pixels: Vec<(f32, f32, f32)> = (0..WIDTH * HEIGHT).into_par_iter()
        .map(|pixel| {
            let direction = equirect_direction(pixel % WIDTH, pixel / WIDTH, WIDTH, HEIGHT);
            let color = sampler.front_hits(direction).into_iter().fold(Vec3::ZERO, |behind, (material, uv)| {
                let (premultiplied, alpha) = faces[&material].sample(uv);
                premultiplied + behind * (1.0 - alpha)
            });
            (color.x, color.y, color.z)
        })
        .collect();
    let channels = SpecificChannels::rgb(|pos: Vec2<usize>| pixels[pos.y() * WIDTH as usize + pos.x()]);
    let layer = Layer::new(
        (WIDTH as usize, HEIGHT as usize),
        LayerAttributes::default(),
        Encoding::SMALL_LOSSLESS,
        channels,
    );
    let mut bytes = std::io::Cursor::new(Vec::new());
    Image::from_layer(layer).write().to_buffered(&mut bytes)
        .map_err(|error| world_error(format!("could not encode world EXR: {error}")))?;
    Ok(bytes.into_inner())
}

fn affine(columns: [[f64; 3]; 4]) -> DMat4 {
    DMat4::from_cols_array_2d(&std::array::from_fn(|i| {
        [columns[i][0], columns[i][1], columns[i][2], if i == 3 { 1.0 } else { 0.0 }]
    }))
}

fn system_placement(p4k: &MappedP4k, path: &str) -> Result<DMat4, Error> {
    let matches = system_placements(p4k, path)?;
    let [placement] = matches.as_slice() else {
        return Err(world_error(format!("{path} has {} system placements; expected one", matches.len())));
    };
    Ok(DMat4::from_cols_array_2d(&placement.map(|col| col.map(f64::from))))
}

/// Every transform with which an archive in the same P4k directory places `path`.
fn system_placements(p4k: &MappedP4k, path: &str) -> Result<Vec<[[f32; 4]; 4]>, Error> {
    let wanted = normalize_socpak_filter_key(path);
    let (directory, _) = wanted.rsplit_once('\\').ok_or_else(|| world_error("missing system directory"))?;
    let mut matches = Vec::new();
    // Each system's top-level archives share its P4k directory. The parent
    // names the child by a full path, independent of either archive's stem.
    for entry in p4k.entries() {
        let Some((parent_dir, name)) = entry.name.rsplit_once('\\') else { continue };
        if !parent_dir.eq_ignore_ascii_case(directory)
            || !name.to_ascii_lowercase().ends_with(".socpak")
            || entry.name.eq_ignore_ascii_case(&wanted)
        {
            continue;
        }
        for child in read_child_socpak_refs(p4k, &entry.name)? {
            if normalize_socpak_filter_key(&child.socpak_path) == wanted {
                matches.push(child.local_transform);
            }
        }
    }
    Ok(matches)
}

fn skybox_descriptor(archive: &P4kArchive<'_>, path: &str) -> Result<bool, Error> {
    let name = inner_name(path, "xml");
    let Some(entry) = archive.entry_case_insensitive(&name) else {
        return Ok(false);
    };
    let bytes = archive.read(entry).map_err(Error::P4k)?;
    let mut reader = Reader::from_reader(bytes.as_slice());
    loop {
        match reader.read_event() {
            Ok(Event::Start(tag) | Event::Empty(tag)) => {
                let kind = tag.try_get_attribute("type").map_err(|error| world_error(error.to_string()))?;
                return Ok(tag.name().as_ref() == "ObjectContainer"
                    && kind.is_some_and(|attribute| attribute.value.as_ref() == "Skybox OC"));
            }
            Ok(Event::Eof) => return Ok(false),
            Ok(_) => (),
            Err(error) => return Err(world_error(format!("could not read {path} descriptor: {error}"))),
        }
    }
}

fn read_ale(archive: &P4kArchive<'_>, path: &str) -> Result<(IncludedObjects, bool), Error> {
    let name = inner_name(path, "ale");
    let entry = archive.entry_case_insensitive(&name)
        .ok_or_else(|| world_error(format!("missing {name} inside {path}")))?;
    let bytes = archive.read(entry).map_err(Error::P4k)?;
    let ChunkFile::CrCh(chunks) = ChunkFile::from_bytes(&bytes)? else {
        return Err(world_error(format!("expected a CrCh ALE in {path}")));
    };
    let mut included = chunks.chunks().iter().filter(|chunk| chunk.chunk_type == crch::INCLUDED_OBJECTS);
    let chunk = included.next().filter(|chunk| chunk.version == 1 && !chunk.big_endian)
        .ok_or_else(|| world_error(format!("expected version-1 IncludedObjects in {path}")))?;
    if included.next().is_some() {
        return Err(world_error(format!("more than one IncludedObjects chunk in {path}")));
    }
    let mut starfield = false;
    for entity in chunks.chunks().iter().filter(|chunk| chunk.chunk_type == crch::CRYXMLB) {
        let xml = starbreaker_cryxml::from_bytes(chunks.chunk_data(entity))?;
        let mut nodes = vec![xml.root()];
        while let Some(node) = nodes.pop() {
            if xml.node_tag(node) == "Entity"
                && xml.node_attributes(node).any(|(name, value)| name == "EntityClass" && value == "Starfield")
            {
                starfield = true;
                break;
            }
            nodes.extend(xml.node_children(node));
        }
    }
    Ok((IncludedObjects::from_bytes(chunks.chunk_data(chunk))?, starfield))
}

fn inner_name(path: &str, extension: &str) -> String {
    let filename = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let stem = filename.rsplit_once('.').map_or(filename, |(stem, _)| stem);
    format!("{stem}.{extension}")
}

fn read_archive_file(p4k: &MappedP4k, path: &str) -> Result<Vec<u8>, Error> {
    let entry = p4k.entry_case_insensitive(path)
        .ok_or_else(|| Error::FileNotFoundInP4k { path: path.to_owned() })?;
    p4k.read(entry).map_err(Error::P4k)
}

fn world_error(message: impl std::fmt::Display) -> Error {
    Error::Other(format!("skybox world: {message}"))
}
