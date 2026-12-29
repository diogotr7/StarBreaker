//! The materials of the Game match lighting mode in `scene.blend`: [`GameMatch::plan`], those of the
//! probe boxes and of the fog volumes with ambient light. The add-on's `importer/environment_probes.py`
//! and `importer/fog_volumes.py` place them and have the engine's rules.
//!
//! No object uses these materials in the Realistic mode, the mode of the file. The package root has
//! a table of them, whose pointers keep them in the file:
//!
//! - `starbreaker_game_match_materials`, a JSON text: `{"environment_probes": [[<id>, <number>], ...],
//!   "fog_volumes": [...], "moves_with_ship": true, "places": [[<index of the interior>, [<12 numbers>]], ...], "schema": 2}`.
//!   The IDs are those of the add-on's objects (`starbreaker_env_probe_id`,
//!   `starbreaker_fog_volume_id`), the probes in the engine's order.
//!   A fog volume that no probe reaches is not in the list: its material is the same in both modes.
//! - `starbreaker_game_match_registry`: number as text -> pointer to the material.
//!
//! Each material is in the space of its object, so its light goes with a ship that the user moves,
//! turns or duplicates (`moves_with_ship`; a file without it has places in the world, WOR-4289). A material
//! also has the probes of the other interiors that reach it, so [`Placements`] must know where each one is.
//! `places` has the first three rows of each one's world matrix: the add-on uses the materials only
//! while the interiors are in these places relative to each other.
//!
//! A probe that cannot be made is in no material, and a fog volume with no other probe has no entry. The marks of the
//! passes are for the Realistic mode, so [`GameMatch::unfinished`] tells the add-on which pass lost something, and the
//! user gets a message (WOR-4285).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use glam::DMat4;
use rayon::prelude::*;
use serde::Deserialize;
use serde_json::{json, Value};
use starbreaker_blend::{build_material_with_node_tree_and_properties, IdPropValue, MaterialPointers, PtrAlloc};
use starbreaker_nodes::{fog_tree, probe_tree, to_python_json, AmbientLight, BoxProbe, FogLight, FogProbe, Library, ProbeFrame};

use super::blender_matrix::{Matrix, Placements};
use super::fog_volumes::FogVolumes;
use super::handoff::{ENVIRONMENT_PROBES, FOG_VOLUMES};
use super::holo_volumes::free_name;
use super::instance_glow::state_glow;
use super::package_files::Package;
use super::probe_image::Cube;
use super::scene_materials::SceneMaterial;
use super::{interior_parent_empty_name, scene_axis_matrix};
use crate::decomposed::env_probes::CUBE_LAYOUT;
use crate::error::Error;

const SCHEMA: u32 = 2;
const TABLE: &str = "starbreaker_game_match_materials";
const REGISTRY: &str = "starbreaker_game_match_registry";
/// The property by which the add-on finds an image of a cube, and how it reads the faces
/// (`PROP_ENV_PROBE_SOURCE`, `ENV_PROBE_CUBE_CONVENTION`).
const IMAGE_SOURCE: &str = "starbreaker_env_probe_source";
const CONVENTION: &str = "probe_axes";
/// The image that diffuse rays and the fog see (`ENV_PROBE_EQUIRECT_SIZE`).
const SMALL_SIZE: [usize; 2] = [64, 32];

#[derive(Deserialize)]
struct Interior {
    #[serde(default)]
    name: String,
    parent_entity_name: Option<String>,
    #[serde(default)]
    environment_probes: Vec<Probe>,
    #[serde(default)]
    lights: Vec<Value>,
}

/// One `interiors[].environment_probes[]` record. A field with no value has the add-on's default
/// (`EnvironmentProbeRecord.from_value`).
#[derive(Deserialize)]
struct Probe {
    #[serde(default)]
    name: String,
    entity_id: Option<String>,
    position: [f64; 3],
    /// W, X, Y, Z.
    rotation: [f64; 4],
    box_size_m: Option<[f64; 3]>,
    attenuation_falloff_max: Option<f64>,
    active: Option<bool>,
    runtime: Option<bool>,
    global: Option<bool>,
    sort_priority: Option<f64>,
    intensity: Option<f64>,
    color: Option<[f64; 3]>,
    specular_multiplier: Option<f64>,
    specular_cube: Option<String>,
    diffuse_cube: Option<String>,
    cube_layout: Option<String>,
}

