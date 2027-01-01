//! Writes the package of a body: [`export_planet`], and [`export_planet_area`] with the relief of one [`Area`] and the
//! objects of an [`ObjectPlan`].
//! [`insert_package`] is also for the package of a star.
//!
//! `scene.blend` opens and renders in Blender with no add-on. `scene.json` has the numbers behind
//! it, in metres. The contract is the chapter "Planet packages" in
//! `docs/decomposed-export-contract.md`.

use std::path::Path;

use glam::DVec3;
use serde_json::{Value as Json, json};
use starbreaker_datacore::database::Database;
use starbreaker_nodes::{self as nodes, AirInside, Display, Ground, GroundFog};
use starbreaker_p4k::MappedP4k;

use super::Area;
use super::air::Air;
use super::air_images::{AirImages, image_inside, image_of_sky};
use super::area_export::{AreaGround, area_package, euler};
use super::chart::chart_at;
use super::cloud_export::CloudImages;
use super::images::{color_exr, height_exr, table_exr, values_exr};
use super::light_meter::{by_sun, share};
use super::object_export::ObjectFiles;
use super::sea::{Sea, SeaLook, SeaPart};
use super::shot::{LENS_MM, PICTURE, SENSOR_WIDTH_MM, Shot, facing};
use super::sun::Sky;
use super::star::find_star;
use super::{ColorMip, ObjectPlan, Planet, far_colors, planet_error, shadow_texel, stem};
use crate::Error;
use crate::decomposed::{OutputFiles, insert_binary_file, insert_json_file, normalize_source_path, replace_extension};
use crate::pipeline::{DecomposedExport, ObjectAir};
use crate::pipeline::blend_assembly::{AreaScene, BodySurface, METERS_PER_UNIT, Place, PlanetAir, PlanetBody, PlanetScene, SUN_DISC, SunDisc, SunLamp, area_object, units};
use crate::skybox::export_world;

/// How far from the centre the sun lamp stands, in radii. A sun lamp lights the same from each
/// place; here it is outside the body and in sight.
const LAMP_PLACE: f64 = 1.5;
/// The luminance weights of the light meter of the game.
pub(super) const METER: DVec3 = DVec3::new(0.2126, 0.7152, 0.0722);

/// Export-root-relative path of the `scene.json` of a body.
pub fn planet_scene_path(planet: &Planet) -> String {
    package_file(&planet.id, "scene.json")
}

/// Export-root-relative path of the `scene.json` of an area.
pub fn area_scene_path(planet: &Planet, area: &Area) -> String {
    package_file(&area_package(planet, area), "scene.json")
}

pub(super) fn package_file(id: &str, file: &str) -> String {
    format!("Packages/{id}/{file}")
}

/// The files of the package of a body.
///
/// It fails for a body whose system folder has no sky, no star or no placement of the body: the
/// package has no made-up light.
pub fn export_planet(p4k: &MappedP4k, db: &Database, planet: &Planet) -> Result<DecomposedExport, Error> {
    export(p4k, db, planet, None, 0.0, None)
}

/// The files of the package of a body with the real height of `area`. It is a package of its own, beside that of the
/// body.
///
/// `season`, 0 to 1 over a year, is that in the middle of the area: of the scene and of the plants in the colour of the ground far away.
///
/// `objects` are the rocks, trees and plants of the area, with the export root: the models share its index of shader graphs with
/// the packages that are there. `None`: the area has only its ground.
///
/// It fails too for a body whose ground is not known ([`super::Ground`]), for an area with too many points, and for too many
/// objects or those of another area.
pub fn export_planet_area(
    p4k: &MappedP4k, db: &Database, planet: &Planet, area: &Area, season: f64, objects: Option<(&ObjectPlan, &Path)>,
) -> Result<DecomposedExport, Error> {
    export(p4k, db, planet, Some(area), season, objects)
}

