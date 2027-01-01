//! The ground of an [`Area`] for its package: [`AreaGround::of`].
//!
//! The scene of an area stands on the ground: its origin is the ground at the centre of the area, +X is east, +Y is
//! north and +Z is up. The body is around a point far below it. So the numbers near the area are small, and
//! 32 bits are enough for them.
//!
//! The mesh of the area and of the rings around it has the height and the colours of the game ([`BodyGround`]). The colour depends on
//! the distance from the camera, so there are three, and the material mixes them ([`GroundFades`]). A tech v4 body also has the textures of its ground
//! ([`AreaTextures`]), with the colour and the smoothness under them and what says which one a point has, and a tech v5 body the images of its small cells
//! ([`AreaCells`]), with the three colours under them. At the end of the
//! rings height and colour go over into the smooth sphere and its colour from space. The sea is flat, at its own height.
//!
//! The system file has a body as it stands at one hour of its day, and most places are then in the dark or in a low
//! sun. So the package turns the body around its north axis, as its day does, until it is morning in the area
//! ([`MORNING`]). That is a choice, like the camera; `scene.json` has the angle.

use glam::{DMat3, DQuat, DVec3, EulerRot};
use serde_json::{Value as Json, json};
use starbreaker_gfx::uimesh_look::linear_to_srgb;
use starbreaker_nodes::{
    AreaColors, GROUND_CLIMATE, GROUND_COLOR, GROUND_COLOR_BARE, GROUND_COLOR_CLOSE, GROUND_COLOR_MIDDLE, GROUND_COLOR_ROCK, GROUND_COLOR_STONE, GROUND_GLOSS, GROUND_HEIGHT, GroundFades, MeshData, VertexLayer,
};
use starbreaker_p4k::MappedP4k;

use super::air::Air;
use super::ground::{Area, AreaCells, AreaMesh, AreaTextures, BodyGround, COVER_FADE, FULL_RELIEF, Faces, NO_RELIEF, TEXTURE_FADE};
use super::ground_view::GroundView;
use super::light_meter::Surroundings;
use super::objects::season_of_latitude;
use super::shot::{Shot, facing};
use super::sun::Sky;
use super::export::package_file;
use super::{Planet, planet_error};
use crate::Error;
use crate::decomposed::{OutputFiles, insert_binary_file};
use crate::pipeline::blend_assembly::{METERS_PER_UNIT, Place, units};

/// How far east of the area the sun stands, in degrees of longitude: half-way between sunrise and noon.
const MORNING: f64 = 45.0;

/// Steps of the climate and of the bedrock of a point from 0 to 1. Chosen.
const CLIMATE_STEPS: f32 = 16384.0;
const BEDROCK_STEPS: f32 = 256.0;

/// The place of the scene on the body, in the axes of the body and in metres.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Frame {
    /// East, north and up, as columns.
    axes: DMat3,
    origin: DVec3,
}

/// The area as the scene has it.
pub(super) struct AreaGround<'a> {
    pub area: &'a Area,
    frame: Frame,
    /// The height of the origin over the radius of the body, in metres.
    height: f64,
    /// Degrees that the body has turned since the hour of the system file.
    day_turn: f64,
    /// The metres from the camera between which the middle colour table comes in.
    middle_fade: [f64; 2],
    /// The same for the colour far away.
    far_fade: [f64; 2],
    /// The ground textures and the paths of their three images in the export.
    textures: Option<(Textures, [String; 3])>,
    /// From the axes of the scene to those of the star system.
    to_system: DQuat,
    /// To the sun, in the axes of the scene.
    pub sun: DVec3,
    pub shot: Shot,
    surroundings: Surroundings,
    pub mesh: MeshData,
    /// The smooth rest of the body, in its own axes and around its centre.
    pub rest: MeshData,
    /// The season in the middle of the area, 0 to 1 over a year: that of the plants in the colour of the ground far away.
    pub season: f64,
}

/// The ground textures of a body of either tech.
enum Textures {
    ByClimate(AreaTextures),
    OnCells(AreaCells),
}

/// The ground as it shows: the sea is flat.
struct Surface<'a> {
    ground: &'a BodyGround,
    radius: f64,
    /// Metres over the radius.
    sea: Option<f64>,
}

