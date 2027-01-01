//! The clouds in the `scene.blend` of a planet: [`PlanetScene::write_cloud_object`] makes the object of their shell, [`PlanetScene::write_clouds`] its
//! material and the rest of them, and [`write_collection`] the collection that they are in. The object comes first, because the air reads it: it has
//! the shadow of the clouds ([`CloudImages::shade`]).
//!
//! The shell is a child of the body. Its rotation around Z moves the clouds over the ground. With the check box
//! of the collection they are gone from the view and from the render. Where the wind moves the clouds, the shell has
//! the property [`CLOUD_TIME`].
//!
//! The shell is the clouds as a flat layer, for shadows, for EEVEE and as the fast setting. It has five children that show a camera in Cycles the
//! clouds as a volume (`starbreaker_nodes`, `planet_clouds_way.rs`): a mesh for each place of the camera, and one for what is behind a leaf or a window. Two
//! of them follow the active camera with a modifier. Two properties of the shell are the switches between the two: [`CLOUD_VOLUME`] for a
//! camera in the air and [`CLOUD_VOLUME_SPACE`] for one outside it.

use starbreaker_blend::{IdPropValue, NodesModifier, PtrAlloc};
use starbreaker_blend::dna::Record;
use starbreaker_blend::node_tree::NodeGroup;
use starbreaker_nodes::{
    cloud_camera_group, cloud_dome_group, AirInside, AirShell, CloudControls, CloudDensity, CloudEdgeRule, CloudMesh, CloudNoiseImage, CloudPart, CloudPhases, CloudShade, CloudShell, CloudSunMap, CloudVolume,
    GroundFog, Library, MeshData, SceneObject, Shows, radius_around, write_sphere, CLOUD_CAMERA_MODIFIER, CLOUD_DOME_MODIFIER, HIDE_DIFFUSE, HIDE_GLOSSY, HIDE_RAYCAST, HIDE_SHADOW,
};

use super::planet_scene::{Place, PlanetAir, PlanetScene, object, units};
use super::scene_materials::SceneMaterial;
use super::*;

/// `COLLECTION_COLOR_NONE`.
const NO_COLOR: i8 = -1;

/// The cloud time in seconds, a custom property of the shell. The add-on and the materials of the clouds read this name.
pub(super) const CLOUD_TIME: &str = "cloud_time";
/// 1 if a camera in the air sees the clouds as a volume, 0 if it sees none: a custom property of the shell.
pub(super) const CLOUD_VOLUME: &str = "clouds_3d";
/// 1 if a camera outside the air sees the clouds as a volume, 0 for the flat layer: a custom property of the shell.
pub(super) const CLOUD_VOLUME_SPACE: &str = "clouds_3d_space";
/// The volume is for what the camera sees, also through glass, and for the light from all around in the air. The sun lamp and reflections have the flat
/// layer. The material ends the clouds at the first object that a Raycast node finds, which must not be one of these meshes.
const HIDDEN_FROM: i16 = HIDE_GLOSSY | HIDE_SHADOW | HIDE_RAYCAST;
/// The shell of the rest is this much further out than the top shell, in metres, so that no ray meets both at the same place.
const REST_GAP: f64 = 3.0;

/// The clouds of a planet. Lengths are in radii of the body, image paths are relative to the export root.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PlanetClouds<'a> {
    /// The image of the layer and that of its colour: `starbreaker_nodes::CloudShell` says what they hold.
    pub layer: &'a str,
    pub tint: Option<&'a str>,
    /// The air over the clouds. Its top is in radii of its ground, which is `seen_radius`.
    pub air: PlanetAir<'a>,
    pub radius: f64,
    pub seen_radius: f64,
    pub top: f64,
    pub thickness: f64,
    /// If the wind moves them: the turns in a second.
    pub turns_per_second: Option<f64>,
    pub scatter: [f64; 3],
    pub extinction: [f64; 3],
    pub light_tint: [f64; 3],
    pub sun_color: [f64; 3],
    pub phases: CloudPhases,
    pub volume: PlanetCloudVolume<'a>,
}