impl Probe {
    /// The specular cube of a probe that the add-on draws (`probe_skip_reason`).
    fn drawn_cube(&self, package: &Package) -> Option<&str> {
        let is_baked = self.active == Some(true) && self.runtime != Some(true) && self.cube_layout.as_deref() == Some(CUBE_LAYOUT);
        let has_size = self.box_size_m.is_some_and(|size| size.iter().all(|edge| *edge > 0.0));
        self.specular_cube.as_deref().filter(|path| is_baked && has_size && package.files.has(path))
    }

    fn frame(&self) -> Matrix {
        Matrix::from_parts(self.position.map(|part| part as f32), self.rotation.map(|part| part as f32), [1.0; 3])
    }
}

/// A probe with a cube, at its place in the world.
struct PlacedProbe<'a> {
    probe: &'a Probe,
    id: String,
    size: [f64; 3],
    specular_cube: &'a str,
    diffuse_cube: Option<&'a str>,
    /// The probe's box, by the steps of `_probe_frame`.
    world: Matrix,
    from_world: Matrix,
    /// From the same place by the steps of `_fog_probes`: another last bit.
    from_fog_world: Matrix,
    /// From the axes of the container.
    from_container: Matrix,
    bounds: Bounds,
}

/// The lowest and the highest corner in world space.
type Bounds = [[f64; 3]; 2];

/// `box_world_aabb`.
fn bounds(world: &Matrix, size: [f64; 3]) -> Bounds {
    let mut bounds = [[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]];
    for corner in 0..8 {
        let signs = [4, 2, 1].map(|bit| if corner & bit == 0 { -0.5 } else { 0.5 });
        for axis in 0..3 {
            let row = world.0[axis].map(f64::from);
            let place = (0..3).map(|step| signs[step] * size[step] * row[step]).sum::<f64>() + row[3];
            bounds[0][axis] = bounds[0][axis].min(place);
            bounds[1][axis] = bounds[1][axis].max(place);
        }
    }
    bounds
}

fn overlap([a_low, a_high]: &Bounds, [b_low, b_high]: &Bounds) -> bool {
    (0..3).all(|axis| a_low[axis] <= b_high[axis] && b_low[axis] <= a_high[axis])
}

fn matrix(frame: &DMat4) -> Matrix {
    Matrix(frame.as_mat4().transpose().to_cols_array_2d())
}

/// The light in the space that `to_space` gives. No frame here has a scale, so the radius stays.
fn in_space(light: AmbientLight, to_space: &Matrix) -> AmbientLight {
    let position = to_space.point(light.position.map(|part| part as f32)).map(f64::from);
    AmbientLight { position, ..light }
}

/// The lights whose sphere reaches the box (`ambient_light_reaches_box`).
fn reaching(lights: &[AmbientLight], bounds: &Bounds) -> Vec<AmbientLight> {
    let sphere = |light: &AmbientLight| [-light.radius, light.radius].map(|radius| light.position.map(|part| part + radius));
    lights.iter().filter(|light| overlap(&sphere(light), bounds)).cloned().collect()
}

/// The materials of the Game match mode of one `scene.blend`.
#[derive(Default)]
pub(super) struct GameMatch {
    /// The datablocks of the materials.
    pub(super) blocks: Vec<u8>,
    images: Library,
    /// The name and the address of each material: its place is its number.
    materials: Vec<(String, u64)>,
    probes: Vec<(String, usize)>,
    fog: Vec<(String, usize)>,
    /// The index of each interior, and the first three rows of its world matrix.
    places: Vec<(usize, Vec<f32>)>,
    /// The passes that do not have all of their materials.
    pub(super) unfinished: BTreeSet<&'static str>,
}

impl GameMatch {
    /// `anchor` gives the address of the interior's empty by its name.
    pub(super) fn plan(
        ptrs: &mut PtrAlloc, package: &Package, fog: &FogVolumes, placements: &Placements, anchor: impl Fn(&str) -> Option<u64>,
    ) -> Result<Self, Error> {
        let Some(interiors) = package.scene.get("interiors") else { return Ok(Self::default()) };
        let interiors = Vec::<Interior>::deserialize(interiors).map_err(|error| Error::Other(format!("interiors of scene.json: {error}")))?;
        let anchors: Vec<_> = (0..)
            .zip(&interiors)
            .map(|(index, interior)| anchor(&interior_parent_empty_name(&interior.name, interior.parent_entity_name.as_deref(), Some(index))))
            .collect();
        let places = anchors.iter().enumerate().filter_map(|(index, anchor)| {
            let world = placements.world((*anchor)?)?;
            Some((index, world.0[..3].as_flattened().to_vec()))
        });
        let mut made = Self { places: places.collect(), ..Self::default() };
        let (probes, lights) = place(package, &interiors, &anchors, placements, |reason| made.lose(ENVIRONMENT_PROBES.0, &reason));
        if !probes.is_empty() {
            made.make(ptrs, package, fog, placements, &probes, &lights)?;
        }
        Ok(made)
    }