impl Surface<'_> {
    fn over(&self, height: f64) -> f64 {
        self.sea.map_or(height, |sea| height.max(sea))
    }

    /// The point of the surface in the direction `up`, from the centre of the body.
    fn point(&self, up: DVec3, step: f64) -> DVec3 {
        up * (self.radius + self.over(self.ground.height(up.to_array(), step)))
    }
}

/// The folder of the package of an area below `Packages/`.
pub(super) fn area_package(planet: &Planet, area: &Area) -> String {
    let [latitude, longitude] = area.place();
    format!("{}_{latitude:.2}_{longitude:.2}_{}km", planet.id, area.width() / 1000.0)
}

impl<'a> AreaGround<'a> {
    /// `sea_level` is in the values of the height map. It fails for a body whose ground is not known and for an area over
    /// the limit. It writes the images of the textures to `files`. `season` is that in the middle of the area.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn of(p4k: &MappedP4k, planet: &Planet, sky: &Sky, area: &'a Area, season: f64, sea_level: Option<f64>, files: &mut OutputFiles) -> Result<Self, Error> {
        if let Some(reason) = area.blocked() {
            return Err(planet_error(&planet.container, reason));
        }
        let view = GroundView::load(p4k, planet, season - season_of_latitude(area.centre().into()))?;
        let ground = &view.ground;
        let (scale, offset) = (f64::from(planet.height_scale), f64::from(planet.height_negative_offset));
        let surface = Surface { ground, radius: planet.radius.into(), sea: sea_level.map(|level| (level - offset) * scale) };
        let origin = surface.point(area.centre().into(), area.step());
        let frame = Frame { axes: area.axes(), origin };

        let on_cells = matches!(ground, BodyGround::V5(_));
        let mesh = AreaMesh::of(area);
        let points = mesh.collect(|point| {
            let (height, colors) = ground.point(point.up, point.step);
            let uncovered = colors.uncovered;
            let place = point.up * (surface.radius + surface.over(height) * point.relief) - origin;
            let soil = in_steps(colors.soil);
            // The last two are for the ground textures of the tech of the body.
            let (under, last_alpha) = if on_cells { ([colors.stone, colors.rock], colors.rock_shows) } else { ([colors.gloss, [0.0; 3]], 0.0) };
            let mut colors = [colors.far, colors.close, colors.middle, colors.bare, under[0], under[1]].map(|color| {
                let [red, green, blue] = color.map(|channel| to_byte(linear_to_srgb(channel)));
                [red, green, blue, to_byte(point.relief as f32)]
            });
            colors[5][3] = to_byte(last_alpha);
            if on_cells {
                colors[1][3] = to_byte(uncovered);
            }
            (place.to_array().map(units), colors, (height / scale + offset) as f32, soil)
        });
        let soils: Vec<_> = points.iter().map(|(.., soil)| *soil).collect();
        let textures = match ground {
            // The points of the square come first.
            BodyGround::V4(_) => AreaTextures::of(p4k, planet, &soils[..(area.side() as usize).pow(2)])?.map(Textures::ByClimate),
            BodyGround::V5(body) => Some(Textures::OnCells(AreaCells::of(p4k, &body.0, area)?)),
        };
        let textures = textures.map(|textures| {
            let package = area_package(planet, area);
            let images = match &textures {
                Textures::ByClimate(textures) => [("ground_textures.png", &textures.image), ("ground_bumps.png", &textures.bumps), ("ground_types.png", &textures.table)],
                Textures::OnCells(textures) => [("ground_textures.png", &textures.image), ("ground_bumps.png", &textures.bumps), ("ground_cells.png", &textures.cells)],
            };
            let paths = images.map(|(name, image)| insert_binary_file(files, package_file(&package, name), image.clone()));
            (textures, paths)
        });
        let under: &[&str] = match &textures {
            None => &[],
            Some((Textures::ByClimate(_), _)) => &[GROUND_COLOR_BARE, GROUND_GLOSS],
            Some((Textures::OnCells(_), _)) => &[GROUND_COLOR_BARE, GROUND_COLOR_STONE, GROUND_COLOR_ROCK],
        };
        let names = [GROUND_COLOR, GROUND_COLOR_CLOSE, GROUND_COLOR_MIDDLE].into_iter().chain(under.iter().copied());
        let mut layers: Vec<_> = names.enumerate()
            .map(|(index, name)| (name, VertexLayer::Color(points.iter().map(|(_, colors, ..)| colors[index]).collect())))
            .collect();
        if let Some((Textures::ByClimate(_), _)) = textures {
            layers.push((GROUND_CLIMATE, VertexLayer::Vector(soils)));
        }
        if sea_level.is_some() {
            layers.push((GROUND_HEIGHT, VertexLayer::Number(points.iter().map(|(_, _, height, _)| *height).collect())));
        }
        let vertices = points.into_iter().map(|(place, ..)| place).collect();
        let rest = mesh.rest.iter().map(|up| (*up * surface.radius).to_array().map(units)).collect();
        let with = |vertices, Faces { corners, offsets }: Faces, layers| MeshData { vertices, corners, offsets, layers };

