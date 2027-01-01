//! The disc of the sun in the sky of an area: [`PlanetScene::write_sun_disc`]. Cycles does not show a sun lamp to the camera.
//!
//! The disc is the sphere of a star package (`starbreaker_nodes::StarSurface`), made smaller and nearer: it has the size that
//! the star has from the body. It stands behind the air and the clouds, so their materials dim and hide it with no rule of
//! its own here. Only the camera sees it, and the lamp stays the one light of the sun.

use starbreaker_blend::PtrAlloc;
use starbreaker_nodes::{
    write_sphere, Library, SceneObject, Shows, StarSurface, HIDE_DIFFUSE, HIDE_GLOSSY, HIDE_RENDER, HIDE_SHADOW, HIDE_TRANSMISSION, HIDE_VIEWPORT,
    HIDE_VOLUME,
};

use super::planet_scene::{object, units, Place, PlanetScene};
use super::scene_materials::SceneMaterial;
use super::*;

/// The name of the object.
pub(crate) const SUN_DISC: &str = "Sun Disc";
/// How far from the origin of the scene the disc stands, in radii of the body. Chosen: behind the far side of the air and the clouds (their
/// top is below 2 radii), and before the end of what the camera shows (4 radii, `Shot::of_area`).
const DISC_PLACE: f64 = 3.0;

/// The star as the area sees it. The path of its image is relative to the export root.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SunDisc<'a> {
    pub surface: StarSurface<'a>,
    /// XYZ Euler angles, in radians, from the axes of the lamp to those of the star.
    pub rotation: [f64; 3],
}

impl PlanetScene<'_> {
    /// Adds the disc to `blocks`, and the empty at the origin that turns it with the lamp. `angle` is the angular diameter, in radians. Gives
    /// the objects.
    pub(super) fn write_sun_disc(
        &self, disc: &SunDisc, angle: f64, lamp: u64, ptrs: &mut PtrAlloc, library: &mut Library, blocks: &mut Vec<u8>,
    ) -> Result<[u64; 2], Error> {
        let [mesh, material_ptr] = std::array::from_fn(|_| ptrs.alloc());
        let turn = SceneObject {
            turns_with: lamp, hidden_from: HIDE_VIEWPORT | HIDE_RENDER, ..object(&format!("{SUN_DISC} Turn"), Shows::Axes, Place::default())
        }
        .write(ptrs, blocks);
        // The lamp shines along its -Z.
        let distance = self.radius * DISC_PLACE;
        let place = Place { position: [0.0, 0.0, distance], rotation: disc.rotation };
        let sphere = SceneObject {
            parent: turn,
            hidden_from: HIDE_DIFFUSE | HIDE_GLOSSY | HIDE_TRANSMISSION | HIDE_VOLUME | HIDE_SHADOW,
            ..object(SUN_DISC, Shows::Mesh { ptr: mesh, slots: &[0] }, place)
        }
        .write(ptrs, blocks);
        let tree = self.star_tree(&disc.surface, ptrs, library);
        let mut material = SceneMaterial::plain(ptrs, tree);
        material.hide_from_light_samples(ptrs);
        material.write(blocks, SUN_DISC, material_ptr)?;
        write_sphere(ptrs, blocks, mesh, SUN_DISC, units(distance * (angle / 2.0).sin()), material_ptr);
        Ok([turn, sphere])
    }
}