/// What the clouds as a volume have on top of [`PlanetClouds`]. Lengths are in kilometres of the game.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PlanetCloudVolume<'a> {
    pub density: CloudDensity<'a>,
    /// The air around them. Its ground radius is in Blender units.
    pub air: AirInside<'a>,
    pub edge: CloudEdgeRule,
    pub sun_map: CloudSunMap,
    pub local_length: f64,
}

impl<'a> PlanetClouds<'a> {
    /// The volume without its paths in the package, its light and its objects.
    fn as_volume(&self) -> CloudVolume<'a> {
        let PlanetCloudVolume { density, air, edge, sun_map, local_length } = self.volume;
        CloudVolume {
            density, air, edge, sun_map, local_length, tint: None, scatter: self.scatter, extinction: self.extinction, phases: self.phases,
            light_tint: self.light_tint, sun_color: self.sun_color, sun: [0.0; 3], sun_shell: 0, sun_axes: [0; 3], controls: CloudControls { object: 0, volume: CLOUD_VOLUME, space: CLOUD_VOLUME_SPACE, time: None },
        }
    }
}

/// The shell that turns with the sun, and the light of the lamp.
#[derive(Debug, Clone, Copy)]
pub(super) struct CloudSun {
    pub air_shell: u64,
    pub light: [f64; 3],
}

/// The object of the clouds and the three empties on its axes that turn with the sun, with the addresses of its mesh and its material.
#[derive(Debug, Clone, Copy)]
pub(super) struct CloudObject {
    shell: u64,
    sun_axes: [u64; 3],
    mesh: u64,
    material: u64,
}

/// The paths of the images of the density, as the package has them.
pub(super) struct CloudImages {
    property: String,
    still: Option<String>,
    types: String,
    shape: String,
    erosion: String,
}

impl CloudImages {
    fn density<'s>(&'s self, density: &CloudDensity<'s>) -> CloudDensity<'s> {
        CloudDensity {
            property_map: &self.property, still_map: self.still.as_deref(), type_map: &self.types, shape_noise: CloudNoiseImage { image: &self.shape, ..density.shape_noise },
            erosion_noise: CloudNoiseImage { image: &self.erosion, ..density.erosion_noise }, ..*density
        }
    }

    /// What the air needs to have the shadow of the clouds.
    pub(super) fn shade<'s>(&'s self, clouds: &PlanetClouds<'s>, object: &CloudObject, air_shell: u64) -> CloudShade<'s> {
        CloudShade {
            density: self.density(&clouds.volume.density), extinction: clouds.extinction, sun_shell: air_shell, sun_axes: object.sun_axes, controls: clouds.controls(object),
        }
    }
}

impl PlanetClouds<'_> {
    fn controls(&self, object: &CloudObject) -> CloudControls<'static> {
        CloudControls { object: object.shell, volume: CLOUD_VOLUME, space: CLOUD_VOLUME_SPACE, time: self.turns_per_second.map(|turns| (CLOUD_TIME, turns)) }
    }
}

