//! Which glows Cycles uses as a mesh light: [`are_even`], the port of the add-on's
//! `importer/emission_evenness.py` (which has the reasons) for the Realistic lighting mode.
//!
//! Cycles picks the point of a mesh light by area, not by texel. `E[glow]^2 / E[glow^2]` over the
//! faces of a material is the share of such samples that do useful work. A glow with a small
//! share is no mesh light.
//!
//! [`SceneMaterials::sample_glows`] does it for the whole scene, after the last pass that moves a face to
//! another slot or copies a material: the relief over other objects, the projected decals and the raised
//! sheets. A copy, and what is left of its original, are then judged by the faces that the file has. A hidden object
//! counts too, as in the add-on. A glow that no object draws, as one of another paint, is no mesh light.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use rayon::prelude::*;
use starbreaker_blend::blender_bmesh::Layer;
use starbreaker_blend::blender_mesh::{check_mesh, loop_triangles, triangle_area};
use starbreaker_blend::relief_hosts::Mesh;
use starbreaker_blend::PtrAlloc;
use starbreaker_nodes::{Glows, GlowTexture, Image, Shape};

use super::foreign_hosts::{read_meshes, ForeignHosts};
use super::foreign_meshes::{ForeignMesh, ForeignMeshes};
use super::package_files::{Package, PackageFiles};
use super::projected_decal_objects::ProjectedDecals;
use super::raised_sheets::RaisedSheets;
use super::scene_materials::{SceneMaterial, SceneMaterials};
use super::LinkedMeshInstance;

/// `EVEN_GLOW` in the add-on's `importer/emission_gate.py`.
const EVEN_GLOW: f64 = 0.5;
/// Sample points per triangle: a stratified square folded into barycentric weights (`_GRID`).
const GRID: usize = 4;
/// The display gamma by which the rule reads an sRGB texel.
const GAMMA: f64 = 2.2;

/// The sample points of the faces of a material: the UV and the area that each stands for.
#[derive(Default, Clone)]
struct Points(Vec<([f64; 2], f64)>);

impl Points {
    fn add(&mut self, uv: [[f32; 2]; 3], area: f32) {
        for step in 0..GRID * GRID {
            let [a, b] = [step % GRID, step / GRID].map(|step| (step as f64 + 0.5) / GRID as f64);
            let root = a.sqrt();
            let weights = [1.0 - root, root * (1.0 - b), root * b];
            let at = |axis: usize| (0..3).map(|corner| weights[corner] * f64::from(uv[corner][axis])).sum();
            self.0.push(([at(0), at(1)], area.into()));
        }
    }

    fn extend(&mut self, other: Self) {
        self.0.extend(other.0);
    }
}

/// The textures of a glow and the faces that carry it.
struct Glow<'a> {
    textures: Vec<GlowTexture<'a>>,
    points: Points,
}

/// For each glow, whether it is a mesh light. A glow with no texture is one. An error: only the
/// add-on can read one of the textures.
fn are_even(files: &PackageFiles, glows: &[Glow]) -> Result<Vec<bool>, String> {
    // Each image is read one time, for all the glows that read it.
    let mut users: BTreeMap<u64, (&Image, Vec<(usize, bool)>)> = BTreeMap::new();
    let mut dark = vec![false; glows.len()];
    for (index, glow) in glows.iter().enumerate() {
        for texture in &glow.textures {
            match texture.image.filter(|image| !image.is_empty()) {
                Some(image) => users.entry(image.ptr()).or_insert((image, Vec::new())).1.push((index, texture.alpha)),
                None => dark[index] = true,
            }
        }
    }
    let users: Vec<_> = users.into_values().collect();
    let read = users.par_iter().map(|(image, uses)| {
        let texels = Texels::read(files, image)?;
        Ok(uses.iter().map(|&(index, alpha)| (index, glows[index].points.0.iter().map(|(uv, _)| texels.at(*uv, alpha)).collect())).collect())
    });
    let read: Vec<Vec<(usize, Vec<f64>)>> = read.collect::<Result<_, String>>()?;
    let mut values: Vec<Vec<f64>> = glows.iter().zip(&dark).map(|(glow, dark)| vec![if *dark { 0.0 } else { 1.0 }; glow.points.0.len()]).collect();
    for (index, texels) in read.into_iter().flatten() {
        values[index].iter_mut().zip(texels).for_each(|(value, texel)| *value *= texel);
    }
    Ok(glows.iter().zip(values).map(|(glow, values)| glow.textures.is_empty() || share(&values, &glow.points) >= EVEN_GLOW).collect())
}