fn export(
    p4k: &MappedP4k, db: &Database, planet: &Planet, area: Option<&Area>, season: f64, objects: Option<(&ObjectPlan, &Path)>,
) -> Result<DecomposedExport, Error> {
    let sources = GroundSources::of(p4k, planet)?;
    let sky = Sky::of(p4k, db, planet)?;
    let mut files = OutputFiles::new();
    let images = sources.export(p4k, planet, &mut files)?;
    let sea = SeaImages::export(p4k, planet, &mut files)?;
    let radius = f64::from(planet.radius);
    let level = sea.as_ref().map(|sea| sea.sea.level);
    let area = area.map(|area| Ok::<_, Error>((area_package(planet, area), AreaGround::of(p4k, planet, &sky, area, season, level, &mut files)?))).transpose()?;
    let package = area.as_ref().map_or(&planet.id, |(package, _)| package);
    // The scene of an area has the sun and the body in its own axes.
    let (shot, body, sun_direction) = match &area {
        Some((_, area)) => (area.shot, area.body(), area.sun),
        None => (Shot::of(radius, sky.sun.direction), Place { rotation: euler(sky.rotation), ..Place::default() }, sky.sun.direction),
    };
    let from_centre = (shot.position - DVec3::from_array(body.position)).length();
    let sky = Sky { sun: sky.sun.seen_from(from_centre - radius, planet.atmosphere.sun_by_altitude), ..sky };
    let chart = chart_at(p4k, db, planet, from_centre, &sky.sun.container, sky.sun.distance, &mut files)?;
    let air = Air::new(&planet.atmosphere, planet.air_radius())
        .and_then(|air| match &planet.volume_clouds {
            Some(clouds) if planet.atmosphere.new_multiscatter => air.under(clouds, planet.air_radius()),
            _ => Ok(air),
        })
        .map_err(|reason| planet_error(&planet.container, reason))?;
    let no_air = || planet_error(&planet.container, "the air could not be written as EXR");
    // The ground that you see, in radii of the ground of the air.
    let ground = radius / planet.air_radius();
    let air_images = AirImages::of(&air, ground).ok_or_else(no_air)?;
    let clouds = CloudImages::export(p4k, planet, &air, &mut files)?;
    let container = normalize_source_path(p4k, &planet.container);
    let [rayleigh, mie, light] = [("rayleigh", air_images.rayleigh), ("mie", air_images.mie), ("light", air_images.light)]
        .map(|(name, image)| insert_binary_file(&mut files, replace_extension(&container, &format!(".air_{name}.exr")), image));
    // The camera of an area can be inside the air, and the clouds are in it. Only an area has ground at more than one height.
    let mut image_in_air = |name: &str, image: Option<Vec<u8>>| {
        Ok::<_, Error>(insert_binary_file(&mut files, replace_extension(&container, &format!(".air_{name}.exr")), image.ok_or_else(no_air)?))
    };
    let light_inside = (area.is_some() || clouds.is_some()).then(|| image_in_air("inside", image_inside(&air))).transpose()?;
    let sky_inside = area.is_some().then(|| image_in_air("sky", image_of_sky(&air))).transpose()?;
    let sunlight = DVec3::from_array(sky.sun.color) * sky.sun.lamp_strength();
    let ground_radius = units(planet.air_radius()).into();
    // Only a camera in the air sees the low fog, and it starts there in an area.
    let fog = area.as_ref().zip(planet.ground_fog.as_ref()).map(|((_, area), fog)| {
        let sky_tint = planet.atmosphere.sky_tint_under_fog();
        let nodes = fog.nodes(planet.air_radius(), planet.volume_clouds.is_some(), sky_tint, area.body_axes()).map_err(|reason| planet_error(&planet.container, reason))?;
        let Some(nodes) = nodes else { return Ok(None) };
        let source = normalize_source_path(p4k, &fog.textures.map);
        let image = insert_binary_file(&mut files, replace_extension(&source, ".exr"), values_exr(p4k, &fog.textures.map)?);
        Ok::<_, Error>(Some((source, image, nodes)))
    }).transpose()?.flatten();
    // Only the sky of an area has the glow.
    let glow = area.as_ref().map(|_| {
        let disc = sky.sun.angular_diameter / 2.0;
        air.sun_glow(&planet.atmosphere.sun_halo, planet.air_radius(), disc, sunlight).map_err(|reason| planet_error(&planet.container, reason))
    }).transpose()?.flatten();
    // Only the surfaces of an area read the second image.
    let inside = light_inside.as_deref().map(|light| AirInside {
        fog: fog.as_ref().map(|(_, map, fog)| GroundFog { map, ..*fog }),
        glow,
        ..air.inside([light, sky_inside.as_deref().unwrap_or_default()], ground_radius, sunlight)
    });
    let objects = area.as_ref().zip(light_inside.clone()).zip(objects).map(|(((_, area), image), objects)| {
        let object_air = ObjectAir {
            image,
            fog_map: fog.as_ref().map(|(_, map, _)| map.clone()),
            air: AirInside { fog: fog.as_ref().map(|(_, _, fog)| *fog), ..air.inside(["", ""], ground_radius, sunlight) },
            meters_per_unit: METERS_PER_UNIT,
            shadow_texel: shadow_texel(p4k)?,
        };
        ObjectFiles::of(p4k, db, planet, area.area, package, objects, object_air).map(|files| (files, area.origin()))
    }).transpose()?;
    let sun_color = air.sun_color.to_array();
    // The camera looks at the origin of the scene. From space there is no air in front of the sun, and the body is less than 1 % of the light.
    let in_space = |sun: DVec3| DVec3::splat(share(shot.position.normalize(), sun));
    let on_ball = match &area {
        Some((_, area)) => area.meter_light(&air, planet.air_radius()),
        None => in_space(sun_direction),
    };
    let light_on_ground = METER.dot(sky.sun.light() * on_ball);
    // For a lamp of the strength 1: see `Sun::lamp_strength`.
    let in_meter = METER * DVec3::from_array(sky.sun.color) / std::f64::consts::PI;
    let own = (sun_direction, light_on_ground / sky.sun.lamp_strength());
    let sun_steps = match &area {
        Some((_, area)) => {
            let lights = area.meter_lights(&air, planet.air_radius());
            by_sun(|sun| in_meter.dot(lights(sun)), own)
        }
        None => by_sun(|sun| in_meter.dot(in_space(sun)), own),
    };
    let air = PlanetAir { rayleigh: &rayleigh, mie: &mie, light: &light, top: air.top / ground, mie_g: air.mie_g };
    let world = export_world(p4k, &sky.container, &mut files)?;

    // The camera of an area looks at its sky, so the sun has a disc there.
    let star = area.as_ref().map(|(_, area)| {
        let container = &sky.sun.container;
        let star = find_star(p4k, db, stem(container))?.ok_or_else(|| planet_error(container, "no star is in it"))?;
        let image = star.export_image(p4k, &mut files)?;
        let turn = area.star_turn(star.rotation);
        Ok::<_, Error>((star, image, turn))
    }).transpose()?;
    let place = |position: DVec3| Place { position: position.to_array(), rotation: facing(position.normalize()) };
    let (sky_image, sky_strength) = world_sky(&planet.container, &world)?;
    let scene = PlanetScene {
        package,
        body: &planet.id,
        radius,
        body_rotation: body.rotation,
        area: area.as_ref().zip(inside).zip(star.as_ref()).map(|(((_, area), air), (star, image, turn))| AreaScene {
            body_position: body.position, sky_turn: area.sky_turn(), ground: &area.mesh, rest: &area.rest, colors: area.colors(), air,
            sun_disc: SunDisc { surface: star.nodes(image.as_deref()), rotation: *turn }, season: area.season,
        }),
        surface: BodySurface::Planet(PlanetBody {
            ground: images.ground(),
            sea: sea.as_ref().map(|sea| sea.nodes(planet)),
            reflectance: planet.surface.specular,
            air,
            clouds: clouds.as_ref().zip(inside).map(|(clouds, inside)| clouds.scene(&air, inside)),
            sun: SunLamp {
                place: place(sun_direction * radius * LAMP_PLACE),
                color: sky.sun.color,
                strength: sky.sun.lamp_strength(),
                angle: sky.sun.angular_diameter,
            },
        }),
        camera: place(shot.position),
        lens_mm: LENS_MM,
        sensor_width_mm: SENSOR_WIDTH_MM,
        clip_start: shot.clip_start,
        clip_end: shot.clip_end,
        picture: PICTURE,
        sky: sky_image,
        sky_strength,
        display: Some(Display { chart: &chart.image, light_on_ground, by_sun: &sun_steps }),
        placed: objects.as_ref().and_then(|(objects, origin)| objects.scene(*origin, Place { rotation: body.rotation, ..Place::default() })),
    };
    let blend = scene.write()?;
    let mut record = planet_record(p4k, planet, &sky, &shot, &images, sea.as_ref(), &air);
    record["air"]["sun_color"] = json!(sun_color);
    record["display"] = json!({ "default": "game", "chart": chart.record, "light_on_ground": light_on_ground });
    if let Some(clouds) = &clouds {
        record["clouds"] = clouds.record(p4k, planet);
    }
    if let Some((_, area)) = &area {
        record["area"] = area.record(&area_object(&planet.id));
    }
    if let Some((star, image, _)) = &star {
        record["sun"]["disc"] = json!({ "object": SUN_DISC, "light": star.light(), "image": image });
    }
    for (name, image) in [("inside", &light_inside), ("sky", &sky_inside)] {
        if let Some(image) = image {
            record["air"][name] = json!(image);
        }
    }
    if let Some(glow) = &glow {
        record["air"]["sun_glow"] = json!({ "intensity": glow.amount, "g": glow.g, "height_scale": glow.scale * planet.air_radius() });
    }
    if let Some((source, image, fog)) = &fog {
        let [bottom, height] = [fog.bottom, fog.height].map(|length| length * planet.air_radius());
        record["air"]["ground_fog"] = json!({ "source": source, "image": image, "lowest_top": bottom, "highest_top": bottom + height, "dims_sun": fog.dims_sun, "dims_sky": fog.sky_tint.is_some() });
    }
    if let Some((objects, _)) = &objects {
        record["objects"] = objects.record();
    }
    insert_package(&mut files, package, &planet.id, "planet", blend, world, record);
    let export = files.into_export();
    match objects {
        Some((objects, _)) => objects.add_to(export),
        None => Ok(export),
    }
}

