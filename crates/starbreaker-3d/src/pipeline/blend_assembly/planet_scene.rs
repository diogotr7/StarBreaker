//! The `scene.blend` of a planet package or a star package: [`PlanetScene::write`].
//!
//! It has the body (a smooth sphere around the origin), the camera and the sky of the star system as
//! the world. A planet has one sun lamp too; a star has no lamp, its surface gives light. One Blender unit is [`METERS_PER_UNIT`] metres. The axes of the scene
//! are those of the star system; the body object has the rotation of the body.

use starbreaker_blend::dna::Record;
use starbreaker_blend::{startup_ui_through_camera, PtrAlloc};
use starbreaker_nodes::{write_sphere, Camera, Ground, Library, PlanetSurface, SceneObject, Shows, StarImage, StarSurface, Sun};

use super::scene_materials::SceneMaterial;
use super::scene_world::Skybox;
use super::*;

/// One Blender unit in metres. The scene is in kilometres because Blender's viewport and Cycles
/// keep positions in 32-bit floats, and a planet is a million metres wide.
pub(crate) const METERS_PER_UNIT: f64 = 1000.0;
/// `USER_UNIT` index of the kilometre in Blender's list of metric lengths.
const LENGTH_IN_KILOMETRES: f64 = 0.0;

/// Where an object is: metres from the centre of the body, and XYZ Euler angles in radians.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Place {
    pub position: [f64; 3],
    pub rotation: [f64; 3],
}

/// What the body looks like. Image paths are relative to the export root.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum BodySurface<'a> {
    Planet { ground: Ground<'a>, reflectance: [f32; 3] },
    Star(StarSurface<'a>),
}

/// The sun lamp of a planet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SunLamp {
    pub place: Place,
    pub color: [f64; 3],
    pub strength: f64,
    pub angle: f64,
}

/// The content of the scene. Lengths are in metres, image paths are relative to the export root.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PlanetScene<'a> {
    /// The folder of the package below `Packages/`.
    pub package: &'a str,
    pub body: &'a str,
    pub radius: f64,
    pub body_rotation: [f64; 3],
    pub surface: BodySurface<'a>,
    pub sun: Option<SunLamp>,
    pub camera: Place,
    pub lens_mm: f64,
    pub sensor_width_mm: f64,
    pub clip_start: f64,
    pub clip_end: f64,
    pub picture: [u32; 2],
    pub sky: &'a str,
    pub sky_strength: f64,
}

/// Metres to Blender units.
fn units(metres: f64) -> f32 {
    (metres / METERS_PER_UNIT) as f32
}