/// 0 for a glow that is dark on every face, or that has no faces.
fn share(values: &[f64], points: &Points) -> f64 {
    let sum = |of: &dyn Fn(f64) -> f64| values.iter().zip(&points.0).map(|(value, (_, area))| of(*value) * area).sum::<f64>();
    let square = sum(&|value| value * value) * sum(&|_| 1.0);
    if square > 0.0 { sum(&|value| value).powi(2) / square } else { 0.0 }
}

struct Texels {
    image: image::RgbaImage,
    srgb: bool,
}

impl Texels {
    fn read(files: &PackageFiles, image: &Image) -> Result<Self, String> {
        // The path is relative to the scene file. Below the export root it starts with `Data/`.
        let path = image.path.trim_start_matches("//").trim_start_matches("../");
        if path.is_empty() {
            return Err(format!("the glow texture {} is no file", image.name));
        }
        let png = files.bytes(path).ok_or_else(|| format!("the glow texture {path} is not in the export"))?;
        let texels = image::load_from_memory_with_format(&png, image::ImageFormat::Png).map_err(|error| format!("the glow texture {path}: {error}"))?;
        // Blender reads a file of 16 bits as linear light, which this rule has no case for.
        if texels.color().bytes_per_pixel() != texels.color().channel_count() {
            return Err(format!("the glow texture {path} has not 8 bits per channel"));
        }
        Ok(Self { image: texels.into_rgba8(), srgb: image.color_space == "sRGB" })
    }

    /// The light of the texel at `uv`. The first row of the file is at the top of the UV square.
    fn at(&self, uv: [f64; 2], alpha: bool) -> f64 {
        let (width, height) = self.image.dimensions();
        let place = |coordinate: f64, size: u32| ((coordinate.rem_euclid(1.0) * f64::from(size)) as u32) % size;
        let [r, g, b, a] = self.image.get_pixel(place(uv[0], width), height - 1 - place(uv[1], height)).0.map(|value| f64::from(value) / 255.0);
        let peak = r.max(g).max(b);
        match (alpha, self.srgb) {
            (true, _) => a,
            (false, true) => peak.powf(GAMMA),
            (false, false) => peak,
        }
    }
}

/// The sample points of the faces of `mesh` in each of `slots`. A slot with no face has none, and
/// so has a mesh with no UV map. A slot can come more than once: the objects of a linked mesh can show different
/// materials in it, and each of them has all its faces.
fn mesh_points(mesh: &Mesh, slots: &[usize]) -> Result<Vec<Points>, String> {
    let mut points = vec![Points::default(); slots.len()];
    // The map that the add-on makes active: `UVMap`, else the first one.
    let first = || mesh.arrays.corner_layers.iter().find(|layer| matches!(layer, Layer::Float2(_)));
    let Some(Layer::Float2(uv)) = mesh.corner_layer("UVMap").or_else(first) else { return Ok(points) };
    let arrays = &mesh.arrays;
    if arrays.corner_verts.is_empty() {
        return Ok(points);
    }
    check_mesh(arrays.positions.len(), &arrays.corner_verts, &arrays.face_offsets)?;
    if uv.len() < arrays.corner_verts.len() {
        return Err("a corner has no UV".into());
    }
    let triangles = loop_triangles(&arrays.positions, &arrays.corner_verts, &arrays.face_offsets, None);
    for (face, range) in arrays.face_offsets.windows(2).enumerate() {
        let slot = if arrays.material_index.is_empty() { 0 } else { *arrays.material_index.get(face).ok_or("a face has no slot")? };
        let mut places = (0..slots.len()).filter(|&place| i32::try_from(slots[place]) == Ok(slot)).peekable();
        if places.peek().is_none() {
            continue;
        }
        let mut of_face = Points::default();
        // A face has two triangles fewer than corners.
        for corners in &triangles[range[0] as usize - 2 * face..range[1] as usize - 2 * (face + 1)] {
            let corners = corners.map(|corner| corner as usize);
            of_face.add(corners.map(|corner| uv[corner]), triangle_area(corners.map(|corner| arrays.positions[arrays.corner_verts[corner] as usize])));
        }
        places.for_each(|place| points[place].extend(of_face.clone()));
    }
    Ok(points)
}

