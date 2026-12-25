//! Which glows Cycles uses as a mesh light: [`are_even`], the port of the add-on's
//! `importer/emission_evenness.py` (which has the reasons) for the Realistic lighting mode.
//!
//! Cycles picks the point of a mesh light by area, not by texel. `E[glow]^2 / E[glow^2]` over the
//! faces of a material is the share of such samples that do useful work. A glow with a small
//! share is no mesh light. [`mesh_points`] reads the faces from the file of a mesh asset.

use std::collections::BTreeMap;

use rayon::prelude::*;
use starbreaker_blend::dna::layout;
use starbreaker_blend::reader::{cstr, f32_at, i16_at, i32_at, ptr_at, BlendFile, Block};
use starbreaker_blend::{ATTR_DOMAIN_CORNER, ATTR_TYPE_FLOAT2};
use starbreaker_nodes::{GlowTexture, Image};

use super::package_files::PackageFiles;

/// `EVEN_GLOW` in the add-on's `importer/emission_gate.py`.
const EVEN_GLOW: f64 = 0.5;
/// Sample points per triangle: a stratified square folded into barycentric weights (`_GRID`).
const GRID: usize = 4;
/// The display gamma by which the rule reads an sRGB texel.
const GAMMA: f64 = 2.2;

/// The sample points of the faces of a material: the UV and the area that each stands for.
#[derive(Default, Clone)]
pub(super) struct Points(Vec<([f64; 2], f64)>);

impl Points {
    pub(super) fn add(&mut self, uv: [[f32; 2]; 3], area: f32) {
        for step in 0..GRID * GRID {
            let [a, b] = [step % GRID, step / GRID].map(|step| (step as f64 + 0.5) / GRID as f64);
            let root = a.sqrt();
            let weights = [1.0 - root, root * (1.0 - b), root * b];
            let at = |axis: usize| (0..3).map(|corner| weights[corner] * f64::from(uv[corner][axis])).sum();
            self.0.push(([at(0), at(1)], area.into()));
        }
    }

    pub(super) fn extend(&mut self, other: Self) {
        self.0.extend(other.0);
    }
}

/// The textures of a glow and the faces that carry it.
pub(super) struct Glow<'a> {
    pub textures: Vec<GlowTexture<'a>>,
    pub points: Points,
}

/// For each glow, whether it is a mesh light. A glow with no texture is one. An error: only the
/// add-on can read one of the textures.
pub(super) fn are_even(files: &PackageFiles, glows: &[Glow]) -> Result<Vec<bool>, String> {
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
/// so has a mesh with no UV map.
pub(super) fn mesh_points(blend: &BlendFile, mesh: &str, slots: &[usize]) -> Result<Vec<Points>, String> {
    let mut points = vec![Points::default(); slots.len()];
    let faces = Faces::read(blend, mesh)?;
    let Some(uv) = &faces.uv else { return Ok(points) };
    let positions = |corner: usize| -> Result<glam::Vec3, String> {
        let vertex = usize::try_from(*faces.corners.get(corner).ok_or("a face has no corner")?).map_err(|_| "a corner has no vertex")?;
        let at = |axis: usize| faces.positions.get(vertex * 3 + axis).copied().ok_or("a corner has no vertex");
        Ok(glam::Vec3::new(at(0)?, at(1)?, at(2)?))
    };
    for (face, range) in faces.offsets.windows(2).enumerate() {
        let slot = faces.materials.as_ref().map_or(0, |materials| materials[face]);
        let Some(place) = slots.iter().position(|&wanted| i32::try_from(wanted) == Ok(slot)) else { continue };
        let [first, end] = [range[0], range[1]].map(|corner| corner as usize);
        for second in first + 1..end.saturating_sub(1) {
            let corners = [first, second, second + 1];
            let [a, b, c] = [positions(corners[0])?, positions(corners[1])?, positions(corners[2])?];
            points[place].add(corners.map(|corner| [uv[corner * 2], uv[corner * 2 + 1]]), (b - a).cross(c - a).length() / 2.0);
        }
    }
    Ok(points)
}

struct Faces {
    positions: Vec<f32>,
    /// The vertex of each corner.
    corners: Vec<i32>,
    /// The first corner of each face, and the end.
    offsets: Vec<i32>,
    /// `None`: all faces are in the first slot.
    materials: Option<Vec<i32>>,
    /// The map that the add-on makes active: `UVMap`, else the first one.
    uv: Option<Vec<f32>>,
}

impl Faces {
    fn read(blend: &BlendFile, name: &str) -> Result<Self, String> {
        let mesh = blend.ids(b"ME").find(|mesh| mesh.id_name() == name).ok_or_else(|| format!("there is no mesh {name}"))?;
        let field = |field: &str| layout("Mesh").offset(field);
        let block = |ptr: u64| blend.block(ptr).ok_or_else(|| format!("the mesh {name} has no data"));
        let count = |path: &str| i32_at(mesh.data, field(path)).max(0) as usize;
        let mut attributes = Vec::new();
        if count("attribute_storage.dna_attributes_num") > 0 {
            let heads = block(ptr_at(mesh.data, field("attribute_storage.dna_attributes")))?;
            let at = |field: &str| layout("Attribute").offset(field);
            for head in heads.data.chunks_exact(layout("Attribute").size) {
                let name = block(ptr_at(head, at("name")))?;
                let array = block(ptr_at(head, at("data")))?;
                let values: Option<Block> = blend.block(ptr_at(array.data, layout("AttributeArray").offset("data")));
                let is_uv = i16_at(head, at("data_type")) == ATTR_TYPE_FLOAT2 && head[at("domain")] == ATTR_DOMAIN_CORNER;
                attributes.push((cstr(name.data, 0, name.data.len()), is_uv, values.map_or(&[][..], |values| values.data)));
            }
        }
        let named = |name: &str| attributes.iter().find(|(other, ..)| *other == name).map(|(_, _, data)| *data);
        let floats = |data: &[u8]| (0..data.len() / 4).map(|index| f32_at(data, index * 4)).collect::<Vec<_>>();
        let numbers = |data: &[u8]| (0..data.len() / 4).map(|index| i32_at(data, index * 4)).collect::<Vec<_>>();
        let offsets = if count("totpoly") == 0 { Vec::new() } else { numbers(block(ptr_at(mesh.data, field("poly_offset_indices")))?.data) };
        let uv = named("UVMap").or_else(|| attributes.iter().find(|(_, is_uv, _)| *is_uv).map(|(_, _, data)| *data)).map(floats);
        let faces = Self {
            positions: floats(named("position").unwrap_or_default()),
            corners: numbers(named(".corner_vert").unwrap_or_default()),
            offsets,
            materials: named("material_index").map(numbers),
            uv,
        };
        let is_short = |have: Option<usize>, wanted: usize| have.is_some_and(|have| have < wanted);
        if is_short(faces.uv.as_ref().map(Vec::len), faces.corners.len() * 2)
            || is_short(faces.materials.as_ref().map(Vec::len), faces.offsets.len().saturating_sub(1))
        {
            return Err(format!("the mesh {name} has a short attribute"));
        }
        Ok(faces)
    }
}

#[cfg(test)]
mod tests {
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