    fn lose(&mut self, pass: &'static str, reason: &str) {
        log::warn!("[blend] the Game match mode does not have all of its light: {reason}");
        self.unfinished.insert(pass);
    }

    fn make(
        &mut self,
        ptrs: &mut PtrAlloc, package: &Package, fog: &FogVolumes, placements: &Placements, probes: &[PlacedProbe], lights: &[AmbientLight],
    ) -> Result<(), Error> {
        let mut lit_fog = Vec::new();
        for volume in &fog.volumes {
            let Some(anchor) = placements.world(volume.parent) else {
                self.lose(FOG_VOLUMES.0, &format!("the place of the fog {} is not known", volume.name));
                continue;
            };
            // The unit shape is from -1 to 1.
            let bounds = bounds(&anchor.times(&matrix(&volume.frame)), [2.0; 3]);
            let reached: Vec<_> = probes.iter().filter(|probe| probe.diffuse_cube.is_some() && overlap(&bounds, &probe.bounds)).collect();
            if !reached.is_empty() {
                let place = anchor.times(&matrix(&volume.drawn));
                lit_fog.push((volume, reached, reaching(lights, &bounds), [0, 1, 2].map(|row| place.0[row])));
            }
        }
        // Each cube one time, in the order of the probes.
        let mut wanted = Vec::new();
        let box_cubes = probes.iter().map(|probe| (probe.specular_cube, CubeUse::Box));
        let fog_cubes = lit_fog.iter().flat_map(|(_, reached, ..)| reached).filter_map(|probe| Some((probe.diffuse_cube?, CubeUse::Fog)));
        for cube in box_cubes.chain(fog_cubes) {
            if !wanted.contains(&cube) {
                wanted.push(cube);
            }
        }
        let baked: Vec<_> = wanted.par_iter().map(|&(path, cube_use)| bake(package, path, cube_use)).collect();
        let (mut images, mut broken) = (HashMap::new(), HashMap::new());
        for (cube, files) in wanted.into_iter().zip(baked) {
            match files {
                Ok(files) => {
                    let ptrs: Vec<_> = files.into_iter().map(|file| self.add_image(ptrs, cube.0, file)).collect();
                    images.insert(cube, ptrs);
                }
                Err(reason) => {
                    broken.insert(cube, reason);
                }
            }
        }
        let mut boxes = Vec::new();
        for probe in probes {
            match broken.get(&(probe.specular_cube, CubeUse::Box)) {
                Some(reason) => self.lose(ENVIRONMENT_PROBES.0, &format!("the probe {}: {reason}", probe.probe.name)),
                None => boxes.push(probe),
            }
        }
        for (volume, reached, ..) in &mut lit_fog {
            reached.retain(|probe| {
                let reason = probe.diffuse_cube.and_then(|cube| broken.get(&(cube, CubeUse::Fog)));
                if let Some(reason) = reason {
                    self.lose(FOG_VOLUMES.0, &format!("the fog {} without the probe {}: {reason}", volume.name, probe.probe.name));
                }
                reason.is_none()
            });
        }
        lit_fog.retain(|(_, reached, ..)| !reached.is_empty());

        let mut names = HashSet::new();
        for &placed in &boxes {
            let inner = self.box_material(ptrs, placed, &boxes, lights, &images);
            let name = format!("SB Env Probe Fill {}", free_name(&mut names, &placed.probe.name));
            let number = self.write(ptrs, inner, name)?;
            self.probes.push((placed.id.clone(), number));
        }
        // The Realistic material of the same record has the first name.
        let mut names = fog.names.clone();
        for (volume, reached, lights, place) in lit_fog {
            let mut sources = Vec::new();
            for probe in reached {
                let cube = probe.diffuse_cube.expect("the probe reaches the fog with it");
                let to_box = Matrix::diagonal(probe.size.map(|edge| (2.0 / edge) as f32)).times(&probe.from_fog_world);
                sources.push(FogProbe {
                    to_box: [0, 1, 2].map(|row| to_box.0[row]),
                    to_cube: probe.from_container.rows3(),
                    image: images[&(cube, CubeUse::Fog)][0],
                    color: probe.probe.color.unwrap_or([1.0; 3]),
                    intensity: probe.probe.intensity.unwrap_or(0.0),
                });
            }
            let tree = fog_tree(ptrs, volume.shape, volume.color, &volume.medium, Some(FogLight { place, probes: &sources, ambient: &lights }));
            self.images.use_tree(&tree);
            let name = format!("SB Fog Volume {}", free_name(&mut names, &volume.name));
            let material = SceneMaterial::plain(ptrs, tree);
            let number = self.write(ptrs, material, name)?;
            self.fog.push((volume.id.clone(), number));
        }
        log::info!("[blend] scene.blend has {} probe and {} fog materials for the Game match mode", self.probes.len(), self.fog.len());
        Ok(())
    }