/// The image and the strength of a sky record. `container` is the body, for the error.
pub(super) fn world_sky<'a>(container: &str, world: &'a Json) -> Result<(&'a str, f64), Error> {
    let lacks = |key: &str| planet_error(container, format!("the sky record has no {key}"));
    let image = world["environment"].as_str().ok_or_else(|| lacks("environment"))?;
    Ok((image, world["strength"].as_f64().ok_or_else(|| lacks("strength"))?))
}

/// Adds the files of the folder `Packages/<package>/`. `id` is the body, `kind` is the `assembly_kind` and the key of the
/// `record` in `scene.json`.
pub(super) fn insert_package(files: &mut OutputFiles, package: &str, id: &str, kind: &str, blend: Vec<u8>, world: Json, record: Json) {
    insert_binary_file(files, package_file(package, "scene.blend"), blend);
    insert_json_file(files, package_file(package, "scene.json"), manifest(package, id, kind, world, record));
    insert_json_file(files, package_file(package, "palettes.json"), json!({ "version": 1, "palettes": [] }));
    insert_json_file(files, package_file(package, "liveries.json"), json!({ "version": 1, "liveries": [] }));
}

/// What the far pass of the game reads for the colour of a body.
#[derive(Debug, PartialEq)]
pub(super) enum GroundSources<'a> {
    /// The P4k path of the climate map, and two levels of the far colour table.
    Rock { climate: &'a str, levels: [ColorMip; 2] },
    /// The P4k paths of the cloud map and of the tint gradient.
    Gas { clouds: &'a str, tint: &'a str },
}

