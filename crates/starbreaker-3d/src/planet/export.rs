//! Writes the package of a rock body: [`export_planet`].
//!
//! `scene.blend` opens and renders in Blender with no add-on. `scene.json` has the numbers behind
//! it, in metres. The contract is the chapter "Planet packages" in
//! `docs/decomposed-export-contract.md`.

use glam::{DVec3, EulerRot};
use serde_json::{Value as Json, json};
use starbreaker_datacore::database::Database;
use starbreaker_p4k::MappedP4k;

use super::images::{climate_exr, table_exr};
use super::shot::{LENS_MM, PICTURE, SENSOR_WIDTH_MM, Shot, facing};
use super::sun::Sky;
use super::{ColorMip, Planet, planet_error};
use crate::Error;
use crate::decomposed::{OutputFiles, insert_binary_file, insert_json_file, normalize_source_path, replace_extension};
use crate::pipeline::DecomposedExport;
use crate::pipeline::blend_assembly::{METERS_PER_UNIT, Place, PlanetScene};
use crate::skybox::export_world;

/// How far from the centre the sun lamp stands, in radii. A sun lamp lights the same from each
/// place; here it is outside the body and in sight.
const LAMP_PLACE: f64 = 1.5;

/// Export-root-relative path of the `scene.json` of a body.
pub fn planet_scene_path(planet: &Planet) -> String {
    package_file(planet, "scene.json")
}

fn package_file(planet: &Planet, file: &str) -> String {
    format!("Packages/{}/{file}", planet.id)
}

/// The files of the package of a rock body.
///
/// It fails for a gas giant, whose surface is another rule, and for a body whose system folder has
/// no sky, no star or no placement of the body: the package has no made-up light.
pub fn export_planet(p4k: &MappedP4k, db: &Database, planet: &Planet) -> Result<DecomposedExport, Error> {
    let levels = rock_colors(planet)?;
    let sky = Sky::of(p4k, db, planet)?;
    let mut files = OutputFiles::new();

    let climate = replace_extension(&normalize_source_path(p4k, &planet.surface.climate_map), ".exr");
    let climate = insert_binary_file(&mut files, climate, climate_exr(p4k, &planet.surface.climate_map)?);
    let container = normalize_source_path(p4k, &planet.container);
    let mut tables = Vec::new();
    for (mip, level) in levels.into_iter().enumerate() {
        let image = table_exr(level).ok_or_else(|| planet_error(&planet.container, format!("mip {mip} of nearColorGlossLUT could not be written as EXR")))?;
        tables.push(insert_binary_file(&mut files, replace_extension(&container, &format!(".near_colors_mip{mip}.exr")), image));
    }
    let world = export_world(p4k, &sky.container, &mut files)?;

    let radius = f64::from(planet.radius);
    let shot = Shot::of(radius, sky.sun.direction);
    let (z, y, x) = sky.rotation.to_euler(EulerRot::ZYX);
    let place = |position: DVec3| Place { position: position.to_array(), rotation: facing(position.normalize()) };
    let world_field = |key: &str| planet_error(&planet.container, format!("the sky record has no {key}"));
    let scene = PlanetScene {
        package: &planet.id,
        body: &planet.id,
        radius,
        body_rotation: [x, y, z],
        climate: &climate,
        colors: [&tables[0], &tables[1]],
        reflectance: planet.surface.specular,
        sun: place(sky.sun.direction * radius * LAMP_PLACE),
        sun_color: sky.sun.color,
        sun_strength: sky.sun.lamp_strength(),
        sun_angle: sky.sun.angular_diameter,
        camera: place(shot.position),
        lens_mm: LENS_MM,
        sensor_width_mm: SENSOR_WIDTH_MM,
        clip_start: shot.clip_start,
        clip_end: shot.clip_end,
        picture: PICTURE,
        sky: world["environment"].as_str().ok_or_else(|| world_field("environment"))?,
        sky_strength: world["strength"].as_f64().ok_or_else(|| world_field("strength"))?,
    };
    insert_binary_file(&mut files, package_file(planet, "scene.blend"), scene.write()?);
    let record = planet_record(p4k, planet, &sky, &shot, &climate, &tables);
    insert_json_file(&mut files, planet_scene_path(planet), manifest(planet, world, record));
    insert_json_file(&mut files, package_file(planet, "palettes.json"), json!({ "version": 1, "palettes": [] }));
    insert_json_file(&mut files, package_file(planet, "liveries.json"), json!({ "version": 1, "liveries": [] }));
    Ok(files.into_export())
}