    /// The material of the box of `placed`: each of the `probes` whose box touches it.
    fn box_material<'a>(
        &mut self, ptrs: &mut PtrAlloc, placed: &PlacedProbe, probes: &[&PlacedProbe<'a>], lights: &[AmbientLight],
        images: &HashMap<(&'a str, CubeUse), Vec<u64>>,
    ) -> SceneMaterial {
        let mut shown = Vec::new();
        for other in probes.iter().filter(|other| overlap(&placed.bounds, &other.bounds)) {
            let frame = if std::ptr::eq(*other, placed) {
                None
            } else {
                let local = other.from_world.times(&placed.world);
                Some(ProbeFrame { location: local.location(), rotation: local.rotation() })
            };
            let image = &images[&(other.specular_cube, CubeUse::Box)];
            shown.push(BoxProbe {
                frame,
                half: other.size.map(|edge| 0.5 * edge),
                falloff_max: other.probe.attenuation_falloff_max.unwrap_or(0.0),
                color: other.probe.color.unwrap_or([1.0; 3]),
                intensity: other.probe.intensity.unwrap_or(0.0),
                specular_multiplier: other.probe.specular_multiplier.unwrap_or(1.0),
                diffuse_image: image[0],
                specular_image: image[1],
            });
        }
        let lights: Vec<_> = reaching(lights, &placed.bounds).into_iter().map(|light| in_space(light, &placed.from_world)).collect();
        let tree = probe_tree(ptrs, &shown, &lights);
        self.images.use_tree(&tree);
        let mut material = SceneMaterial::plain(ptrs, tree);
        material.hide_from_light_samples(ptrs);
        material
    }

    /// Gives the address of the image.
    fn add_image(&mut self, ptrs: &mut PtrAlloc, source: &str, Baked { kind, size, file }: Baked) -> u64 {
        let stem = Path::new(source).file_stem().and_then(|stem| stem.to_str()).unwrap_or(source);
        let tag = to_python_json(&json!({"source": source, "convention": CONVENTION, "kind": kind, "size": size}));
        let properties = vec![(IMAGE_SOURCE.to_string(), IdPropValue::String(tag))];
        self.images.add_packed_image(ptrs, &format!("SB Env Probe {stem} {CONVENTION} {kind}"), file, "Linear Rec.709", properties)
    }

    /// Gives the number of the material.
    fn write(&mut self, ptrs: &mut PtrAlloc, material: SceneMaterial, name: String) -> Result<usize, Error> {
        let ptr = ptrs.alloc();
        material.write(&mut self.blocks, &name, ptr)?;
        self.materials.push((name, ptr));
        Ok(self.materials.len() - 1)
    }

    pub(super) fn write_images(&self, out: &mut dyn starbreaker_blend::BlendSink) -> Result<(), Error> {
        self.images.write(out).map_err(|error| Error::Other(format!("probe images of scene.blend: {error}")))
    }

    /// The table, for the package root. Empty: the package has no such material.
    pub(super) fn root_properties(&self) -> Result<Vec<(String, IdPropValue)>, Error> {
        if self.materials.is_empty() {
            return Ok(Vec::new());
        }
        let blocks: Vec<_> = self.materials.iter().map(|(name, ptr)| (*ptr, build_material_with_node_tree_and_properties(name, 0, 0))).collect();
        let pointer_error = |error| Error::Other(format!("Game match materials of scene.blend: {error}"));
        let pointers = MaterialPointers::new(&blocks).map_err(pointer_error)?;
        let registry: Result<Vec<_>, _> =
            self.materials.iter().enumerate().map(|(number, (name, _))| Ok((number.to_string(), pointers.value(name)?))).collect();
        let table = json!({"schema": SCHEMA, "environment_probes": self.probes, "fog_volumes": self.fog, "moves_with_ship": true, "places": self.places});
        Ok(vec![
            (TABLE.to_string(), IdPropValue::String(to_python_json(&table))),
            (REGISTRY.to_string(), IdPropValue::Group(registry.map_err(pointer_error)?)),
        ])
    }
}

/// What reads a cube, and so which images it needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum CubeUse {
    Box,
    Fog,
}

