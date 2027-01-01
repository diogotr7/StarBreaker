//! The `scene.blend` of a planet package or a star package: [`PlanetScene::write`].
//!
//! It has the body (a smooth sphere around the origin), the camera and the sky of the star system as
//! the world. A planet has its air too (a shell around it that turns with the sun) and one sun lamp, and a
//! sea of water or an area has three empties that turn with the sun;
//! a star has neither, its surface gives light. The clouds of a planet are in a collection of their own (`planet_clouds.rs`),
//! and so is the air under them. Placed rocks, trees and plants: `placed_objects.rs`. One Blender unit is [`METERS_PER_UNIT`] metres. The axes of the scene
//! are those of the star system; the body object has the rotation of the body.
//!
//! With an area ([`AreaScene`]) the scene stands on the ground instead: the area is a second object at the origin, and the body is around a
//! point below it, without the part of its sphere that the area covers. Its camera sees the disc of the sun too (`planet_sun_disc.rs`).

use starbreaker_blend::dna::Record;
use starbreaker_blend::node_tree::NodeTree;
use starbreaker_blend::{startup_ui_through_camera, PtrAlloc};
use starbreaker_nodes::{
    lamp_followers, write_sphere, AirInside, AirShell, AreaColors, Camera, Display, Ground, GroundAir, GroundCells, GroundFog, GroundTextures, Ice, Library, MeshData, PlanetSurface, SceneObject, Sea, SeaLook, Shows, StarImage, StarSurface, Sun, HIDE_RAYCAST, HIDE_SHADOW,
};

use super::placed_objects::PlacedScene;
use super::planet_clouds::{write_collection, CloudSun, PlanetClouds};
use super::planet_sun_disc::SunDisc;
use super::scene_materials::SceneMaterial;
use super::scene_world::Skybox;
use super::*;

/// One Blender unit in metres. The scene is in kilometres because Blender's viewport and Cycles
/// keep positions in 32-bit floats, and a planet is a million metres wide.
pub(crate) const METERS_PER_UNIT: f64 = 1000.0;
/// `USER_UNIT` index of the kilometre in Blender's list of metric lengths.
const LENGTH_IN_KILOMETRES: f64 = 0.0;
/// `R_DOCOMP` of `r.scemode`: a render goes through the compositor.
const RENDER_COMPOSITED: i64 = 1 << 6;

/// Where an object is: metres from the centre of the body, and XYZ Euler angles in radians.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Place {
    pub position: [f64; 3],
    pub rotation: [f64; 3],
}

/// What the body looks like. Image paths are relative to the export root.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum BodySurface<'a> {
    Planet(PlanetBody<'a>),
    Star(StarSurface<'a>),
}

/// A body that its sun lights.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PlanetBody<'a> {
    pub ground: Ground<'a>,
    pub sea: Option<Sea<'a>>,
    pub reflectance: [f32; 3],
    pub air: PlanetAir<'a>,
    pub clouds: Option<PlanetClouds<'a>>,
    pub sun: SunLamp,
}

/// The sun lamp of a planet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SunLamp {
    pub place: Place,
    pub color: [f64; 3],
    pub strength: f64,
    pub angle: f64,
}

/// The air of a planet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PlanetAir<'a> {
    /// The images: `starbreaker_nodes::AirLayout` says what they hold.
    pub rayleigh: &'a str,
    pub mie: &'a str,
    pub light: &'a str,
    /// The radius of its top, in radii of the body.
    pub top: f64,
    pub mie_g: f64,
}

/// The part of a planet that has relief, and the place of the scene on the body.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct AreaScene<'a> {
    /// The centre of the body, in metres from the origin of the scene.
    pub body_position: [f64; 3],
    /// XYZ Euler angles, in radians, from the axes of the scene to those of the sky.
    pub sky_turn: [f64; 3],
    /// Around the origin of the scene, in Blender units and in the axes of the body.
    pub ground: &'a MeshData,
    /// The sphere of the body without that part, around its centre.
    pub rest: &'a MeshData,
    /// Lengths are in Blender units, and the paths of the images are relative to the export root.
    pub colors: AreaColors<'a>,
    /// For a camera near the ground. The path of its image is relative to the export root.
    pub air: AirInside<'a>,
    /// The season that the plants have in the colour of the ground far away, 0 to 1 over a year. The scene starts with it.
    pub season: f64,
    pub sun_disc: SunDisc<'a>,
}

/// The content of the scene. Lengths are in metres, image paths are relative to the export root.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PlanetScene<'a> {
    /// The folder of the package below `Packages/`.
    pub package: &'a str,
    pub body: &'a str,
    pub radius: f64,
    pub body_rotation: [f64; 3],
    /// Only for a planet.
    pub area: Option<AreaScene<'a>>,
    pub surface: BodySurface<'a>,
    pub camera: Place,
    pub lens_mm: f64,
    pub sensor_width_mm: f64,
    pub clip_start: f64,
    pub clip_end: f64,
    pub picture: [u32; 2],
    pub sky: &'a str,
    pub sky_strength: f64,
    /// The display of the game. `None`: the scene is shown as a new Blender file, through AgX. The path of its chart is relative to the export root.
    pub display: Option<Display<'a>>,
    pub placed: Option<PlacedScene<'a>>,
}

/// The name of a collection and its objects.
type Group = (String, Vec<u64>);

/// Metres to Blender units.
pub(crate) fn units(metres: f64) -> f32 {
    (metres / METERS_PER_UNIT) as f32
}

/// An object at a place, with no parent.
pub(super) fn object<'a>(name: &'a str, shows: Shows<'a>, place: Place) -> SceneObject<'a> {
    SceneObject {
        name, shows, parent: 0, location: place.position.map(units), rotation: place.rotation.map(|angle| angle as f32),
        scale: [1.0; 3], turns_with: 0, hidden_from: 0, index: 0, wire: false, properties: Vec::new(), followers: Vec::new(),
    }
}

/// The name of the area object of a body.
pub(crate) fn area_object(body: &str) -> String {
    format!("{body} Area")
}