/// A material of the scene file.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Drawn<'a> {
    /// The name in [`SceneMaterials::materials`].
    Slot(&'a str),
    /// The address in [`ProjectedDecals::copies`].
    Decal(u64),
}

/// What the passes made that change the faces and the slots of the objects. `None`: the add-on does the pass.
pub(super) struct Finished<'a> {
    pub(super) instances: &'a [LinkedMeshInstance],
    /// The linked meshes that the passes read.
    pub(super) hosts: Option<&'a ForeignHosts>,
    pub(super) foreign: Option<&'a ForeignMeshes>,
    pub(super) raised: Option<&'a RaisedSheets>,
}

impl Finished<'_> {
    /// The mesh of its own that the object of the instance has, and the materials of its added slots.
    fn new_meshes(&self) -> HashMap<usize, (&ForeignMesh, &[Option<String>])> {
        let objects = self.foreign.into_iter().flat_map(|foreign| &foreign.objects);
        objects.filter_map(|object| Some((object.instance, object.exported()?))).collect()
    }
}

impl SceneMaterials {
    /// Give each glow its emission sampling in the Realistic lighting mode, by the faces that it has in the file. The
    /// add-on changes it when the mode or the paint changes (`sync_emission_sampling`). `false`: the add-on must do it, because it alone can read a picture or a mesh.
    pub(super) fn sample_glows(&mut self, ptrs: &mut PtrAlloc, package: &Package, finished: &Finished, decals: Option<&mut ProjectedDecals>) -> bool {
        let uneven = self.uneven_glows(package.files, finished, decals.as_deref()).map(|uneven| {
            let slots: Vec<_> = uneven.iter().filter_map(|drawn| if let Drawn::Slot(name) = drawn { Some(name.to_string()) } else { None }).collect();
            let copies: Vec<_> = uneven.iter().filter_map(|drawn| if let Drawn::Decal(ptr) = drawn { Some(*ptr) } else { None }).collect();
            (slots, copies)
        });
        let (slots, copies) = match uneven {
            Ok(uneven) => uneven,
            Err(reason) => {
                log::info!("[blend] the add-on sets the emission sampling: {reason}");
                return false;
            }
        };
        log::info!("[blend] {} glows are no mesh light", slots.len() + copies.len());
        for name in slots {
            self.materials.get_mut(&name).expect("the name is of a material").hide_from_light_samples(ptrs);
        }
        if let Some(decals) = decals {
            copies.iter().for_each(|ptr| decals.copies.get_mut(ptr).expect("the address is of a copy").1.hide_from_light_samples(ptrs));
        }
        true
    }