/// The two levels of the colour table that the far pass reads.
pub(super) fn rock_colors(planet: &Planet) -> Result<[&ColorMip; 2], Error> {
    if planet.gas_giant {
        return Err(planet_error(&planet.container, format!("{} is a gas giant; planet export writes rock bodies only", planet.id)));
    }
    match planet.near_colors.mips.as_slice() {
        [first, second, ..] => Ok([first, second]),
        _ => Err(planet_error(&planet.container, "nearColorGlossLUT has no mip1")),
    }
}

/// `scene.json`: the frame of each package, with no ship parts, and the record `planet`.
fn manifest(planet: &Planet, world: Json, record: Json) -> Json {
    json!({
        "version": 2,
        "export_kind": "Decomposed",
        "assembly_kind": "planet",
        "package_rule": {
            "root": "caller_selected_export_root",
            "package_dir": format!("Packages/{}", planet.id),
            "paths_are_relative_to_export_root": true,
            "shared_asset_root": "Data",
            "normalized_p4k_relative_paths": true,
        },
        "root_entity": {
            "entity_name": planet.id,
            "geometry_path": null,
            "material_path": null,
            "mesh_asset": null,
            "material_sidecar": null,
            "palette_id": null,
        },
        "children": [],
        "interiors": [],
        "world": world,
        "planet": record,
    })
}

/// The record `planet` of `scene.json`. Lengths are in metres.
fn planet_record(p4k: &MappedP4k, planet: &Planet, sky: &Sky, shot: &Shot, climate: &str, tables: &[String]) -> Json {
    let sun = &sky.sun;
    json!({
        "id": planet.id,
        "system": planet.system,
        "container": normalize_source_path(p4k, &planet.container),
        "tech": planet.tech,
        "radius": planet.radius,
        "blender_meters_per_unit": METERS_PER_UNIT,
        "position": sky.position.to_array(),
        // The quaternion is w, x, y, z.
        "rotation": [sky.rotation.w, sky.rotation.x, sky.rotation.y, sky.rotation.z],
        "axes": { "north": [0.0, 0.0, 1.0], "map_center": [-1.0, 0.0, 0.0], "map_right": [0.0, -1.0, 0.0] },
        "surface": {
            "material": normalize_source_path(p4k, &planet.surface.path),
            "shader": planet.surface.shader,
            "specular": planet.surface.specular,
            "smoothness": 0.0,
            "climate_map": { "source": normalize_source_path(p4k, &planet.surface.climate_map), "image": climate },
            "near_colors": tables,
        },
        "sun": {
            "entity": sun.entity,
            "container": sun.container,
            "direction": sun.direction.to_array(),
            "distance": sun.distance,
            "angular_diameter": sun.angular_diameter,
            "color": sun.color,
            "brightness": sun.brightness,
            "curve_covers_distance": sun.curve_covers,
            "lamp_strength": sun.lamp_strength(),
        },
        "camera": {
            "position": shot.position.to_array(),
            "target": [0.0, 0.0, 0.0],
            "up": [0.0, 0.0, 1.0],
            "lens_mm": LENS_MM,
            "sensor_width_mm": SENSOR_WIDTH_MM,
            "resolution": PICTURE,
            "clip_start": shot.clip_start,
            "clip_end": shot.clip_end,
        },
    })
}