impl PlanetScene<'_> {
    /// The bytes of the file, packed as each `scene.blend`.
    pub(crate) fn write(&self) -> Result<Vec<u8>, Error> {
        let mut ptrs = PtrAlloc::new(0x1000);
        let mut library = Library::default();
        let from_package = |path: &str| scene_library_blend_path(self.package, path);
        let tree = match self.surface {
            BodySurface::Planet { ground: Ground::Rock { climate, colors: [first, second] }, reflectance } => {
                let [climate, first, second] = [climate, first, second].map(from_package);
                let ground = Ground::Rock { climate: &climate, colors: [&first, &second] };
                library.planet_tree(&mut ptrs, &PlanetSurface { ground, reflectance: reflectance.map(f64::from) })
            }
            BodySurface::Planet { ground: Ground::Gas { clouds, tint }, reflectance } => {
                let [clouds, tint] = [clouds, tint].map(from_package);
                let ground = Ground::Gas { clouds: &clouds, tint: &tint };
                library.planet_tree(&mut ptrs, &PlanetSurface { ground, reflectance: reflectance.map(f64::from) })
            }
            BodySurface::Star(star) => {
                let path = star.image.map(|image| from_package(image.path));
                let image = star.image.zip(path.as_deref()).map(|(image, path)| StarImage { path, ..image });
                library.star_tree(&mut ptrs, &StarSurface { image, ..star })
            }
        };
        let material = SceneMaterial::plain(&mut ptrs, tree);
        let sky = Skybox::new(&mut ptrs, self.package, self.sky.to_owned(), self.sky_strength);

        // The objects first: the collection and the views need their addresses.
        let [mesh, light, camera_data, material_ptr] = std::array::from_fn(|_| ptrs.alloc());
        let body = Place { rotation: self.body_rotation, ..Place::default() };
        let mut objects = Vec::new();
        let mut object = |name, shows, place: Place| {
            let object = SceneObject {
                name, shows, parent: 0, location: place.position.map(units), rotation: place.rotation.map(|angle| angle as f32),
                scale: [1.0; 3], hidden_from: 0, wire: false, properties: Vec::new(),
            };
            object.write(&mut ptrs, &mut objects)
        };
        let mut object_ptrs = vec![object(self.body, Shows::Mesh { ptr: mesh, slots: &[0] }, body)];
        object_ptrs.extend(self.sun.map(|sun| object("Sun", Shows::Light(light), sun.place)));
        let camera = object("Camera", Shows::Camera(camera_data), self.camera);
        object_ptrs.push(camera);

        let mut out = BLEND_MAGIC.to_vec();
        self.write_scene(&mut out, &mut ptrs, &object_ptrs, camera, &sky)?;
        out.extend(objects);
        material.write(&mut out, self.body, material_ptr)?;
        write_sphere(&mut ptrs, &mut out, mesh, self.body, units(self.radius), material_ptr);
        let written = library.write(&mut out);
        written.map_err(|error| Error::Other(format!("node groups of the planet scene: {error}")))?;
        if let Some(sun) = self.sun {
            Sun { name: "Sun", color: sun.color.map(|channel| channel as f32), strength: sun.strength as f32, angle: sun.angle as f32 }
                .write(&mut out, light);
        }
        Camera {
            name: "Camera", lens: self.lens_mm as f32, sensor_width: self.sensor_width_mm as f32, clip_start: units(self.clip_start),
            clip_end: units(self.clip_end),
        }
        .write(&mut out, camera_data);
        write_block(&mut out, b"DNA1", SDNA_IDX_DNA1, 0x01, 1, DNA1_BYTES);
        write_block_header(&mut out, b"ENDB", 0, 0, 0, 0);
        Ok(starbreaker_blend::compress_blend_bytes(&out))
    }

    /// The file head, the window with its 3D views, the scene and the world. The DATA blocks of the
    /// scene come directly after it: Blender forgets them at the next datablock. The body is the first of the `objects`.
    fn write_scene(&self, out: &mut Vec<u8>, ptrs: &mut PtrAlloc, objects: &[u64], camera: u64, sky: &Skybox) -> Result<(), Error> {
        let [scene, view_layer, tool_settings, curve_points, world, world_tree, base, collection, layer_collection] = std::array::from_fn(|_| ptrs.alloc());
        let cycles = allocate_cycles_scene_props(ptrs, &[TRANSPARENT_DEPTH]);
        let entries: Vec<(u64, u64)> = objects.iter().map(|object| (ptrs.alloc(), *object)).collect();
        write_block(out, b"GLOB", SDNA_IDX_FILE_GLOBAL, 0x10, 1, &build_file_global(STARTUP_UI_SCREEN_PTR, scene, view_layer));
        out.extend(startup_ui_through_camera(camera, units(self.clip_start), units(self.clip_end)));

        let data = build_scene_with_motion_blur_curve_and_properties(
            self.body, view_layer, collection, tool_settings, curve_points, cycles.root_ptr, world, "CYCLES",
        );
        let [width, height] = self.picture;
        Record::from_bytes("Scene", data)
            .ptr("camera", camera)
            .number("r.xsch", width.into())
            .number("r.ysch", height.into())
            .f32("unit.scale_length", METERS_PER_UNIT as f32)
            .number("unit.length_unit", LENGTH_IN_KILOMETRES)
            .write(out, b"SC\0\0", scene);
        write_block(out, b"DATA", 0, curve_points, 3, &build_motion_blur_shutter_curve_points());
        write_cycles_scene_props(out, &cycles);
        write_block(out, b"DATA", SDNA_IDX_TOOL_SETTINGS, tool_settings, 1, &build_tool_settings());
        write_block(out, b"DATA", SDNA_IDX_VIEW_LAYER, view_layer, 1, &build_view_layer("ViewLayer", base, layer_collection));
        write_block(out, b"DATA", SDNA_IDX_BASE, base, 1, &build_base(objects[0]));
        write_block(out, b"DATA", SDNA_IDX_LAYER_COLLECTION, layer_collection, 1, &build_layer_collection(collection));
        let [first, .., last] = entries.as_slice() else { unreachable!("the scene has a body and a camera") };
        write_block(out, b"DATA", SDNA_IDX_COLLECTION, collection, 1, &build_master_collection(first.0, last.0, 0, 0));
        for (ptr, data) in linked_collection_object_data(&entries) {
            write_block(out, b"DATA", SDNA_IDX_COLLECTION_OBJECT, ptr, 1, &data);
        }
        sky.write(out, world, world_tree)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use starbreaker_blend::dna::layout;
    use starbreaker_blend::reader::{f32_at, i32_at, ptr_at, BlendFile};

    #[test]
    fn the_scene_has_the_body_its_sun_and_an_active_camera_in_kilometres() {
        let scene = PlanetScene {
            package: "moon1", body: "moon1", radius: 295_000.0, body_rotation: [0.0, 0.0, 1.5],
            surface: BodySurface::Planet {
                ground: Ground::Rock { climate: "Data/x/climate.exr", colors: ["Data/x/mip0.exr", "Data/x/mip1.exr"] }, reflectance: [0.03, 0.04, 0.05],
            },
            sun: Some(SunLamp {
                place: Place { position: [600_000.0, 0.0, 0.0], rotation: [0.5, 0.0, 0.25] }, color: [1.0, 0.5, 0.25], strength: 4.5, angle: 0.07,
            }),
            camera: Place { position: [0.0, -1_800_000.0, 0.0], rotation: [1.5, 0.0, 0.0] }, lens_mm: 50.0, sensor_width_mm: 36.0,
            clip_start: 15_000.0, clip_end: 4_000_000.0, picture: [1920, 1080], sky: "Data/x/sky.world.exr", sky_strength: 1.0,
        };
        let file = BlendFile::parse(&scene.write().unwrap()).unwrap();
        let number = |name: &str, data: &[u8], field: &str| f32_at(data, layout(name).offset(field));
        let objects: Vec<_> = file.ids(b"OB").collect();
        assert_eq!(objects.iter().map(|object| object.id_name()).collect::<Vec<_>>(), ["moon1", "Sun", "Camera"]);
        assert_eq!(number("Object", objects[0].data, "size"), 1.0, "the mesh has the size, not the object");
        assert_eq!(f32_at(objects[0].data, layout("Object").offset("rot") + 8), 1.5);
        assert_eq!(number("Object", objects[1].data, "loc"), 600.0);

        let data = file.ids(b"SC").next().unwrap().data;
        let at = |field: &str| layout("Scene").offset(field);
        assert_eq!(ptr_at(data, at("camera")), objects[2].old_ptr);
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
        has_images(&file, &["climate.exr", "mip0.exr", "mip1.exr", "sky.world.exr"]);
        let ground = Ground::Gas { clouds: "Data/x/clouds.exr", tint: "Data/x/tint.exr" };
        let gas = PlanetScene { surface: BodySurface::Planet { ground, reflectance: [0.0; 3] }, ..scene.clone() };
        has_images(&BlendFile::parse(&gas.write().unwrap()).unwrap(), &["clouds.exr", "sky.world.exr", "tint.exr"]);

        // A star gives light itself: it has no lamp.
        let image = StarImage { path: "Data/x/noise.exr", matrix: [[6.0, 0.0], [0.0, 6.0], [0.0, 0.0]] };
        for (image, images) in [(Some(image), &["noise.exr", "sky.world.exr"][..]), (None, &["sky.world.exr"])] {
            let surface = BodySurface::Star(StarSurface { color: [1.0, 0.5, 0.25], strength: 18.0, image });
            let star = BlendFile::parse(&PlanetScene { surface, sun: None, ..scene.clone() }.write().unwrap()).unwrap();
            has_images(&star, images);
            let objects: Vec<_> = star.ids(b"OB").collect();
            assert_eq!(objects.iter().map(|object| object.id_name()).collect::<Vec<_>>(), ["moon1", "Camera"]);
            assert_eq!(star.ids(b"LA").count(), 0);
            assert_eq!(ptr_at(star.ids(b"SC").next().unwrap().data, at("camera")), objects[1].old_ptr);
        }
    }
}