    /// The materials with a mostly dark glow, or with one that has no faces.
    fn uneven_glows<'a>(&'a self, files: &PackageFiles, finished: &'a Finished, decals: Option<&'a ProjectedDecals>) -> Result<Vec<Drawn<'a>>, String> {
        let new_meshes = finished.new_meshes();
        let sheets = |instance: usize| finished.raised.and_then(|raised| raised.paints[0].get(&instance)).into_iter().flatten();
        // The material that each slot of the object draws. An original under a raised sheet can stay in the slot of the mesh.
        let slots_of = |instance: usize| {
            let own = (0..finished.instances[instance].material_slots.len()).map(|slot| self.datablock_name(instance, slot));
            let added = new_meshes.get(&instance).into_iter().flat_map(|(_, added)| added.iter().map(Option::as_deref));
            own.chain(added).collect::<Vec<_>>()
        };

        let mut finder = Glows::new(&self.library);
        let mut glows: BTreeMap<Drawn, Glow> = BTreeMap::new();
        let slots = self.materials.iter().map(|(name, material)| (Drawn::Slot(name), &material.tree));
        let copies = decals.into_iter().flat_map(|decals| &decals.copies).map(|(ptr, (_, material))| (Drawn::Decal(*ptr), &material.tree));
        for (drawn, tree) in slots.chain(copies) {
            if let Some(textures) = finder.of(tree).filter(|textures| !textures.is_empty()) {
                glows.insert(drawn, Glow { textures, points: Points::default() });
            }
        }

        // The slots with a glow of each mesh. A linked mesh counts one time for each material.
        let mut linked: BTreeMap<(&str, &str), (usize, BTreeSet<(usize, Drawn)>)> = BTreeMap::new();
        let mut meshes: Vec<(&Mesh, Vec<(usize, Drawn)>)> = Vec::new();
        for (index, instance) in finished.instances.iter().enumerate() {
            let mut slots = slots_of(index);
            sheets(index).for_each(|(slot, _, copy)| slots[*slot] = Some(copy));
            let slots = slots.into_iter().enumerate().filter_map(|(slot, name)| Some((slot, Drawn::Slot(name?)))).filter(|(_, drawn)| glows.contains_key(drawn));
            match new_meshes.get(&index) {
                Some((new, _)) => meshes.push((&new.mesh, slots.collect())),
                None => linked.entry((&instance.mesh_asset, &instance.mesh_name)).or_insert((index, BTreeSet::new())).1.extend(slots),
            }
        }
        for (piece, slots) in decals.into_iter().flat_map(|decals| &decals.shown) {
            let slots = slots.iter().map(|ptr| Drawn::Decal(*ptr)).enumerate().filter(|(_, drawn)| glows.contains_key(drawn));
            meshes.push((&piece.cut.mesh, slots.collect()));
        }
        linked.retain(|_, (_, slots)| !slots.is_empty());
        meshes.retain(|(_, slots)| !slots.is_empty());

        let known = |(asset, name): &(&str, &str)| Some(&*finished.hosts?.meshes.get(&(asset.to_string(), name.to_string()))?.0);
        let unknown = linked.iter().filter(|(key, _)| known(key).is_none()).map(|(_, (index, _))| &finished.instances[*index]);
        let read = read_meshes(files, unknown)?;
        meshes.extend(linked.into_iter().map(|(key, (_, slots))| (known(&key).unwrap_or_else(|| &read[&key].0), slots.into_iter().collect())));
        let found = meshes.par_iter().map(|(mesh, slots)| {
            let places: Vec<_> = slots.iter().map(|(slot, _)| *slot).collect();
            Ok(slots.iter().map(|(_, drawn)| *drawn).zip(mesh_points(mesh, &places)?).collect::<Vec<_>>())
        });
        for (drawn, points) in found.collect::<Result<Vec<_>, String>>()?.into_iter().flatten() {
            glows.get_mut(&drawn).expect("the slot has a glow").points.extend(points);
        }
        // The picture of a glow with no faces is not read.
        let (glows, unseen): (BTreeMap<_, _>, BTreeMap<_, _>) = glows.into_iter().partition(|(_, glow)| !glow.points.0.is_empty());
        let (drawn, glows): (Vec<_>, Vec<_>) = glows.into_iter().unzip();
        let even = are_even(files, &glows)?;
        for (drawn, even) in drawn.iter().zip(&even) {
            let name = match drawn {
                Drawn::Slot(name) => name,
                Drawn::Decal(ptr) => &*decals.expect("it has the copy").copies[ptr].0,
            };
            log::debug!("[blend] the glow of {name} is {}", if *even { "a mesh light" } else { "no mesh light" });
        }
        Ok(drawn.into_iter().zip(even).filter(|(_, even)| !even).map(|(drawn, _)| drawn).chain(unseen.into_keys()).collect())
    }

    /// As [`Self::sample_glows`], for a material of [`Self::card`]. An error: the add-on must do it.
    pub(super) fn sample_card(&self, ptrs: &mut PtrAlloc, package: &Package, material: &mut SceneMaterial) -> Result<(), String> {
        let Some(textures) = Glows::new(&self.library).of(&material.tree) else { return Ok(()) };
        let mut points = Points::default();
        // The scale of the card is the same for all its faces.
        Shape::HoloCard.uv_triangles().into_iter().for_each(|uv| points.add(uv, 1.0));
        if are_even(package.files, &[Glow { textures, points }])? != [true] {
            material.hide_from_light_samples(ptrs);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use starbreaker_blend::blender_bmesh::MeshArrays;

    use super::*;

    /// A quad over `u0..u1` of the width of a texture whose left tenth is lit.
    fn sheet(u0: f32, u1: f32) -> f64 {
        let lit = image::Rgba([255, 255, 255, 255]);
        let image = image::RgbaImage::from_fn(100, 4, |x, _| if x < 10 { lit } else { image::Rgba([0, 0, 0, 255]) });
        let texels = Texels { image, srgb: true };
        let mut points = Points::default();
        points.add([[u0, 0.0], [u1, 0.0], [u1, 1.0]], 0.5);
        points.add([[u0, 0.0], [u1, 1.0], [u0, 1.0]], 0.5);
        let values: Vec<_> = points.0.iter().map(|(uv, _)| texels.at(*uv, false)).collect();
        share(&values, &points)
    }

    /// The relief passes leave faces with many corners. The area in the notch of a concave one is no part of it.
    #[test]
    fn a_face_with_many_corners_is_cut_as_blender_cuts_it() {
        let outline = [[2.0, 0.0], [2.0, 1.0], [1.0, 1.0], [1.0, 2.0], [0.0, 2.0], [0.0, 0.0]];
        let arrays = MeshArrays {
            positions: outline.map(|[x, y]| [x, y, 0.0]).to_vec(), corner_verts: (0..6).collect(), face_offsets: vec![0, 6],
            corner_layers: vec![Layer::Float2(outline.map(|corner| corner.map(|x| x / 2.0)).to_vec())], ..Default::default()
        };
        let points = mesh_points(&Mesh { arrays, vert_names: Vec::new(), corner_names: vec!["UVMap".into()] }, &[0]).unwrap().remove(0);
        assert!(points.0.iter().all(|([u, v], _)| *u < 0.5 || *v < 0.5), "a point is in the notch");
        let area = points.0.iter().map(|(_, area)| area).sum::<f64>() / (GRID * GRID) as f64;
        assert!((area - 3.0).abs() < 1e-6, "{area}");
    }

    /// The cases of `test_emission_evenness.py`.
    #[test]
    fn a_lamp_on_the_lit_part_of_its_texture_is_even_and_a_dark_panel_is_not() {
        assert_eq!(sheet(0.0, 0.1), 1.0);
        assert!(sheet(0.0, 1.0) < 0.2);
        assert_eq!(sheet(0.5, 1.0), 0.0, "it is dark on every face");
        assert_eq!(share(&[], &Points::default()), 0.0, "it has no faces");
    }

    #[test]
    fn a_texel_is_read_from_the_bottom_and_by_its_encoding() {
        let mut image = image::RgbaImage::new(1, 2);
        image.put_pixel(0, 0, image::Rgba([51, 0, 0, 102])); // the top row
        let mut texels = Texels { image, srgb: false };
        assert_eq!([0.75, 1.75, -0.25, 0.25].map(|v| texels.at([0.5, v], false)), [0.2, 0.2, 0.2, 0.0]);
        assert_eq!(texels.at([0.5, 0.75], true), 0.4);
        texels.srgb = true;
        assert!((texels.at([0.5, 0.75], false) - 0.2f64.powf(2.2)).abs() < 1e-12);
    }
}