impl PlanetScene<'_> {
    pub(super) fn cloud_images(&self, clouds: &PlanetClouds) -> CloudImages {
        let density = &clouds.volume.density;
        let [property, types, shape, erosion] =
            [density.property_map, density.type_map, density.shape_noise.image, density.erosion_noise.image].map(|path| self.from_package(path));
        CloudImages { property, still: density.still_map.map(|path| self.from_package(path)), types, shape, erosion }
    }

    /// Adds the object of the clouds and its three empties to `blocks`, as children of the object `body`.
    pub(super) fn write_cloud_object(&self, clouds: &PlanetClouds, body: u64, lamp: u64, ptrs: &mut PtrAlloc, blocks: &mut Vec<u8>) -> CloudObject {
        let [mesh, material] = std::array::from_fn(|_| ptrs.alloc());
        let name = format!("{} Clouds", self.body);
        let mut properties = vec![(CLOUD_VOLUME.to_owned(), IdPropValue::Double(1.0)), (CLOUD_VOLUME_SPACE.to_owned(), IdPropValue::Double(1.0))];
        properties.extend(clouds.turns_per_second.map(|_| (CLOUD_TIME.to_owned(), IdPropValue::Double(0.0))));
        let shell = SceneObject { parent: body, properties, hidden_from: HIDE_RAYCAST, ..object(&name, Shows::Mesh { ptr: mesh, slots: &[0] }, Place::default()) }.write(ptrs, blocks);
        let sun_axes = self.write_sun_axes(&name, shell, lamp, ptrs, blocks);
        CloudObject { shell, sun_axes, mesh, material }
    }

    /// Adds the mesh and the material of the clouds and the shells of the volume to `blocks`. Gives the objects.
    pub(super) fn write_clouds(
        &self, clouds: &PlanetClouds, object: &CloudObject, images: &CloudImages, sun: &CloudSun, ptrs: &mut PtrAlloc, library: &mut Library, blocks: &mut Vec<u8>,
    ) -> Result<Vec<u64>, Error> {
        let CloudObject { shell, sun_axes, mesh, material: material_ptr } = *object;
        let name = format!("{} Clouds", self.body);
        let [layer, rayleigh, mie, light] = [clouds.layer, clouds.air.rayleigh, clouds.air.mie, clouds.air.light].map(|path| self.from_package(path));
        let tint = clouds.tint.map(|path| self.from_package(path));
        let radius = self.radius / METERS_PER_UNIT;
        let controls = clouds.controls(object);
        let tree = library.cloud_tree(ptrs, &CloudShell {
            layer: &layer,
            tint: tint.as_deref(),
            air: AirShell {
                rayleigh: &rayleigh, mie: &mie, light: &light, ground_radius: radius * clouds.seen_radius, top: clouds.air.top, mie_g: clouds.air.mie_g,
                sun: sun.light,
            },
            radius: radius * clouds.radius,
            thickness: clouds.thickness / clouds.radius,
            scatter: clouds.scatter,
            extinction: clouds.extinction,
            light_tint: clouds.light_tint,
            sun_color: clouds.sun_color,
            phases: clouds.phases,
            sun_shell: sun.air_shell,
            sun_axes,
            controls,
            air_gives_shadow: self.area.is_some(),
        });
        let mut material = SceneMaterial { blended: true, ..SceneMaterial::plain(ptrs, tree) };
        material.hide_from_light_samples(ptrs);
        material.write(blocks, &name, material_ptr)?;
        // The shell is around the air: its light has the air in front of the clouds in it.
        let air_top = clouds.air.top * clouds.seen_radius;
        let around = radius_around(air_top.max(clouds.top));
        write_sphere(ptrs, blocks, mesh, &name, units(self.radius * around), material_ptr);
        let volume = CloudVolume {
            density: images.density(&clouds.volume.density), sun: sun.light, sun_shell: sun.air_shell, sun_axes, controls, tint: tint.as_deref(), ..clouds.as_volume()
        };
        let meshes = self.write_cloud_volume(&volume, shell, self.radius * radius_around(around), ptrs, library, blocks)?;
        Ok([shell].into_iter().chain(sun_axes).chain(meshes).collect())
    }

    /// The five meshes of the volume, which are children of the `layer`. `outer` is the radius of the largest one in metres: that one must be
    /// outside the layer, so that no ray meets two surfaces at the same place.
    fn write_cloud_volume(
        &self, volume: &CloudVolume, layer: u64, outer: f64, ptrs: &mut PtrAlloc, library: &mut Library, blocks: &mut Vec<u8>,
    ) -> Result<Vec<u64>, Error> {
        let density = &volume.density;
        let air = self.from_package(volume.air.light);
        let fog_map = volume.air.fog.map(|fog| self.from_package(fog.map));
        // The volume has the axes of the body itself, so the fog needs no empties here.
        let fog = volume.air.fog.zip(fog_map.as_deref()).map(|(fog, map)| GroundFog { map, ..fog });
        let volume = CloudVolume { air: AirInside { light: &air, fog, ..volume.air }, ..*volume };
        let meters = volume.air.ground_radius * METERS_PER_UNIT / density.ground;
        let [bottom, top] = density.layer.map(|radius| radius * meters);
        let top = radius_around(top);
        let [first, rest] = std::array::from_fn(|_| ptrs.alloc());
        for (part, name, ptr) in [(CloudPart::First, "First", first), (CloudPart::Rest, "Rest", rest)] {
            let tree = library.cloud_volume_tree(ptrs, &volume, part);
            let mut material = SceneMaterial { blended: true, ..SceneMaterial::plain(ptrs, tree) };
            material.hide_from_light_samples(ptrs);
            material.write(blocks, &format!("{} Clouds {name}", self.body), ptr)?;
        }
        let [dome_group, camera_group] = [cloud_dome_group(ptrs, first), cloud_camera_group(ptrs)];
        for group in [&dome_group, &camera_group] {
            group.write(blocks).map_err(|error| Error::Other(format!("a node group of the clouds: {error}")))?;
        }
        let by_modifier = |ptrs: &mut PtrAlloc, name, group: &NodeGroup| Some((name, NodesModifier::new(ptrs, group.ptr())));
        let meshes = [
            ("Inner", CloudMesh::Inner, Some(bottom), first, None),
            ("Dome", CloudMesh::Dome, None, first, by_modifier(ptrs, CLOUD_DOME_MODIFIER, &dome_group)),
            ("Top", CloudMesh::Top, Some(top), first, None),
            ("Rest", CloudMesh::Top, Some(top + REST_GAP), rest, by_modifier(ptrs, CLOUD_CAMERA_MODIFIER, &camera_group)),
            ("Space", CloudMesh::Space, Some(outer), first, None),
        ];
        Ok(meshes.into_iter().map(|(part, kind, radius, material, modifier)| {
            let (name, mesh) = (format!("{} Clouds {part}", self.body), ptrs.alloc());
            let shows = match modifier {
                Some((name, modifier)) => Shows::Modified { ptr: mesh, name, modifier },
                None => Shows::Mesh { ptr: mesh, slots: &[0] },
            };
            let hidden_from = match kind {
                CloudMesh::Inner | CloudMesh::Top => HIDDEN_FROM,
                // A ray for the light from all around starts at any place, and the dome is only around the camera. In space it has the flat layer.
                CloudMesh::Dome | CloudMesh::Space => HIDDEN_FROM | HIDE_DIFFUSE,
            };
            let object = SceneObject { parent: layer, hidden_from, index: kind.index(), ..object(&name, shows, Place::default()) }.write(ptrs, blocks);
            match radius {
                Some(radius) => write_sphere(ptrs, blocks, mesh, &name, units(radius), material),
                // The modifier makes the mesh.
                None => MeshData { vertices: Vec::new(), corners: Vec::new(), offsets: vec![0], layers: Vec::new() }.write(ptrs, blocks, mesh, &name, material),
            }
            object
        }).collect())
    }
}

/// A collection with the `objects` and the collections `children` at `ptr`.
pub(super) fn write_collection(ptrs: &mut PtrAlloc, out: &mut Vec<u8>, ptr: u64, name: &str, objects: &[u64], children: &[u64]) {
    let [entries, children] = [objects, children].map(|list| list.iter().map(|of| (ptrs.alloc(), *of)).collect::<Vec<(u64, u64)>>());
    let addresses = |entries: &[(u64, u64)]| entries.iter().map(|(entry, _)| *entry).collect::<Vec<_>>();
    let mut block = Record::from_bytes("Collection", build_collection(name, 0, 0, 0, 0));
    block.list("gobject", &addresses(&entries)).list("children", &addresses(&children)).i8("color_tag", NO_COLOR);
    block.write(out, b"GR\0\0", ptr);
    for (entry, data) in linked_collection_object_data(&entries) {
        write_block(out, b"DATA", SDNA_IDX_COLLECTION_OBJECT, entry, 1, &data);
    }
    // The entry of a child collection has the layout of that of an object.
    for (entry, data) in linked_collection_object_data(&children) {
        write_block(out, b"DATA", SDNA_IDX_COLLECTION_CHILD, entry, 1, &data);
    }
}