impl PlanetScene<'_> {
    /// The bytes of the file, packed as each `scene.blend`.
    pub(crate) fn write(&self) -> Result<Vec<u8>, Error> {
        let mut ptrs = PtrAlloc::new(0x1000);
        // The objects first: the collection, the views and the materials need their addresses.
        let [mesh, camera_data, material_ptr] = std::array::from_fn(|_| ptrs.alloc());
        let mut blocks = Vec::new();
        let turned = Place { rotation: self.body_rotation, position: self.area.map_or([0.0; 3], |area| area.body_position) };
        let body = object(self.body, Shows::Mesh { ptr: mesh, slots: &[0] }, turned).write(&mut ptrs, &mut blocks);
        let mut objects = vec![body];
        let (mut library, mut groups) = (Library::default(), Vec::new());
        let (tree, air_shell, lamp) = match self.surface {
            BodySurface::Planet(planet) => {
                let (tree, shell, lamp) = self.write_planet(&planet, &mut ptrs, &mut library, &mut objects, &mut groups, &mut blocks)?;
                (tree, self.area.map(|_| shell), Some(lamp))
            }
            BodySurface::Star(star) => (self.star_tree(&star, &mut ptrs, &mut library), None, None),
        };
        let linked = self.placed.map(|placed| self.write_placed(&placed, air_shell, &mut ptrs, &mut objects, &mut blocks)).transpose()?;
        let camera = object("Camera", Shows::Camera(camera_data), self.camera).write(&mut ptrs, &mut blocks);
        objects.push(camera);
        let material = SceneMaterial::plain(&mut ptrs, tree);
        let sky = Skybox::new(&mut ptrs, self.package, self.sky.to_owned(), self.sky_strength, self.area.map_or([0.0; 3], |area| area.sky_turn));

        let scene = ptrs.alloc();
        let compositor = self.display.map(|display| library.display_tree(&mut ptrs, scene, lamp, &Display { chart: &self.from_package(display.chart), ..display }));

        let mut out = BLEND_MAGIC.to_vec();
        self.write_scene(&mut out, &mut ptrs, scene, compositor, &objects, &groups, camera, &sky)?;
        out.extend(blocks);
        material.write(&mut out, self.body, material_ptr)?;
        match self.area {
            Some(area) => area.rest.write(&mut ptrs, &mut out, mesh, self.body, material_ptr),
            None => write_sphere(&mut ptrs, &mut out, mesh, self.body, units(self.radius), material_ptr),
        }
        let written = library.write(&mut out);
        written.map_err(|error| Error::Other(format!("node groups of the planet scene: {error}")))?;
        Camera {
            name: "Camera", lens: self.lens_mm as f32, sensor_width: self.sensor_width_mm as f32, clip_start: units(self.clip_start),
            clip_end: units(self.clip_end),
        }
        .write(&mut out, camera_data);
        out.extend(linked.into_iter().flatten());
        write_block(&mut out, b"DNA1", SDNA_IDX_DNA1, 0x01, 1, DNA1_BYTES);
        write_block_header(&mut out, b"ENDB", 0, 0, 0, 0);
        Ok(starbreaker_blend::compress_blend_bytes(&out))
    }

    /// Adds the area, the sun lamp, the air and what the sea needs to the `objects`, which have the body, and all their datablocks to
    /// `blocks`. With clouds, the air and the clouds are two `groups`. Gives the tree of the ground and
    /// the addresses of the shell of the air and of the lamp.
    fn write_planet(
        &self, planet: &PlanetBody, ptrs: &mut PtrAlloc, library: &mut Library, objects: &mut Vec<u64>, groups: &mut Vec<Group>,
        blocks: &mut Vec<u8>,
    ) -> Result<(NodeTree, u64, u64), Error> {
        let (air, sun) = (planet.air, planet.sun);
        let [light, air_mesh, air_material_ptr] = std::array::from_fn(|_| ptrs.alloc());
        let air_name = format!("{} Air", self.body);
        let followers = self.display.map_or_else(Vec::new, |display| lamp_followers(display.by_sun));
        let lamp = SceneObject { followers, ..object("Sun", Shows::Light(light), sun.place) }.write(ptrs, blocks);
        // In the package of a whole body the sun on the ground has the loss in the air already: the shell must not take it again. In
        // that of an area the shell takes it, for the ground and all that stands on it. The clouds end at the first object that a Raycast node finds,
        // which must not be the air.
        let shell = SceneObject {
            parent: objects[0], turns_with: lamp, hidden_from: HIDE_RAYCAST | if self.area.is_some() { 0 } else { HIDE_SHADOW },
            ..object(&air_name, Shows::Mesh { ptr: air_mesh, slots: &[0] }, Place::default())
        }
        .write(ptrs, blocks);
        objects.push(lamp);
        if planet.clouds.is_none() {
            objects.push(shell);
        }
        // The water, and the air in front of the ground of an area, find the direction of the sun with these: see
        // `starbreaker_nodes`, `planet_water.rs`.
        let sun_axes = match planet.sea {
            Some(Sea { look: SeaLook::Water(_), .. }) => self.write_sun_axes(self.body, objects[0], lamp, ptrs, blocks),
            _ if self.area.is_some() => self.write_sun_axes(self.body, objects[0], lamp, ptrs, blocks),
            _ => [0; 3],
        };
        objects.extend(sun_axes.into_iter().filter(|axis| *axis != 0));

        let [rayleigh, mie, air_light] = [air.rayleigh, air.mie, air.light].map(|path| self.from_package(path));
        let sunlight = sun.color.map(|channel| channel * sun.strength);
        let images_inside = self.area.map(|area| [area.air.light, area.air.sky].map(|path| self.from_package(path)));
        let fog_map = self.area.and_then(|area| area.air.fog).map(|fog| self.from_package(fog.map));
        let inside = self.area.zip(images_inside.as_ref()).map(|(area, [light, sky])| {
            let fog = area.air.fog.zip(fog_map.as_deref()).map(|(fog, map)| GroundFog { map, sun_axes, ..fog });
            AirInside { light, sky, fog, ..area.air }
        });
        let clouds = planet.clouds.as_ref().map(|clouds| (clouds, self.write_cloud_object(clouds, objects[0], lamp, ptrs, blocks), self.cloud_images(clouds)));
        let shade = clouds.as_ref().map(|(clouds, object, images)| images.shade(clouds, object, shell));
        let (reflectance, ground_air) = (planet.reflectance.map(f64::from), GroundAir { light: &air_light, shell, sun: sunlight, sun_axes, inside, clouds: shade });
        let height = planet.sea.map(|sea| self.from_package(sea.height));
        let snow_share = planet.sea.and_then(|sea| match sea.look {
            SeaLook::Ice(ice) => Some(self.from_package(ice.snow_share)),
            SeaLook::Water(_) => None,
        });
        let sea = planet.sea.zip(height.as_deref()).map(|(sea, height)| {
            let look = match (sea.look, snow_share.as_deref()) {
                (SeaLook::Ice(ice), Some(snow_share)) => SeaLook::Ice(Ice { snow_share, ..ice }),
                (look, _) => look,
            };
            Sea { height, look, ..sea }
        });
        let images = match planet.ground {
            Ground::Rock { climate, colors: [first, second] } => vec![climate, first, second],
            Ground::Gas { clouds, tint } => vec![clouds, tint],
        };
        let images: Vec<String> = images.into_iter().map(|path| self.from_package(path)).collect();
        let ground = match images.as_slice() {
            [climate, first, second] => Ground::Rock { climate, colors: [first, second] },
            [clouds, tint] => Ground::Gas { clouds, tint },
            _ => unreachable!("a ground has two or three images"),
        };
        let surface = PlanetSurface { ground, sea, reflectance, air: ground_air };
        let ground_tree = library.planet_tree(ptrs, &surface);
        if let Some(area) = self.area {
            let name = area_object(self.body);
            let [mesh, material_ptr] = std::array::from_fn(|_| ptrs.alloc());
            // The water needs the sight in the axes of the body, so the area has the turn of the body.
            let place = Place { rotation: self.body_rotation, ..Place::default() };
            objects.push(object(&name, Shows::Mesh { ptr: mesh, slots: &[0] }, place).write(ptrs, blocks));
            let paths = area.colors.textures.map(|textures| [textures.image, textures.bumps, textures.table].map(|path| self.from_package(path)));
            let textures = area.colors.textures.zip(paths.as_ref()).map(|(textures, [image, bumps, table])| GroundTextures { image, bumps, table, ..textures });
            let paths = area.colors.cells.map(|cells| [cells.image, cells.bumps, cells.cells].map(|path| self.from_package(path)));
            let cells = area.colors.cells.zip(paths.as_ref()).map(|(images, [image, bumps, cells])| GroundCells { image, bumps, cells, ..images });
            let tree = library.area_tree(ptrs, &surface, &AreaColors { textures, cells, ..area.colors }, objects[0]);
            let mut material = SceneMaterial::plain(ptrs, tree);
            // The ground gives the light of the haze. Cycles would take each of its millions of faces for a lamp, which
            // is most of the memory and of the time of a render.
            material.hide_from_light_samples(ptrs);
            material.write(blocks, &name, material_ptr)?;
            area.ground.write(ptrs, blocks, mesh, &name, material_ptr);
            objects.extend(self.write_sun_disc(&area.sun_disc, sun.angle, lamp, ptrs, library, blocks)?);
        }
        let tree = library.air_tree(ptrs, &AirShell {
            rayleigh: &rayleigh, mie: &mie, light: &air_light, ground_radius: units(self.radius).into(), top: air.top, mie_g: air.mie_g,
            sun: sunlight,
        }, inside.as_ref(), shade.as_ref());
        let mut material = SceneMaterial { blended: true, ..SceneMaterial::plain(ptrs, tree) };
        material.hide_from_light_samples(ptrs);
        material.write(blocks, &air_name, air_material_ptr)?;
        write_sphere(ptrs, blocks, air_mesh, &air_name, units(self.radius * air.top), air_material_ptr);
        if let Some((clouds, object, images)) = &clouds {
            let clouds = self.write_clouds(clouds, object, images, &CloudSun { air_shell: shell, light: sunlight }, ptrs, library, blocks)?;
            // EEVEE draws see-through objects with the same centre in the order of the scene: the air must come before the
            // clouds that hide it. Blender takes the objects of child collections first, in the order of these.
            groups.extend([(air_name, vec![shell]), (format!("{} Clouds", self.body), clouds)]);
        }
        Sun { name: "Sun", color: sun.color.map(|channel| channel as f32), strength: sun.strength as f32, angle: sun.angle as f32 }
            .write(blocks, light);
        Ok((ground_tree, shell, lamp))
    }

    /// The tree of a star whose image has its path from the export root.
    pub(super) fn star_tree(&self, star: &StarSurface, ptrs: &mut PtrAlloc, library: &mut Library) -> NodeTree {
        let path = star.image.map(|image| self.from_package(image.path));
        let image = star.image.zip(path.as_deref()).map(|(image, path)| StarImage { path, ..image });
        library.star_tree(ptrs, &StarSurface { image, ..*star })
    }

    /// Three empties on the axes of the object `parent` that turn with the lamp.
    pub(super) fn write_sun_axes(&self, name: &str, parent: u64, lamp: u64, ptrs: &mut PtrAlloc, blocks: &mut Vec<u8>) -> [u64; 3] {
        std::array::from_fn(|axis| {
            let name = format!("{name} Sun {}", ["X", "Y", "Z"][axis]);
            let mut place = Place::default();
            place.position[axis] = self.radius;
            SceneObject { parent, turns_with: lamp, ..object(&name, Shows::Axes, place) }.write(ptrs, blocks)
        })
    }

    /// The path of an image as the package has it.
    pub(super) fn from_package(&self, path: &str) -> String {
        scene_library_blend_path(self.package, path)
    }

    /// The file head, the window with its 3D views, the scene and the world. The DATA blocks of the
    /// scene come directly after it: Blender forgets them at the next datablock. The body is the first of the `objects`.
    /// Each of the `groups` gets a collection. With the tree `compositor` the scene has the view transform that this tree needs.
    #[allow(clippy::too_many_arguments)]
    fn write_scene(
        &self, out: &mut Vec<u8>, ptrs: &mut PtrAlloc, scene: u64, compositor: Option<u64>, objects: &[u64], groups: &[Group], camera: u64, sky: &Skybox,
    ) -> Result<(), Error> {
        let [view_layer, tool_settings, curve_points, world, world_tree, base, collection, layer_collection] = std::array::from_fn(|_| ptrs.alloc());
        // For each group its collection, the entry in the scene collection and the one in the view layer.
        let [collections, children, layers]: [Vec<u64>; 3] = std::array::from_fn(|_| groups.iter().map(|_| ptrs.alloc()).collect());
        let entries_of = |entries: &[u64]| -> Vec<(u64, u64)> { entries.iter().copied().zip(collections.iter().copied()).collect() };
        let ends = |list: &[u64]| [list.first(), list.last()].map(|end| end.copied().unwrap_or(0));
        let cycles = allocate_cycles_scene_props(ptrs, &[TRANSPARENT_DEPTH]);
        let entries: Vec<(u64, u64)> = objects.iter().map(|object| (ptrs.alloc(), *object)).collect();
        write_block(out, b"GLOB", SDNA_IDX_FILE_GLOBAL, 0x10, 1, &build_file_global(STARTUP_UI_SCREEN_PTR, scene, view_layer));
        out.extend(startup_ui_through_camera(camera, units(self.clip_start), units(self.clip_end), compositor.is_some()));

        let data = build_scene_with_motion_blur_curve_and_properties(
            self.body, view_layer, collection, tool_settings, curve_points, cycles.root_ptr, world, "CYCLES",
        );
        let [width, height] = self.picture;
        let season = self.area.map(|area| (SceneValue::Season.property().to_string(), IdPropValue::Double(area.season)));
        let properties = allocate_idprop_blocks(ptrs, season.into_iter().collect());
        let mut record = Record::from_bytes("Scene", data);
        if let Some(tree) = compositor {
            let switches = record.whole_number("r.scemode") | RENDER_COMPOSITED;
            record.ptr("compositing_node_group", tree).text("view_settings.view_transform", "Standard").number("r.scemode", switches as f64);
        }
        record
            .ptr("id.properties", properties.as_ref().map_or(0, |properties| properties.root_ptr))
            .ptr("camera", camera)
            .number("r.xsch", width.into())
            .number("r.ysch", height.into())
            .f32("unit.scale_length", METERS_PER_UNIT as f32)
            .number("unit.length_unit", LENGTH_IN_KILOMETRES);
        write_scene(out, ptrs, scene, record.into_bytes());
        write_block(out, b"DATA", 0, curve_points, 3, &build_motion_blur_shutter_curve_points());
        write_cycles_scene_props(out, &cycles);
        if let Some(properties) = &properties {
            write_idprop_blocks(out, properties);
        }
        write_block(out, b"DATA", SDNA_IDX_TOOL_SETTINGS, tool_settings, 1, &build_tool_settings());
        write_block(out, b"DATA", SDNA_IDX_VIEW_LAYER, view_layer, 1, &build_view_layer("ViewLayer", base, layer_collection));
        write_block(out, b"DATA", SDNA_IDX_BASE, base, 1, &build_base(objects[0]));
        let [first_layer, last_layer] = ends(&layers);
        write_block(out, b"DATA", SDNA_IDX_LAYER_COLLECTION, layer_collection, 1, &build_layer_collection_linked(collection, 0, 0, first_layer, last_layer));
        for (index, (layer, of)) in entries_of(&layers).into_iter().enumerate() {
            let beside = |index: Option<usize>| index.and_then(|index| layers.get(index)).copied().unwrap_or(0);
            let data = build_layer_collection_linked(of, beside(index.checked_sub(1)), beside(Some(index + 1)), 0, 0);
            write_block(out, b"DATA", SDNA_IDX_LAYER_COLLECTION, layer, 1, &data);
        }
        let [first_child, last_child] = ends(&children);
        let [first, .., last] = entries.as_slice() else { unreachable!("the scene has a body and a camera") };
        write_block(out, b"DATA", SDNA_IDX_COLLECTION, collection, 1, &build_master_collection(first.0, last.0, first_child, last_child));
        for (ptr, data) in linked_collection_object_data(&entries) {
            write_block(out, b"DATA", SDNA_IDX_COLLECTION_OBJECT, ptr, 1, &data);
        }
        // The entry of a child collection has the layout of that of an object.
        for (ptr, data) in linked_collection_object_data(&entries_of(&children)) {
            write_block(out, b"DATA", SDNA_IDX_COLLECTION_CHILD, ptr, 1, &data);
        }
        for (ptr, (name, objects)) in collections.iter().zip(groups) {
            write_collection(ptrs, out, *ptr, name, objects, &[]);
        }
        sky.write(out, world, world_tree)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::ModelLibrary;
    use crate::planet::{DetailRule, ObjectKind, ObjectModel, ObjectValues, PlacedObject, PlacedObjects, Season, SoilLook};
    use glam::{DVec3, Quat};
    use starbreaker_blend::dna::layout;
    use crate::pipeline::blend_assembly::planet_clouds::PlanetCloudVolume;
    use starbreaker_nodes::{AirPart, ByShape, CloudDensity, CloudEdgeRule, CloudNoiseImage, CloudSunMap, CubeFace, FogPart, GroundFades, ModelLevels, SeaPart, SunStep, TextureAtlas, Water};
    use starbreaker_blend::reader::{cstr, f32_at, i16_at, i32_at, ptr_at, BlendFile, Block};

    /// How many materials say if Cycles takes their faces for lamps. The air is one of them.
    fn samplings(file: &BlendFile) -> usize {
        let name = layout("IDProperty").offset("name");
        file.blocks().filter(|block| block.sdna == starbreaker_blend::SDNA_IDX_IDPROPERTY && block.data[name..].starts_with(b"emission_sampling\0")).count()
    }

    fn file_mesh(file: &BlendFile, ptr: u64) -> starbreaker_blend::mesh_file::StoredMesh {
        starbreaker_blend::mesh_file::StoredMesh::read_at(file, ptr).unwrap()
    }

    #[test]
    fn the_scene_has_the_body_its_sun_and_an_active_camera_in_kilometres() {
        let planet = PlanetBody {
            ground: Ground::Rock { climate: "Data/x/climate.exr", colors: ["Data/x/mip0.exr", "Data/x/mip1.exr"] }, sea: None, reflectance: [0.03, 0.04, 0.05],
            air: PlanetAir { rayleigh: "Data/x/r.exr", mie: "Data/x/m.exr", light: "Data/x/l.exr", top: 1.02, mie_g: 0.5 }, clouds: None,
            sun: SunLamp {
                place: Place { position: [600_000.0, 0.0, 0.0], rotation: [0.5, 0.0, 0.25] }, color: [1.0, 0.5, 0.25], strength: 4.5, angle: 0.07,
            },
        };
        let scene = PlanetScene {
            package: "moon1", body: "moon1", radius: 295_000.0, body_rotation: [0.0, 0.0, 1.5], area: None,
            surface: BodySurface::Planet(planet),
            camera: Place { position: [0.0, -1_800_000.0, 0.0], rotation: [1.5, 0.0, 0.0] }, lens_mm: 50.0, sensor_width_mm: 36.0,
            clip_start: 15_000.0, clip_end: 4_000_000.0, picture: [1920, 1080], sky: "Data/x/sky.world.exr", sky_strength: 1.0, display: None, placed: None,
        };
        let file = BlendFile::parse(&scene.write().unwrap()).unwrap();
        let number = |name: &str, data: &[u8], field: &str| f32_at(data, layout(name).offset(field));
        let objects: Vec<_> = file.ids(b"OB").collect();
        assert_eq!(objects.iter().map(|object| object.id_name()).collect::<Vec<_>>(), ["moon1", "Sun", "moon1 Air", "Camera"]);
        assert_eq!(number("Object", objects[0].data, "size"), 1.0, "the mesh has the size, not the object");
        assert_eq!(f32_at(objects[0].data, layout("Object").offset("rot") + 8), 1.5);
        assert_eq!(number("Object", objects[1].data, "loc"), 600.0);

        // The air belongs to the body, turns with the sun and gives no shadow.
        let air = objects[2].data;
        assert_eq!(ptr_at(air, layout("Object").offset("parent")), objects[0].old_ptr);
        let hidden = |data: &[u8]| i16_at(data, layout("Object").offset("restrictflag"));
        assert_eq!(hidden(air) & !hidden(objects[0].data), HIDE_SHADOW | HIDE_RAYCAST);
        let constraints = file.list(air, layout("Object").offset("constraints"));
        assert_eq!(constraints.len(), 1);
        let copy = file.block(ptr_at(constraints[0].data, layout("bConstraint").offset("data"))).unwrap();
        assert_eq!(ptr_at(copy.data, layout("bRotateLikeConstraint").offset("tar")), objects[1].old_ptr);

        let data = file.ids(b"SC").next().unwrap().data;
        let at = |field: &str| layout("Scene").offset(field);
        assert_eq!(ptr_at(data, at("camera")), objects[3].old_ptr);
        assert_eq!((f32_at(data, at("unit.scale_length")), data[at("unit.length_unit")]), (1000.0, 0));
        assert_eq!([i32_at(data, at("r.xsch")), i32_at(data, at("r.ysch"))], [1920, 1080]);
        let camera = file.ids(b"CA").next().unwrap();
        assert_eq!([number("Camera", camera.data, "clipsta"), number("Camera", camera.data, "clipend")], [15.0, 4000.0]);
        assert_eq!(number("Lamp", file.ids(b"LA").next().unwrap().data, "energy_new"), 4.5);

        // Each image is found from the folder of the package, so the export can move.
        let has_images = |file: &BlendFile, paths: &[&str]| {
            let mut images: Vec<_> = file.ids(b"IM").map(|image| starbreaker_blend::reader::cstr(image.data, layout("Image").offset("name"), 1024).to_owned()).collect();
            images.sort();
            assert_eq!(images, paths.iter().map(|path| format!("//../../Data/x/{path}")).collect::<Vec<_>>());
        };
        has_images(&file, &["climate.exr", "l.exr", "m.exr", "mip0.exr", "mip1.exr", "r.exr", "sky.world.exr"]);
        let ground = Ground::Gas { clouds: "Data/x/clouds.exr", tint: "Data/x/tint.exr" };
        let gas = PlanetScene { surface: BodySurface::Planet(PlanetBody { ground, ..planet }), ..scene.clone() };
        has_images(&BlendFile::parse(&gas.write().unwrap()).unwrap(), &["clouds.exr", "l.exr", "m.exr", "r.exr", "sky.world.exr", "tint.exr"]);

        let part = SeaPart { albedo: [0.1; 3], reflectance: [0.04; 3], smoothness: 0.5 };
        let ice = SeaLook::Ice(Ice { snow_share: "Data/x/snow.png", ice: part, ice_under_snow: [0.2; 3], snow: part });
        let with_sea = |look| {
            let sea = Some(Sea { height: "Data/x/height.exr", height_size: [4, 2], level: 0.25, look });
            BlendFile::parse(&PlanetScene { surface: BodySurface::Planet(PlanetBody { sea, ..planet }), ..scene.clone() }.write().unwrap()).unwrap()
        };
        let images = ["climate.exr", "height.exr", "l.exr", "m.exr", "mip0.exr", "mip1.exr", "r.exr", "sky.world.exr", "snow.png"];
        has_images(&with_sea(ice), &images);

        // Water has no snow. Three empties on the axes of the body turn with the sun.
        let water = with_sea(SeaLook::Water(Water { shore: [0.1; 3], deep: [0.2; 3], full_depth: 0.1 }));
        has_images(&water, &images[..8]);
        let objects: Vec<_> = water.ids(b"OB").collect();
        assert_eq!(
            objects.iter().map(|object| object.id_name()).collect::<Vec<_>>(),
            ["moon1", "Sun", "moon1 Air", "moon1 Sun X", "moon1 Sun Y", "moon1 Sun Z", "Camera"],
        );
        for (axis, empty) in objects[3..6].iter().enumerate() {
            assert_eq!(ptr_at(empty.data, layout("Object").offset("parent")), objects[0].old_ptr);
            let place: [f32; 3] = std::array::from_fn(|index| f32_at(empty.data, layout("Object").offset("loc") + 4 * index));
            assert_eq!(place, std::array::from_fn(|index| if index == axis { 295.0 } else { 0.0 }));
            let constraint = water.list(empty.data, layout("Object").offset("constraints"))[0];
            let copy = water.block(ptr_at(constraint.data, layout("bConstraint").offset("data"))).unwrap();
            assert_eq!(ptr_at(copy.data, layout("bRotateLikeConstraint").offset("tar")), objects[1].old_ptr);
        }

        // The clouds have a collection of their own, and the air has one before it. Their shell is a child of the body and casts shadows, and it is around the air.
        let tables = PlanetAir { rayleigh: "Data/x/cr.exr", mie: "Data/x/cm.exr", light: "Data/x/cl.exr", top: 1.01, mie_g: 0.5 };
        let phases = starbreaker_nodes::CloudPhases {
            forward: 0.8, backward: -0.3, preferred: 0.5, octaves: 3, attenuation: 0.5, contribution: 0.6, eccentricity: 0.7, air_octaves: true,
            forward_through: [0.9; 3],
        };
        let noise = |image| CloudNoiseImage { image, size: [288, 36], across: 16, levels: &[[16, 0], [8, 18]], tiles: 0.1, level_bias: 0.0, range: [0.0, 1.0] };
        let by_shape = ByShape { scale: 1.0, bias: 0.0 };
        let thin = AirPart { scale: 0.002, scatter: [1.0; 3], extinction: [1.0; 3] };
        let volume = PlanetCloudVolume {
            density: CloudDensity {
                property_map: "Data/x/property.png", still_map: None, type_map: "Data/x/types.png", shape_noise: noise("Data/x/shape.png"), erosion_noise: noise("Data/x/erosion.png"),
                ground: 6360.0, layer: [6370.0, 6420.0], shift: 0.0, noise_ratio: 0.4, improved_shaping: true, shape_control: 1.0, erosion: 0.5, detail: by_shape, lean_turns: 0.0,
                lean: by_shape, occlusion_strength: 5.0, occlusion_local: 0.5,
            },
            air: AirInside { light: "Data/x/inside.exr", sky: "", ground_radius: 295.0, top: 1.02, rayleigh: thin, mie: thin, mie_g: 0.5, mie_ramp: [0.0; 2], layer: None, fog: None, sun_disc: 0.0, glow: None, sun: [4.5; 3] },
            edge: CloudEdgeRule { amplitude: 0.5, density_ramp: 1.0, density_falloff: 1.0, depth_falloff: 0.1, occlusion: 0.5 },
            sun_map: CloudSunMap { weight: 10.0, deepest: 9.0, to_ground: true, near: None },
            local_length: 1.0,
        };
        let clouds = PlanetClouds {
            layer: "Data/x/clouds.exr", tint: Some("Data/x/tint.exr"), air: tables, radius: 1.005, seen_radius: 1.006, top: 1.01, thickness: 0.005, turns_per_second: Some(-1e-6),
            scatter: [0.9; 3], extinction: [1.0; 3], light_tint: [1.0; 3], sun_color: [1.0; 3], phases, volume,
        };
        let surface = BodySurface::Planet(PlanetBody { clouds: Some(clouds), ..planet });
        let cloudy = BlendFile::parse(&PlanetScene { surface, ..scene.clone() }.write().unwrap()).unwrap();
        has_images(&cloudy, &[
            "cl.exr", "climate.exr", "clouds.exr", "cm.exr", "cr.exr", "erosion.png", "inside.exr", "l.exr", "m.exr", "mip0.exr", "mip1.exr", "property.png", "r.exr", "shape.png",
            "sky.world.exr", "tint.exr", "types.png",
        ]);
        let objects: Vec<_> = cloudy.ids(b"OB").collect();
        let names: Vec<_> = objects.iter().map(|object| object.id_name()).collect();
        assert_eq!(names, ["moon1", "Sun", "moon1 Air", "moon1 Clouds", "moon1 Clouds Sun X", "moon1 Clouds Sun Y", "moon1 Clouds Sun Z", "moon1 Clouds Inner", "moon1 Clouds Dome", "moon1 Clouds Top", "moon1 Clouds Rest", "moon1 Clouds Space", "Camera"]);
        // The table of WOR-5000: the radius, the number and the material of each mesh. All belong to the layer, and no Raycast node finds one.
        let radius = |object: usize| {
            let mesh = file_mesh(&cloudy, ptr_at(objects[object].data, layout("Object").offset("data")));
            mesh.mesh.arrays.positions.iter().map(|point| point.iter().map(|axis| axis * axis).sum::<f32>().sqrt()).fold(0.0, f32::max)
        };
        let usual = hidden(objects[0].data);
        let names_of = |code: &[u8; 2]| cloudy.ids(code).map(|block| (block.old_ptr, block.id_name().to_string())).collect::<std::collections::HashMap<_, _>>();
        let (materials, groups) = (names_of(b"MA"), names_of(b"NT"));
        for (volume, (index, material, modifier)) in objects[7..12].iter().zip([
            (1, "First", None), (2, "First", Some("StarBreaker Cloud Dome")), (3, "First", None), (3, "Rest", Some("StarBreaker Cloud Camera")), (4, "First", None),
        ]) {
            let at = |field: &str| layout("Object").offset(field);
            assert_eq!(ptr_at(volume.data, at("parent")), objects[3].old_ptr);
            // The dome is around the camera only, and in space the light from all around has the flat layer.
            let from_light = if matches!(index, 2 | 4) { starbreaker_nodes::HIDE_DIFFUSE } else { 0 };
            assert_eq!(hidden(volume.data) & !usual, HIDE_SHADOW | HIDE_RAYCAST | from_light | starbreaker_nodes::HIDE_GLOSSY);
            assert_eq!(i16_at(volume.data, at("index")), index);
            let mesh = cloudy.block(ptr_at(volume.data, at("data"))).unwrap();
            let slot = cloudy.block(ptr_at(mesh.data, layout("Mesh").offset("mat"))).unwrap();
            assert_eq!(materials[&ptr_at(slot.data, 0)], format!("moon1 Clouds {material}"));
            let modifiers = cloudy.list(volume.data, at("modifiers"));
            let group = modifiers.first().map(|modifier| groups[&ptr_at(modifier.data, layout("NodesModifierData").offset("node_group"))].as_str());
            assert_eq!(group, modifier);
        }
        assert!((radius(7) - 295.0 * 6370.0 / 6360.0).abs() < 1e-2, "{}", radius(7));
        assert_eq!(radius(8), 0.0, "its modifier makes the mesh");
        assert!(radius(9) > 295.0 * 6420.0 / 6360.0 && (radius(10) - radius(9) - 0.003).abs() < 1e-3 && radius(11) > radius(3), "{:?}", [3, 9, 10, 11].map(radius));
        let shell = objects[3];
        assert_eq!(hidden(shell.data) & !usual, HIDE_RAYCAST);
        assert_eq!(ptr_at(shell.data, layout("Object").offset("parent")), objects[0].old_ptr);
        assert_eq!(hidden(shell.data) & HIDE_SHADOW, 0);
        assert!(cloudy.list(shell.data, layout("Object").offset("constraints")).is_empty(), "its own rotation moves the clouds");
        assert_eq!(ptr_at(objects[4].data, layout("Object").offset("parent")), shell.old_ptr);

        // A camera in the air and one outside it have their own switch, in both materials. The data of a material follows it in the file.
        let switches = |file: &BlendFile| {
            let mut material = String::new();
            let mut switches = Vec::new();
            for block in file.blocks() {
                if block.code == *b"MA\0\0" {
                    material = block.id_name().to_string();
                }
                let path = ["[\"clouds_3d\"]\0", "[\"clouds_3d_space\"]\0"].into_iter().find(|path| block.data.starts_with(path.as_bytes()));
                switches.extend(path.map(|path| (material.clone(), path.trim_end_matches('\0'))));
            }
            switches.sort();
            switches
        };
        let of_clouds = [
            ("moon1 Clouds", "[\"clouds_3d_space\"]"), ("moon1 Clouds First", "[\"clouds_3d\"]"), ("moon1 Clouds First", "[\"clouds_3d_space\"]"),
            ("moon1 Clouds Rest", "[\"clouds_3d\"]"), ("moon1 Clouds Rest", "[\"clouds_3d_space\"]"),
        ].map(|(material, path)| (material.to_string(), path));
        assert_eq!(switches(&cloudy), of_clouds);

        // Only clouds that move have a time.
        let times = |file: &BlendFile| {
            let field = |name: &str| layout("IDProperty").offset(name);
            let shell = file.ids(b"OB").find(|object| object.id_name() == "moon1 Clouds").unwrap();
            let root = file.block(ptr_at(shell.data, layout("ID").offset("properties")));
            let properties = root.map_or_else(Vec::new, |root| file.list(root.data, field("data.group")));
            // A double takes the place of the two whole numbers.
            properties.iter().map(|property| (cstr(property.data, field("name"), 64).to_owned(), property.data[field("data.val")..][..8].to_vec())).collect::<Vec<_>>()
        };
        let [in_air, in_space] = ["clouds_3d", "clouds_3d_space"].map(|name| (name.to_owned(), 1.0_f64.to_le_bytes().to_vec()));
        assert_eq!(times(&cloudy), [in_air.clone(), in_space.clone(), ("cloud_time".to_owned(), 0.0_f64.to_le_bytes().to_vec())]);
        let calm = BodySurface::Planet(PlanetBody { clouds: Some(PlanetClouds { turns_per_second: None, ..clouds }), ..planet });
        let calm = BlendFile::parse(&PlanetScene { surface: calm, ..scene.clone() }.write().unwrap()).unwrap();
        assert_eq!(times(&calm), [in_air, in_space]);

        let of = |data: &[u8]| -> Vec<u64> {
            let entries = cloudy.list(data, layout("Collection").offset("gobject"));
            entries.iter().map(|entry| ptr_at(entry.data, layout("CollectionObject").offset("ob"))).collect()
        };
        let at_index = |indices: &[usize]| indices.iter().map(|index| objects[*index].old_ptr).collect::<Vec<_>>();
        let collections: Vec<_> = cloudy.ids(b"GR").collect();
        assert_eq!(collections.iter().map(|collection| collection.id_name()).collect::<Vec<_>>(), ["moon1 Air", "moon1 Clouds"]);
        assert_eq!([of(collections[0].data), of(collections[1].data)], [at_index(&[2]), at_index(&[3, 4, 5, 6, 7, 8, 9, 10, 11])]);
        let master = cloudy.block(ptr_at(cloudy.ids(b"SC").next().unwrap().data, at("master_collection"))).unwrap();
        assert_eq!(of(master.data), at_index(&[0, 1, 12]));
        // EEVEE draws the air first because its collection is the first one, in the scene and in the view layer.
        let in_order: Vec<_> = collections.iter().map(|collection| collection.old_ptr).collect();
        let children = cloudy.list(master.data, layout("Collection").offset("children"));
        assert_eq!(children.iter().map(|child| ptr_at(child.data, layout("CollectionChild").offset("collection"))).collect::<Vec<_>>(), in_order);
        let layer_field = |field: &str| layout("LayerCollection").offset(field);
        let view_layer = cloudy.list(cloudy.ids(b"SC").next().unwrap().data, at("view_layers"))[0];
        let top = cloudy.list(view_layer.data, layout("ViewLayer").offset("layer_collections"))[0];
        let layers = cloudy.list(top.data, layer_field("layer_collections"));
        assert_eq!(layers.iter().map(|layer| ptr_at(layer.data, layer_field("collection"))).collect::<Vec<_>>(), in_order);

        // With an area the body is below the origin and the area at it. The two have the same turn.
        let one_face = |z: f32| MeshData {
            vertices: vec![[0.0, 0.0, z], [1.0, 0.0, z], [0.0, 1.0, z]], corners: vec![0, 1, 2], offsets: vec![0, 3], layers: Vec::new(),
        };
        let (ground, rest) = (one_face(0.5), one_face(-295.0));
        let part = AirPart { scale: 0.002, scatter: [1.0; 3], extinction: [1.0; 3] };
        let air = AirInside {
            light: "Data/x/inside.exr", sky: "Data/x/air_sky.exr", ground_radius: 295.0, top: 1.02, rayleigh: part, mie: part, mie_g: 0.5, mie_ramp: [0.0, 0.1], layer: None, fog: None, sun_disc: 0.0, glow: None, sun: [4.5; 3],
        };
        let noise = StarImage { path: "Data/x/noise.exr", matrix: [[6.0, 0.0], [0.0, 6.0], [0.0, 0.0]] };
        let sun_disc = SunDisc { surface: StarSurface { color: [1.0, 0.5, 0.25], strength: 18.0, image: Some(noise) }, rotation: [0.1, 0.2, 0.3] };
        let area = AreaScene { body_position: [0.0, 0.0, -295_500.0], sky_turn: [0.1, 0.2, 0.3], ground: &ground, rest: &rest, colors: AreaColors { fades: GroundFades { middle: [0.06, 0.09], far: [0.05, 0.3] }, textures: None, cells: None }, air, sun_disc, season: 0.25 };
        let with_area = PlanetScene { area: Some(area), ..scene.clone() }.write().unwrap();
        let on_ground = BlendFile::parse(&with_area).unwrap();
        // The plants of the area start in the season that they have in the colour of the ground. A whole body has none.
        let season = |file: &BlendFile| {
            let properties = file.block(ptr_at(file.ids(b"SC").next().unwrap().data, layout("Scene").offset("id.properties")))?;
            let [value] = file.list(properties.data, layout("IDProperty").offset("data.group"))[..] else { panic!("one value") };
            assert_eq!(cstr(value.data, layout("IDProperty").offset("name"), 64), "starbreaker_season");
            Some(f64::from_le_bytes(value.data[layout("IDProperty").offset("data.val")..][..8].try_into().unwrap()))
        };
        assert_eq!([&on_ground, &file].map(season), [Some(0.25), None]);
        // The faces of the area and the disc of the sun are no lamps for Cycles.
        assert_eq!(samplings(&on_ground), samplings(&BlendFile::parse(&scene.write().unwrap()).unwrap()) + 2);
        has_images(&on_ground, &["air_sky.exr", "climate.exr", "inside.exr", "l.exr", "m.exr", "mip0.exr", "mip1.exr", "noise.exr", "r.exr", "sky.world.exr"]);
        // The air in front of the sky and of the ground has the shadow of the clouds, if a camera in the air sees them.
        let under_clouds = BlendFile::parse(&PlanetScene { area: Some(area), surface, ..scene.clone() }.write().unwrap()).unwrap();
        // The air has the switch a second time, for the rays that bring the light from all around.
        // The flat clouds have it too: they let rays to the sun through where the air shades them (WOR-5082).
        let in_air = ["moon1", "moon1 Air", "moon1 Air", "moon1 Area", "moon1 Clouds"].map(|material| (material.to_string(), "[\"clouds_3d\"]"));
        assert_eq!(switches(&under_clouds), in_air.into_iter().chain(of_clouds).collect::<Vec<_>>());
        // One map has the low fog for the ground, the sky and the clouds.
        let mist = FogPart { length: 0.001, doublings: 10.0, scatter: [1.0; 3], extinction: [1.0; 3] };
        let fog = GroundFog {
            map: "Data/x/fog.exr", bottom: 0.001, height: 0.001, rayleigh: Some(mist), mie: Some(mist), mie_g: 0.5, loss: None, dims_sun: true, sky_tint: None, sun_axes: [0; 3], body_axes: [[0.0; 3]; 3],
        };
        let air_with_fog = AirInside { fog: Some(fog), ..air };
        let BodySurface::Planet(mut planet) = surface else { panic!("a planet") };
        if let Some(clouds) = &mut planet.clouds {
            clouds.volume.air.fog = Some(fog);
        }
        let in_fog = PlanetScene { area: Some(AreaScene { air: air_with_fog, ..area }), surface: BodySurface::Planet(planet), ..scene.clone() }.write().unwrap();
        let in_fog = BlendFile::parse(&in_fog).unwrap();
        let names = |file: &BlendFile| file.ids(b"IM").map(|image| image.id_name().to_owned()).collect::<Vec<_>>();
        let mut more = names(&in_fog);
        more.retain(|name| !names(&under_clouds).contains(name));
        assert_eq!(more, ["fog.exr (stored)"]);
        // The images of the ground textures are in the package of the area.
        let textures = GroundTextures {
            image: "Data/x/textures.png", bumps: "Data/x/bumps.png", atlas: TextureAtlas { size: 4, levels: 2, textures: 1 }, table: "Data/x/types.png", table_size: 2, bedrock: None,
            origin: [0.0, 0.0, 295.5], repeats: 1000.0,
        };
        let textured = AreaScene { colors: AreaColors { textures: Some(textures), ..area.colors }, ..area };
        let textured = BlendFile::parse(&PlanetScene { area: Some(textured), ..scene.clone() }.write().unwrap()).unwrap();
        has_images(&textured, &["air_sky.exr", "bumps.png", "climate.exr", "inside.exr", "l.exr", "m.exr", "mip0.exr", "mip1.exr", "noise.exr", "r.exr", "sky.world.exr", "textures.png", "types.png"]);
        // So are those of the small cells of a tech v5 body.
        let faces = [CubeFace { axis: 2, negative: false, mirrored: false, first: [0; 2], size: [2; 2], row: 0 }];
        let cells = GroundCells {
            image: "Data/x/textures.png", bumps: "Data/x/bumps.png", atlas: TextureAtlas { size: 4, levels: 2, textures: 1 }, cells: "Data/x/cells.png", size: [2; 2], faces: &faces,
            cells_per_radius: 1000.0, turned: 0, rock: 1, snow: 1, origin: [0.0, 0.0, 295.5], radius: 295.0, repeats: 1000.0, side_repeats: 300.0, hue: 0.1, saturation: 0.1, snow_color: 0.5,
        };
        let on_cells = AreaScene { colors: AreaColors { cells: Some(cells), ..area.colors }, ..area };
        let on_cells = BlendFile::parse(&PlanetScene { area: Some(on_cells), ..scene.clone() }.write().unwrap()).unwrap();
        has_images(&on_cells, &["air_sky.exr", "bumps.png", "cells.png", "climate.exr", "inside.exr", "l.exr", "m.exr", "mip0.exr", "mip1.exr", "noise.exr", "r.exr", "sky.world.exr", "textures.png"]);
        let objects: Vec<_> = on_ground.ids(b"OB").collect();
        let names: Vec<_> = objects.iter().map(|object| object.id_name()).collect();
        assert_eq!(names, ["moon1", "Sun", "moon1 Air", "moon1 Sun X", "moon1 Sun Y", "moon1 Sun Z", "moon1 Area", "Sun Disc Turn", "Sun Disc", "Camera"]);
        let place = |object: usize, field: &str| [0, 4, 8].map(|at| f32_at(objects[object].data, layout("Object").offset(field) + at));
        // Its air dims the sun lamp, and that of a whole body does not.
        assert_eq!(hidden(objects[2].data) & HIDE_SHADOW, 0);
        assert_eq!([place(0, "loc"), place(6, "loc")], [[0.0, 0.0, -295.5], [0.0; 3]]);
        assert_eq!([place(0, "rot"), place(6, "rot")], [[0.0, 0.0, 1.5]; 2]);
        // The disc of the sun is where the lamp shines from and turns with it. It has the size of the sun, and only the camera sees it.
        let constraint = on_ground.list(objects[7].data, layout("Object").offset("constraints"))[0];
        let copy = on_ground.block(ptr_at(constraint.data, layout("bConstraint").offset("data"))).unwrap();
        assert_eq!(ptr_at(copy.data, layout("bRotateLikeConstraint").offset("tar")), objects[1].old_ptr);
        assert_eq!(ptr_at(objects[8].data, layout("Object").offset("parent")), objects[7].old_ptr);
        let only_camera = starbreaker_nodes::HIDE_DIFFUSE | starbreaker_nodes::HIDE_GLOSSY | starbreaker_nodes::HIDE_TRANSMISSION | starbreaker_nodes::HIDE_VOLUME | HIDE_SHADOW;
        assert_eq!(hidden(objects[8].data) & !hidden(objects[0].data), only_camera);
        assert_eq!([place(7, "loc"), place(8, "rot")], [[0.0; 3], [0.1, 0.2, 0.3]]);
        let [x, y, distance] = place(8, "loc");
        assert!(x == 0.0 && y == 0.0 && distance > 295.0 * 2.02, "behind all of the air: {distance}");
        let disc = file_mesh(&on_ground, ptr_at(objects[8].data, layout("Object").offset("data"))).mesh.arrays.positions;
        let radius = disc.iter().map(|point| point.iter().map(|axis| axis * axis).sum::<f32>().sqrt()).fold(0.0, f32::max);
        assert!((radius / distance - 0.035_f32.sin()).abs() < 1e-5, "{radius}");
        let points = |object: usize| {
            let mesh = file_mesh(&on_ground, ptr_at(objects[object].data, layout("Object").offset("data")));
            mesh.mesh.arrays.positions
        };
        assert_eq!([points(0), points(6)], [rest.vertices.clone(), ground.vertices.clone()]);

        // The objects of an area find the planet and the sun at the shell of the air. With no area there is no haze for them.
        let library = ModelLibrary { blend: "Packages/kit/scene.blend".into(), models: vec![vec!["oak".into()]] };
        let look = SoilLook { ground: [0.5; 4], bedrock: [0.5; 4], cover: None };
        let tree = PlacedObject { kind: ObjectKind::Tree, model: 0, position: DVec3::Z, rotation: Quat::IDENTITY, size: 1.0, values: ObjectValues::V4 { climate: [0; 2], number: 1, season: Season::SINGLE } };
        let placed = PlacedObjects {
            models: vec![ObjectModel { geometry: "oak.cgf".into(), material: None, cover: None, detail: DetailRule::FULL }], objects: vec![tree], soils: [([0; 2], look)].into(),
        };
        let placed = Some(PlacedScene { placed: &placed, library: &library, levels: &[ModelLevels::default()], origin: DVec3::ZERO, place: Place::default() });
        let reads_shell = |area| {
            let blend = PlanetScene { area, placed, ..scene.clone() }.write().unwrap();
            let file = BlendFile::parse(&blend).unwrap();
            let shell = file.ids(b"OB").find(|object| object.id_name() == "moon1 Air").unwrap().old_ptr;
            // The value of an object socket is one address.
            let size = layout("bNodeSocketValueObject").size;
            file.blocks().any(|block| block.code == *b"DATA" && block.data.len() == size && ptr_at(block.data, 0) == shell)
        };
        assert_eq!([Some(area), None].map(reads_shell), [true, false]);

        // The display of the game: a tree of the compositor, on in the 3D views too, and the view transform that it needs.
        let view = |file: &BlendFile| {
            let scene = file.ids(b"SC").next().unwrap();
            let shading = layout("View3D").offset("shading.use_compositor");
            let views: Vec<u8> = file.blocks().filter(|block| block.sdna == layout("View3D").sdna_index).map(|block| block.data[shading]).collect();
            assert!(!views.is_empty() && views.iter().all(|view| *view == views[0]));
            // `R_DOCOMP`: a render goes through the tree.
            let in_render = Record::from_bytes("Scene", scene.data.to_vec()).whole_number("r.scemode") & 0x40 != 0;
            (cstr(scene.data, at("view_settings.view_transform"), 64).to_owned(), ptr_at(scene.data, at("compositing_node_group")), views[0], in_render)
        };
        assert_eq!(view(&file), ("AgX".to_owned(), 0, 0, false));
        let steps = [(-1.0, 0.0), (1.0, 0.5)].map(|(height, mean)| SunStep { height, parts: [mean, 0.25, 0.125, 0.0, 0.0] });
        let display = Some(Display { chart: "Data/x/c.chart.exr", light_on_ground: 2.0, by_sun: &steps });
        let shown = BlendFile::parse(&PlanetScene { display, ..scene.clone() }.write().unwrap()).unwrap();
        has_images(&shown, &["c.chart.exr", "climate.exr", "l.exr", "m.exr", "mip0.exr", "mip1.exr", "r.exr", "sky.world.exr"]);
        let (transform, tree, in_views, in_render) = view(&shown);
        assert_eq!((transform.as_str(), in_views, in_render), ("Standard", 2, true));
        // Blender reads the name of a view of the scene for each image of the tree, and the 3D view crashes without one.
        let views: Vec<_> = shown.blocks().filter(|block| block.sdna == layout("SceneRenderView").sdna_index).collect();
        let texts = |block: &Block| ["name", "suffix"].map(|field| cstr(block.data, layout("SceneRenderView").offset(field), 64).to_owned());
        assert_eq!(views.iter().map(texts).collect::<Vec<_>>(), [["left", "_L"], ["right", "_R"]]);
        let scene_data = shown.ids(b"SC").next().unwrap().data;
        assert_eq!([0, 8].map(|end| ptr_at(scene_data, at("r.views") + end)), [views[0].old_ptr, views[1].old_ptr]);
        assert_eq!([ptr_at(views[0].data, 0), ptr_at(views[1].data, 8)], [views[1].old_ptr, views[0].old_ptr]);
        let tree = shown.ids(b"NT").find(|group| group.old_ptr == tree).unwrap();
        assert_eq!((tree.id_name(), cstr(tree.data, layout("bNodeTree").offset("idname"), 64)), (starbreaker_nodes::DISPLAY_TREE, "CompositorNodeTree"));

        // The light on the ground follows the lamp: five properties of it that go through a curve, and a driver on the display.
        let drivers = |id: &Block, kind: &str| {
            let anim = shown.block(ptr_at(id.data, layout(kind).offset("adt"))).unwrap();
            shown.list(anim.data, layout("AnimData").offset("drivers"))
        };
        let of_curve = |curve: &Block, field: &str| shown.block(ptr_at(curve.data, layout("FCurve").offset(field))).unwrap();
        let path = |curve: &Block| cstr(of_curve(curve, "rna_path").data, 0, 256).to_owned();
        let sun = shown.ids(b"OB").find(|object| object.id_name() == "Sun").unwrap();
        let on_sun = drivers(&sun, "Object");
        assert_eq!(on_sun.iter().map(path).collect::<Vec<_>>(), ["meter_light", "meter_light_x", "meter_light_y", "meter_light_xx_yy", "meter_light_xy"].map(|name| format!("[\"{name}\"]")));
        let keys = of_curve(&on_sun[0], "bezt");
        let points: Vec<_> = keys.data.chunks_exact(layout("BezTriple").size).map(|key| [f32_at(key, 12), f32_at(key, 16)]).collect();
        assert_eq!(points, [[-1.0, 0.0], [1.0, 0.5]]);
        let on_tree = drivers(&tree, "bNodeTree");
        assert!(on_tree.len() == 1 && path(&on_tree[0]).ends_with(".inputs[\"Light On Ground\"].default_value"));
        let variables = shown.list(of_curve(&on_tree[0], "driver").data, layout("ChannelDriver").offset("variables"));
        let target = layout("DriverVar").offset("targets") + layout("DriverTarget").offset("id");
        assert!(variables.len() == 8 && variables.iter().all(|variable| ptr_at(variable.data, target) == sun.old_ptr));

        // A star gives light itself: it has no lamp and no air.
        let image = StarImage { path: "Data/x/noise.exr", matrix: [[6.0, 0.0], [0.0, 6.0], [0.0, 0.0]] };
        for (image, images) in [(Some(image), &["noise.exr", "sky.world.exr"][..]), (None, &["sky.world.exr"])] {
            let surface = BodySurface::Star(StarSurface { color: [1.0, 0.5, 0.25], strength: 18.0, image });
            let star = BlendFile::parse(&PlanetScene { surface, ..scene.clone() }.write().unwrap()).unwrap();
            has_images(&star, images);
            let objects: Vec<_> = star.ids(b"OB").collect();
            assert_eq!(objects.iter().map(|object| object.id_name()).collect::<Vec<_>>(), ["moon1", "Camera"]);
            assert_eq!(star.ids(b"LA").count(), 0);
            assert_eq!(ptr_at(star.ids(b"SC").next().unwrap().data, at("camera")), objects[1].old_ptr);
        }
    }
}
