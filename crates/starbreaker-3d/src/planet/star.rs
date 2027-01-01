//! The star of a system: [`find_star`] reads it, [`export_star`] writes its package.
//!
//! The game draws the disc of a star as one sphere of the shader `Illum` that only gives light.
//! GPU frames of two stars (WOR-4670) show the rule:
//!
//! `light = Diffuse * image in TexSlot1 * surfaceColor * surfaceIntensity * glow factor`
//!
//! `Diffuse` and the image are those of the material of the star entity, `surfaceColor` and
//! `surfaceIntensity` those of its `SunLightComponentParams`, and the glow factor is the rule of
//! each `Illum` material ([`glow_factor`]). There is no darker edge. No pass draws a glow around
//! the disc: that glow is the bloom and the lens flare of the game's camera.
//!
//! A material that has more than this rule reads is an error, because no frame shows what the game
//! does with it.

use glam::{DQuat, DVec3, EulerRot};
use serde_json::{Value as Json, json};
use starbreaker_datacore::database::Database;
use starbreaker_nodes::{StarImage as NodeImage, StarSurface};
use starbreaker_p4k::MappedP4k;

use super::export::{camera_record, insert_package, package_file, world_sky};
use super::images::color_exr;
use super::material::{authored_color, image_path, material_path};
use super::shot::{LENS_MM, PICTURE, SENSOR_WIDTH_MM, Shot, facing};
use super::{containers, in_system_directory, planet_error, stem};
use crate::Error;
use crate::decomposed::{OutputFiles, insert_binary_file, normalize_source_path, replace_extension};
use crate::mtl::SubMaterial;
use crate::pipeline::{DecomposedExport, load_mtl_with_reason};
use crate::pipeline::blend_assembly::{BodySurface, METERS_PER_UNIT, Place, PlanetScene};
use crate::shader_graph::{glow_factor, texture_matrix_in_time};
use crate::skybox::{container_star, export_world, linear_color, system_name, system_sky};

/// The shader of the disc in the GPU frames.
const SHADER: &str = "Illum";
/// The slot of the image that is a factor on the light.
const IMAGE_SLOT: &str = "TexSlot1";

/// The star of a system.
#[derive(Debug, Clone, PartialEq)]
pub struct Star {
    /// Name of the container without its extension, such as `stantonstar`.
    pub id: String,
    /// Star system: the directory that holds the container.
    pub system: String,
    /// P4k path of the `.socpak`.
    pub container: String,
    /// Name of the star entity.
    pub entity: String,
    /// In metres.
    pub radius: f64,
    /// The centre in the star system, in metres.
    pub position: DVec3,
    /// In the axes of the star system.
    pub rotation: DQuat,
    /// P4k path of the `.mtl`.
    pub material: String,
    /// `Diffuse` of the material. The game takes it as linear.
    pub diffuse: [f32; 3],
    /// `surfaceColor` as linear RGB. White on each star of the game, so no frame shows its effect.
    pub surface_color: [f64; 3],
    pub surface_intensity: f64,
    /// The factor that the engine puts on the light of the material: 1, or 2 with an image.
    pub glow_factor: f32,
    pub image: Option<StarImage>,
}

/// The image of the surface of a star.
#[derive(Debug, Clone, PartialEq)]
pub struct StarImage {
    /// P4k path.
    pub path: String,
    /// The place on the image is `u * matrix[0] + v * matrix[1] + matrix[2]`, at the game time 0.
    pub matrix: [[f32; 2]; 3],
    /// The game moves the image with time.
    pub moves: bool,
}

/// The star with this id, ignoring case. `None` when no container of a star system with this name
/// holds a star.
pub fn find_star(p4k: &MappedP4k, db: &Database, id: &str) -> Result<Option<Star>, Error> {
    let mut stars = Vec::new();
    for entry in containers(p4k).filter(|entry| in_system_directory(&entry.name) && stem(&entry.name).eq_ignore_ascii_case(id)) {
        stars.extend(read(p4k, db, &entry.name)?);
    }
    match stars.len() {
        0 | 1 => Ok(stars.pop()),
        _ => Err(planet_error(&stars[0].container, format!("the id '{id}' is also the star of {}", stars[1].container))),
    }
}