        let sun = sky.rotation.inverse() * sky.sun.direction;
        let day_turn = sun.y.atan2(sun.x).to_degrees() - area.place()[1] - MORNING;
        let turned = sky.rotation * DQuat::from_rotation_z(day_turn.to_radians());
        let to_system = turned * DQuat::from_mat3(&frame.axes);
        let shot = Shot::of_area(surface.radius, area.width(), |south| {
            let up = (origin - frame.axes.y_axis * south).normalize();
            (frame.axes.transpose() * (surface.point(up, area.step()) - origin)).z
        });
        Ok(Self {
            area,
            frame,
            height: origin.length() - surface.radius,
            day_turn: day_turn.rem_euclid(360.0),
            middle_fade: planet.surface.middle_colors_fade(),
            far_fade: if on_cells { COVER_FADE } else { TEXTURE_FADE },
            textures,
            to_system,
            sun: to_system.inverse() * sky.sun.direction,
            surroundings: Surroundings::of(&view, origin + frame.axes * shot.position),
            shot,
            mesh: with(vertices, mesh.faces, layers),
            rest: with(rest, mesh.rest_faces, Vec::new()),
            season,
        })
    }

    /// Where the centre of the body is in the scene and how it is turned. The area has the same turn.
    pub(super) fn body(&self) -> Place {
        let turn = self.frame.axes.transpose();
        Place { position: (turn * -self.frame.origin).to_array(), rotation: euler(DQuat::from_mat3(&turn)) }
    }

    /// The origin of the scene, in metres from the centre of the body and in the axes of the body.
    pub(super) fn origin(&self) -> DVec3 {
        self.frame.origin
    }

    /// What the light meter of the game reads at the camera, for a sun of 1 W/m2 in front of the air. `air_radius` is the ground of the air in metres.
    pub(super) fn meter_light(&self, air: &Air, air_radius: f64) -> DVec3 {
        let [to_camera, sun] = [self.shot.position.normalize(), self.sun].map(|way| self.frame.axes * way);
        self.surroundings.light(air, air_radius, to_camera, sun).into_iter().sum()
    }

    /// The axes of the body in those of the scene.
    pub(super) fn body_axes(&self) -> [[f64; 3]; 3] {
        self.frame.axes.transpose().to_cols_array_2d()
    }

    /// [`Self::meter_light`] for each way to the sun, in the axes of the scene.
    pub(super) fn meter_lights<'b>(&'b self, air: &'b Air, air_radius: f64) -> impl Fn(DVec3) -> DVec3 + Sync + 'b {
        let skies = self.surroundings.skies(air, air_radius);
        let to_camera = self.frame.axes * self.shot.position.normalize();
        move |sun| self.surroundings.light_under(air, air_radius, &skies, to_camera, self.frame.axes * sun).into_iter().sum()
    }

    /// The colours of the ground, with lengths in Blender units and paths from the export root.
    pub(super) fn colors(&self) -> AreaColors<'_> {
        let units = |fade: [f64; 2]| fade.map(|metres| metres / METERS_PER_UNIT);
        let origin = self.frame.origin / METERS_PER_UNIT;
        AreaColors {
            fades: GroundFades { middle: units(self.middle_fade), far: units(self.far_fade) },
            textures: match &self.textures {
                Some((Textures::ByClimate(textures), images)) => Some(textures.nodes(images.each_ref().map(String::as_str), origin.to_array())),
                _ => None,
            },
            cells: match &self.textures {
                Some((Textures::OnCells(cells), images)) => Some(cells.nodes(images.each_ref().map(String::as_str), origin.to_array())),
                _ => None,
            },
        }
    }

    /// The XYZ Euler angles from the axes of the scene to those of the sky.
    pub(super) fn sky_turn(&self) -> [f64; 3] {
        euler(self.to_system)
    }

    /// The XYZ Euler angles from the axes of the sun lamp to those of a star with this rotation in the system.
    pub(super) fn star_turn(&self, rotation: DQuat) -> [f64; 3] {
        let [x, y, z] = facing(self.sun);
        let lamp = DQuat::from_euler(EulerRot::ZYX, z, y, x);
        euler(lamp.inverse() * self.to_system.inverse() * rotation)
    }

    /// The record `planet.area`. `name` is the object.
    pub(super) fn record(&self, name: &str) -> Json {
        let [latitude, longitude] = self.area.place();
        let DMat3 { x_axis: east, y_axis: north, z_axis: up } = self.frame.axes;
        let mut record = json!({
            "object": name,
            "latitude": latitude,
            "longitude": longitude,
            "width": self.area.width(),
            "step": self.area.step(),
            "points": self.mesh.vertices.len(),
            "origin": self.frame.origin.to_array(),
            "height": self.height,
            "axes": { "east": east.to_array(), "north": north.to_array(), "up": up.to_array() },
            "full_relief_to": FULL_RELIEF.to_degrees(),
            "relief_ends_at": NO_RELIEF.to_degrees(),
            "day_turn": self.day_turn,
            "season": self.season,
            "sun_direction": self.sun.to_array(),
            "layers": self.mesh.layers.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
            "colors": {
                "close": GROUND_COLOR_CLOSE,
                "middle": GROUND_COLOR_MIDDLE,
                "far": GROUND_COLOR,
                "close_to_middle": self.middle_fade,
                "to_far": self.far_fade,
            },
        });
        if let Some((textures, images)) = &self.textures {
            record["textures"] = match textures {
                Textures::ByClimate(textures) => textures.record(images),
                Textures::OnCells(cells) => cells.record(images),
            };
        }
        record
    }
}