impl<'a> GroundSources<'a> {
    pub(super) fn of(p4k: &MappedP4k, planet: &'a Planet) -> Result<Self, Error> {
        let lacks = |reason| planet_error(&planet.container, reason);
        if planet.gas_giant {
            let clouds = planet.volume_clouds.as_ref().ok_or_else(|| lacks("a gas giant with no volCloudParams"))?;
            let tint = clouds.tint_gradient.as_deref().ok_or_else(|| lacks("a gas giant with no TintGradientMap"))?;
            return Ok(Self::Gas { clouds: &clouds.property_map, tint });
        }
        let mut mips = far_colors(p4k, planet)?.mips.into_iter();
        let (Some(first), Some(second)) = (mips.next(), mips.next()) else {
            return Err(lacks("nearColorGlossLUT has no mip1"));
        };
        Ok(Self::Rock { climate: &planet.surface.climate_map, levels: [first, second] })
    }

    /// Writes the images below `Data/`.
    fn export(&self, p4k: &MappedP4k, planet: &Planet, files: &mut OutputFiles) -> Result<GroundImages, Error> {
        let source = |path: &str| normalize_source_path(p4k, path);
        let image = |path: &str| replace_extension(&source(path), ".exr");
        match self {
            Self::Rock { climate, levels } => {
                let map = insert_binary_file(files, image(climate), values_exr(p4k, climate)?);
                let mut write_level = |mip: usize| {
                    let name = replace_extension(&source(&planet.container), &format!(".near_colors_mip{mip}.exr"));
                    let texels = table_exr(&levels[mip])
                        .ok_or_else(|| planet_error(&planet.container, format!("mip {mip} of the far colour table could not be written as EXR")))?;
                    Ok::<_, Error>(insert_binary_file(files, name, texels))
                };
                let tables = [write_level(0)?, write_level(1)?];
                Ok(GroundImages::Rock { source: source(climate), climate: map, tables })
            }
            Self::Gas { clouds, tint } => Ok(GroundImages::Gas {
                sources: [source(clouds), source(tint)],
                clouds: insert_binary_file(files, image(clouds), values_exr(p4k, clouds)?),
                tint: insert_binary_file(files, image(tint), color_exr(p4k, tint)?),
            }),
        }
    }
}