fn read(p4k: &MappedP4k, db: &Database, container: &str) -> Result<Option<Star>, Error> {
    let lacks = |reason: String| planet_error(container, reason);
    let Some((light, index, rotation)) = container_star(p4k, db, container).map_err(|error| lacks(error.to_string()))? else {
        return Ok(None);
    };
    let params = &index["params"];
    let number = |key: &str| {
        params[key].as_f64().filter(|value| value.is_finite() && *value > 0.0)
            .ok_or_else(|| lacks(format!("{key} of the star is {}", params[key])))
    };
    let authored = light.material.as_deref().ok_or_else(|| lacks(format!("{} has no Material", light.name)))?;
    let material = material_path(p4k, container, "Material", authored)?;
    let set = load_mtl_with_reason(p4k, &material).map_err(lacks)?;
    let [surface] = set.materials.as_slice() else {
        return Err(planet_error(&material, format!("expected one material, found {}", set.materials.len())));
    };
    let glow_factor = light_factor(surface).map_err(|reason| planet_error(&material, reason))?;
    Ok(Some(Star {
        id: stem(container).to_owned(),
        system: system_name(container)?,
        container: container.to_owned(),
        entity: light.name,
        radius: number("radius")?,
        position: serde_json::from_value::<[f64; 3]>(index["position"].clone())?.into(),
        rotation,
        diffuse: authored_color(surface, "Diffuse").map_err(|reason| planet_error(&material, reason))?,
        surface_color: linear_color(params, "surfaceColor")?,
        surface_intensity: number("surfaceIntensity")?,
        glow_factor,
        image: StarImage::of(p4k, &material, surface)?,
        material,
    }))
}

/// The glow factor of the material of a star, or why the rule of the disc does not cover it.
pub(super) fn light_factor(material: &SubMaterial) -> Result<f32, String> {
    let unknown = |what: String| Err(format!("{what}: how the game draws such a star is not known"));
    if material.shader != SHADER {
        return unknown(format!("the shader is {}, not {SHADER}", material.shader));
    }
    if !material.string_gen_mask.is_empty() {
        return unknown(format!("StringGenMask is {}", material.string_gen_mask));
    }
    if material.glow != 0.0 {
        return unknown(format!("Glow is {}", material.glow));
    }
    if let Some(texture) = material.texture_slots.iter().find(|texture| !texture.path.is_empty() && (texture.slot != IMAGE_SLOT || texture.is_virtual)) {
        return unknown(format!("{} is {}", texture.slot, texture.path));
    }
    match glow_factor(material) {
        0.0 => unknown("the material has no linked glow (MtlFlags 0x8000)".to_owned()),
        factor => Ok(factor),
    }
}

impl StarImage {
    pub(super) fn of(p4k: &MappedP4k, material: &str, surface: &SubMaterial) -> Result<Option<Self>, Error> {
        let Some(texture) = surface.authored_textures.iter().find(|texture| texture.slot == IMAGE_SLOT && !texture.path.is_empty()) else {
            return Ok(None);
        };
        let (cells, moving) = texture_matrix_in_time(Some(texture)).map_err(|reason| planet_error(material, reason))?;
        // Rows for u, v, 0 and 1; the shader reads the columns 0 and 1.
        let matrix = [0, 1, 3].map(|row| [0, 1].map(|column| cells[row * 4 + column].eval(0.0)));
        Ok(Some(Self { path: image_path(p4k, material, IMAGE_SLOT, &texture.path)?, matrix, moves: moving.is_some() }))
    }
}

impl Star {
    /// The factor on `diffuse * surface_color`.
    fn strength(&self) -> f64 {
        self.surface_intensity * f64::from(self.glow_factor)
    }