/// The climate and the bedrock of a point with fewer digits, for a smaller file. A step of the climate is 1/128 of an entry of the table of the ground
/// textures: finer than the strip at its edge where the types mix. It goes down, so the point stays in its entry and on its side of the edge of bedrock.
fn in_steps([humidity, temperature, bedrock]: [f32; 3]) -> [f32; 3] {
    let down = |value: f32, steps: f32| (value * steps).floor() / steps;
    [down(humidity, CLIMATE_STEPS), down(temperature, CLIMATE_STEPS), down(bedrock, BEDROCK_STEPS)]
}

/// XYZ Euler angles in radians, as Blender has them.
pub(super) fn euler(turn: DQuat) -> [f64; 3] {
    let (z, y, x) = turn.to_euler(EulerRot::ZYX);
    [x, y, z]
}

fn to_byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use starbreaker_datacore::database::Database;

    use super::*;
    use crate::planet::export::METER;
    use crate::planet::light_meter::{at_sun, by_sun};
    use crate::planet::{find_place, find_planet, plan_area};

    #[test]
    fn a_point_keeps_its_entry_and_its_side_of_the_edge_of_bedrock() {
        for soil in [[0.123_456, 0.499_999, -0.000_1], [0.5, 0.503_9, 0.0], [1.0, 0.0, 0.000_1], [0.007_812_4, 0.007_812_5, -0.7]] {
            let [humidity, temperature, bedrock] = in_steps(soil);
            for (value, before) in [(humidity, soil[0]), (temperature, soil[1])] {
                assert!((value * 128.0).floor() == (before * 128.0).floor() && before - value < 1.0 / 16384.0, "{soil:?}: {value}");
            }
            assert_eq!(bedrock >= 0.0, soil[2] >= 0.0, "{soil:?}: {bedrock}");
        }
    }

    /// The camera and the sun of a package, worked out on the body from the latitude and the longitude, give the meter the same light. And the curves of
    /// the lamp have the light of the full rule for a sun at another place.
    #[test]
    fn the_meter_is_at_the_camera_and_follows_the_lamp() {
        let Some(path) = std::env::var_os("STARBREAKER_TEST_P4K").map(std::path::PathBuf::from)
            .or_else(|| starbreaker_common::discover::find_p4k().ok().map(|found| found.path)) else {
            eprintln!("Data.p4k not found, skipping");
            return;
        };
        let p4k = MappedP4k::open(path).unwrap();
        let dcb = p4k.read_file("Data\\Game2.dcb").unwrap();
        let db = Database::from_bytes(&dcb).unwrap();
        for (id, at) in [("stanton4", "-33.4535,-150.6182"), ("stanton2b", "-5.18,-5.67")] {
            let planet = find_planet(&p4k, id).unwrap();
            let (area, _) = plan_area(&p4k, &planet, find_place(&p4k, &db, &planet, at).unwrap(), 4000.0, Some(50.0)).unwrap();
            let sky = Sky::of(&p4k, &db, &planet).unwrap();
            let scene = AreaGround::of(&p4k, &planet, &sky, &area, 0.0, None, &mut OutputFiles::new()).unwrap();
            let air = Air::new(&planet.atmosphere, planet.air_radius()).unwrap();

            let [latitude, longitude] = area.place().map(f64::to_radians);
            let east = DVec3::new(-longitude.sin(), longitude.cos(), 0.0);
            let up = DVec3::new(latitude.cos() * longitude.cos(), latitude.cos() * longitude.sin(), latitude.sin());
            let north = up.cross(east);
            let on_body = |way: DVec3| east * way.x + north * way.y + up * way.z;
            let sun = on_body(scene.sun);
            // The sun is east of the area by the hour of the package.
            let hour = (sun.y.atan2(sun.x) - longitude).to_degrees().rem_euclid(360.0);
            assert!((hour - MORNING).abs() < 1e-6, "{id}: {hour}");
            let view = GroundView::load(&p4k, &planet, 0.0).unwrap();
            let camera = up * view.surface(up, area.step()) + on_body(scene.shot.position);
            let to_camera = on_body(scene.shot.position).normalize();
            let wanted: DVec3 = Surroundings::of(&view, camera).light(&air, planet.air_radius(), to_camera, sun).into_iter().sum();
            let light = scene.meter_light(&air, planet.air_radius());
            assert!((light / wanted - 1.0).abs().max_element() < 1e-3, "{id}: {light}, wanted {wanted}");

            let start = std::time::Instant::now();
            let lights = scene.meter_lights(&air, planet.air_radius());
            let steps = by_sun(|sun| METER.dot(lights(sun)), (scene.sun, METER.dot(light)));
            let time = start.elapsed();
            assert!((at_sun(&steps, scene.sun) / METER.dot(light) - 1.0).abs() < 1e-9);
            let full = |sun: DVec3| METER.dot(scene.surroundings.light(&air, planet.air_radius(), to_camera, on_body(sun)).into_iter().sum());
            let mut worst = 0.0f64;
            for height in [60.0, 33.0, 6.0, 1.0, -4.0f64] {
                for side in [20.0, 110.0, 200.0, 290.0f64] {
                    let ((z, flat), (y, x)) = (height.to_radians().sin_cos(), side.to_radians().sin_cos());
                    let sun = DVec3::new(x * flat, y * flat, z);
                    let (ours, full) = (at_sun(&steps, sun), full(sun));
                    println!("{id}: sun at {height} degrees, side {side}: curves {ours:.5}, full rule {full:.5}, off by {:.2} %", (ours / full - 1.0) * 100.0);
                    // A moon with little air has no light to follow under the horizon.
                    if full > 1e-3 {
                        worst = worst.max((ours / full - 1.0).abs());
                    }
                }
            }
            println!("{id}: worst {worst:.4}, {time:?} for the curves");
            assert!(worst < 0.01, "{id}: {worst}");
        }
    }
}