/// The exported images of [`GroundSources`] and the game files they came from, as export paths.
enum GroundImages {
    Rock { source: String, climate: String, tables: [String; 2] },
    Gas { sources: [String; 2], clouds: String, tint: String },
}

impl GroundImages {
    fn ground(&self) -> Ground<'_> {
        match self {
            Self::Rock { climate, tables: [first, second], .. } => Ground::Rock { climate, colors: [first, second] },
            Self::Gas { clouds, tint, .. } => Ground::Gas { clouds, tint },
        }
    }

    /// Adds the images to the record `surface`.
    fn record(&self, surface: &mut Json) {
        match self {
            Self::Rock { source, climate, tables } => {
                surface["climate_map"] = json!({ "source": source, "image": climate });
                surface["near_colors"] = json!(tables);
            }
            Self::Gas { sources: [cloud_source, tint_source], clouds, tint } => {
                surface["cloud_map"] = json!({ "source": cloud_source, "image": clouds });
                surface["tint_gradient"] = json!({ "source": tint_source, "image": tint });
            }
        }
    }
}

/// A sea and its exported images, as export paths.
struct SeaImages {
    sea: Sea,
    height: String,
    height_size: [u32; 2],
    /// Only a frozen sea has this image: it is empty for water.
    snow_share: String,
}

impl SeaImages {
    /// Writes the images below `Data/`. `None` for a body with no sea.
    fn export(p4k: &MappedP4k, planet: &Planet, files: &mut OutputFiles) -> Result<Option<Self>, Error> {
        let Some(sea) = Sea::load(p4k, planet)? else { return Ok(None) };
        let source = &planet.surface.height_map;
        let (height, height_size) = height_exr(p4k, source)?;
        let height = insert_binary_file(files, replace_extension(&normalize_source_path(p4k, source), ".exr"), height);
        let snow_share = match &sea.look {
            SeaLook::Ice(ice) => {
                let snow = ice.snow_rule.png().ok_or_else(|| planet_error(&planet.container, "the snow of the sea could not be written as PNG"))?;
                insert_binary_file(files, replace_extension(&normalize_source_path(p4k, &planet.container), ".sea_snow.png"), snow)
            }
            SeaLook::Water(_) => String::new(),
        };
        Ok(Some(Self { sea, height, height_size, snow_share }))
    }