    fn color(&self) -> [f64; 3] {
        std::array::from_fn(|channel| f64::from(self.diffuse[channel]) * self.surface_color[channel])
    }

    /// The light of the disc without the image.
    pub(super) fn light(&self) -> [f64; 3] {
        self.color().map(|channel| channel * self.strength())
    }

    /// Writes the image below `Data/` and gives its path. `None` for a star with no image.
    pub(super) fn export_image(&self, p4k: &MappedP4k, files: &mut OutputFiles) -> Result<Option<String>, Error> {
        let Some(image) = &self.image else { return Ok(None) };
        let path = replace_extension(&normalize_source_path(p4k, &image.path), ".exr");
        Ok(Some(insert_binary_file(files, path, color_exr(p4k, &image.path)?)))
    }

    /// The surface with its exported image.
    pub(super) fn nodes<'a>(&self, exported: Option<&'a str>) -> StarSurface<'a> {
        let image = self.image.as_ref().zip(exported).map(|(image, path)| NodeImage { path, matrix: image.matrix.map(|row| row.map(f64::from)) });
        StarSurface { color: self.color(), strength: self.strength(), image }
    }
}

/// Export-root-relative path of the `scene.json` of a star.
pub fn star_scene_path(star: &Star) -> String {
    package_file(&star.id, "scene.json")
}

/// The files of the package of a star. It fails for a star whose system folder has no sky.
pub fn export_star(p4k: &MappedP4k, star: &Star) -> Result<DecomposedExport, Error> {
    let mut files = OutputFiles::new();
    let image = star.export_image(p4k, &mut files)?;
    let sky = system_sky(p4k, &star.container).map_err(|error| planet_error(&star.container, error))?;
    let world = export_world(p4k, &sky, &mut files)?;
    let (sky_image, sky_strength) = world_sky(&star.container, &world)?;

    let shot = Shot::of_star(star.radius);
    let (z, y, x) = star.rotation.to_euler(EulerRot::ZYX);
    let scene = PlanetScene {
        package: &star.id,
        body: &star.id,
        radius: star.radius,
        body_rotation: [x, y, z],
        area: None,
        surface: BodySurface::Star(star.nodes(image.as_deref())),
        camera: Place { position: shot.position.to_array(), rotation: facing(shot.position.normalize()) },
        lens_mm: LENS_MM,
        sensor_width_mm: SENSOR_WIDTH_MM,
        clip_start: shot.clip_start,
        clip_end: shot.clip_end,
        picture: PICTURE,
        sky: sky_image,
        sky_strength,
        display: None,
        placed: None,
    };
    let blend = scene.write()?;
    let record = record(p4k, star, &shot, image.as_deref());
    insert_package(&mut files, &star.id, &star.id, "star", blend, world, record);
    Ok(files.into_export())
}

/// The record `star` of `scene.json`. Lengths are in metres. `exported` is the exported image.
fn record(p4k: &MappedP4k, star: &Star, shot: &Shot, exported: Option<&str>) -> Json {
    let image = star.image.as_ref().map(|image| json!({
        "source": normalize_source_path(p4k, &image.path),
        "image": exported,
        "matrix": image.matrix,
        "moves_in_game": image.moves,
    }));
    json!({
        "id": star.id,
        "system": star.system,
        "container": normalize_source_path(p4k, &star.container),
        "entity": star.entity,
        "radius": star.radius,
        "blender_meters_per_unit": METERS_PER_UNIT,
        "position": star.position.to_array(),
        // The quaternion is w, x, y, z.
        "rotation": [star.rotation.w, star.rotation.x, star.rotation.y, star.rotation.z],
        "surface": {
            "material": normalize_source_path(p4k, &star.material),
            "shader": SHADER,
            "diffuse": star.diffuse,
            "surface_color": star.surface_color,
            "surface_intensity": star.surface_intensity,
            "glow_factor": star.glow_factor,
            "light": star.light(),
            "image": image,
        },
        "camera": camera_record(shot),
    })
}