struct Baked {
    kind: &'static str,
    size: [usize; 2],
    file: Vec<u8>,
}

fn bake(package: &Package, path: &str, cube_use: CubeUse) -> Result<Vec<Baked>, String> {
    let file = package.files.bytes(path).ok_or_else(|| format!("{path} cannot be read"))?;
    let cube = Cube::read(&file).map_err(|error| format!("{path}: {error}"))?;
    let images = match cube_use {
        CubeUse::Box => vec![("diffuse", SMALL_SIZE), ("specular", cube.full_size())],
        CubeUse::Fog => vec![("fog", SMALL_SIZE)],
    };
    let bake = |(kind, size)| Ok(Baked { kind, size, file: cube.equirect(size).map_err(|error| format!("{path}: {error}"))? });
    images.into_iter().map(bake).collect()
}

/// The probes that the add-on draws, in the engine's order, and the Ambient lights. An interior with
/// no empty has none, as in the add-on. `lose` gets the reason for each one that has no place.
fn place<'a>(
    package: &Package, interiors: &'a [Interior], anchors: &[Option<u64>], placements: &Placements, mut lose: impl FnMut(String),
) -> (Vec<PlacedProbe<'a>>, Vec<AmbientLight>) {
    let axes = Matrix(scene_axis_matrix().transpose().to_cols_array_2d());
    let (mut probes, mut lights) = (Vec::new(), Vec::new());
    for ((index, interior), anchor) in interiors.iter().enumerate().zip(anchors) {
        let Some(anchor) = *anchor else { continue };
        let drawn: Vec<_> = interior.environment_probes.iter().filter_map(|probe| Some((probe, probe.drawn_cube(package)?, probe.box_size_m?))).collect();
        let ambient: Vec<_> = interior.lights.iter().filter_map(ambient_light).collect();
        if drawn.is_empty() && ambient.is_empty() {
            continue;
        }
        let Some(anchor) = placements.world(anchor) else {
            lose(format!("the place of the interior {} is not known", interior.name));
            continue;
        };
        let container = anchor.times(&axes);
        lights.extend(ambient.into_iter().map(|light| in_space(light, &container)));
        for (probe, specular_cube, size) in drawn {
            let world = anchor.times(&axes.times(&probe.frame()));
            let inverses = (world.inverse(), container.times(&probe.frame()).inverse(), container.inverse());
            let (Some(from_world), Some(from_fog_world), Some(from_container)) = inverses else {
                lose(format!("the box of the probe {} has no volume", probe.name));
                continue;
            };
            let id = probe.entity_id.as_deref().filter(|id| !id.is_empty()).unwrap_or(&probe.name);
            probes.push(PlacedProbe {
                probe,
                id: format!("{index}:{id}"),
                size,
                specular_cube,
                diffuse_cube: probe.diffuse_cube.as_deref().filter(|path| package.files.has(path)),
                world,
                from_world,
                from_fog_world,
                from_container,
                bounds: bounds(&world, size),
            });
        }
    }
    // `probe_order_key`: a global probe is last, then the priority, then the smaller box.
    let half_diagonal = |probe: &PlacedProbe| probe.size.iter().map(|edge| (0.5 * edge).powi(2)).sum::<f64>().sqrt();
    let key = |probe: &PlacedProbe| (probe.probe.global == Some(true), -probe.probe.sort_priority.unwrap_or(0.0), half_diagonal(probe));
    probes.sort_by(|a, b| {
        let (a, b) = (key(a), key(b));
        a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.total_cmp(&b.2))
    });
    (probes, lights)
}

/// An Ambient light of the engine that changes surfaces (`_ambient_lights`), in the space of its interior.
fn ambient_light(light: &Value) -> Option<AmbientLight> {
    let is = |field: &str, wanted: &str| light.get(field).and_then(Value::as_str).is_some_and(|text| text.trim().eq_ignore_ascii_case(wanted));
    if !(is("semantic_light_kind", "ambient_proxy") || is("light_type", "ambient")) || light.get("affects_objects") == Some(&Value::Bool(false)) {
        return None;
    }
    let state = light.get("states")?.get(light.get("active_state")?.as_str()?)?;
    let radius = light.get("radius").and_then(Value::as_f64).filter(|radius| *radius != 0.0)?;
    Some(AmbientLight { position: Deserialize::deserialize(light.get("position")?).ok()?, radius, color: state_glow(state)? })
}
