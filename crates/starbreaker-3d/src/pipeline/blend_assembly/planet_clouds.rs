//! The clouds in the `scene.blend` of a planet: [`PlanetScene::write_clouds`] makes their shell and [`write_collection`]
//! the collection that they are in.
//!
//! The shell is a child of the body. Its rotation around Z moves the clouds over the ground. With the check box
//! of the collection they are gone from the view and from the render. Where the wind moves the clouds, the shell has
//! the property [`CLOUD_TIME`].

use starbreaker_blend::{IdPropValue, PtrAlloc};
use starbreaker_blend::dna::Record;
use starbreaker_nodes::{AirShell, CloudPhases, CloudShell, Library, SceneObject, Shows, radius_around, write_sphere};

use super::planet_scene::{Place, PlanetAir, PlanetScene, object, units};
use super::scene_materials::SceneMaterial;
use super::*;

/// `COLLECTION_COLOR_NONE`.
const NO_COLOR: i8 = -1;

/// The cloud time in seconds, a custom property of the shell. The add-on and the material of the clouds read this name.
pub(super) const CLOUD_TIME: &str = "cloud_time";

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
    /// If the wind moves them.
    pub moves: bool,
    pub scatter: [f64; 3],
    pub extinction: [f64; 3],
    pub light_tint: [f64; 3],
    pub sun_color: [f64; 3],
    pub phases: CloudPhases,
}

/// The objects that light the clouds and the light of the lamp.
#[derive(Debug, Clone, Copy)]
pub(super) struct CloudSun {
    pub body: u64,
    pub lamp: u64,
    pub air_shell: u64,
    pub light: [f64; 3],
}

impl PlanetScene<'_> {
    /// Adds the shell of the clouds and three empties that turn with the sun to `blocks`. Gives the objects.
    pub(super) fn write_clouds(
        &self, clouds: &PlanetClouds, sun: &CloudSun, ptrs: &mut PtrAlloc, library: &mut Library, blocks: &mut Vec<u8>,
    ) -> Result<Vec<u64>, Error> {
        let [mesh, material_ptr] = std::array::from_fn(|_| ptrs.alloc());
        let name = format!("{} Clouds", self.body);
        let properties = if clouds.moves { vec![(CLOUD_TIME.to_owned(), IdPropValue::Double(0.0))] } else { Vec::new() };
        let shell = SceneObject { parent: sun.body, properties, ..object(&name, Shows::Mesh { ptr: mesh, slots: &[0] }, Place::default()) }.write(ptrs, blocks);
        let sun_axes = self.write_sun_axes(&name, shell, sun.lamp, ptrs, blocks);

        let [layer, rayleigh, mie, light] = [clouds.layer, clouds.air.rayleigh, clouds.air.mie, clouds.air.light].map(|path| self.from_package(path));
        let tint = clouds.tint.map(|path| self.from_package(path));
        let radius = self.radius / METERS_PER_UNIT;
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
        });
        let mut material = SceneMaterial { blended: true, ..SceneMaterial::plain(ptrs, tree) };
        material.hide_from_light_samples(ptrs);
        material.write(blocks, &name, material_ptr)?;
        // The shell is around the air: its light has the air in front of the clouds in it.
        let air_top = clouds.air.top * clouds.seen_radius;
        write_sphere(ptrs, blocks, mesh, &name, units(self.radius * radius_around(air_top.max(clouds.top))), material_ptr);
        Ok([shell].into_iter().chain(sun_axes).collect())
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