    fn nodes(&self, planet: &Planet) -> nodes::Sea<'_> {
        let part = |part: SeaPart| nodes::SeaPart {
            albedo: part.albedo.map(f64::from), reflectance: part.reflectance.map(f64::from), smoothness: part.smoothness.into(),
        };
        let look = match &self.sea.look {
            SeaLook::Ice(sea) => nodes::SeaLook::Ice(nodes::Ice {
                snow_share: &self.snow_share, ice: part(sea.ice), ice_under_snow: sea.ice_under_snow.map(f64::from), snow: part(sea.snow),
            }),
            SeaLook::Water(sea) => nodes::SeaLook::Water(nodes::Water {
                shore: sea.shore.map(f64::from), deep: sea.deep.map(f64::from),
                full_depth: f64::from(sea.full_depth) / f64::from(planet.height_scale),
            }),
        };
        nodes::Sea { height: &self.height, height_size: self.height_size, level: self.sea.level, look }
    }

    /// The record `surface.sea`.
    fn record(&self, p4k: &MappedP4k, planet: &Planet) -> Json {
        let mut record = json!({
            "material": planet.ocean.as_ref().map(|ocean| normalize_source_path(p4k, &ocean.material)),
            "level": self.sea.level,
            "height_map": { "source": normalize_source_path(p4k, &planet.surface.height_map), "image": self.height, "scale": planet.height_scale },
        });
        match &self.sea.look {
            SeaLook::Ice(sea) => {
                let part = |part: SeaPart| json!({ "albedo": part.albedo, "specular": part.reflectance, "smoothness": part.smoothness });
                record["snow_share"] = json!({ "source": normalize_source_path(p4k, &sea.snow_mask), "image": self.snow_share });
                record["ice"] = part(sea.ice);
                record["ice"]["albedo_under_snow"] = json!(sea.ice_under_snow);
                record["snow"] = part(sea.snow);
            }
            SeaLook::Water(sea) => record["water"] = json!({ "shore_albedo": sea.shore, "albedo": sea.deep, "full_depth": sea.full_depth }),
        }
        record
    }
}

/// `scene.json`: the frame of each package, with no ship parts, and the `record` of the body.
fn manifest(package: &str, id: &str, kind: &str, world: Json, record: Json) -> Json {
    let mut manifest = json!({
        "version": 2,
        "export_kind": "Decomposed",
        "assembly_kind": kind,
        "package_rule": {
            "root": "caller_selected_export_root",
            "package_dir": format!("Packages/{package}"),
            "paths_are_relative_to_export_root": true,
            "shared_asset_root": "Data",
            "normalized_p4k_relative_paths": true,
        },
        "root_entity": {
            "entity_name": id,
            "geometry_path": null,
            "material_path": null,
            "mesh_asset": null,
            "material_sidecar": null,
            "palette_id": null,
        },
        "children": [],
        "interiors": [],
        "world": world,
    });
    manifest[kind] = record;
    manifest
}

/// The record `camera`: metres from the origin of the scene.
pub(super) fn camera_record(shot: &Shot) -> Json {
    json!({
        "position": shot.position.to_array(),
        "target": [0.0, 0.0, 0.0],
        "up": [0.0, 0.0, 1.0],
        "lens_mm": LENS_MM,
        "sensor_width_mm": SENSOR_WIDTH_MM,
        "resolution": PICTURE,
        "clip_start": shot.clip_start,
        "clip_end": shot.clip_end,
    })
}

/// The record `planet` of `scene.json`. Lengths are in metres.
fn planet_record(p4k: &MappedP4k, planet: &Planet, sky: &Sky, shot: &Shot, images: &GroundImages, sea: Option<&SeaImages>, air: &PlanetAir) -> Json {
    let sun = &sky.sun;
    let mut surface = json!({
        "material": normalize_source_path(p4k, &planet.surface.path),
        "shader": planet.surface.shader,
        "specular": planet.surface.specular,
        "smoothness": 0.0,
    });
    images.record(&mut surface);
    if let Some(sea) = sea {
        surface["sea"] = sea.record(p4k, planet);
    }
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
        "surface": surface,
        "air": {
            "ground_radius": planet.air_radius(),
            "top_radius": air.top * f64::from(planet.radius),
            "mie_g": air.mie_g,
            "rayleigh": air.rayleigh,
            "mie": air.mie,
            "light": air.light,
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
            "altitude_factor": sun.altitude_factor,
            "lamp_strength": sun.lamp_strength(),
        },
        "camera": camera_record(shot),
    })
}
