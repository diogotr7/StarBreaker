//! The skybox of a package as the world of `scene.blend`: [`SceneWorld`], the port of
//! `apply_package_world` in the add-on's `skybox_world.py`. A package with no skybox keeps the
//! sky that each exported scene has.

use serde_json::Value;
use starbreaker_blend::dna::Record;
use starbreaker_blend::node_tree::NodeTree;
use starbreaker_blend::{
    allocate_idprop_blocks, build_image_tile, build_image_with_tile, build_world_with_node_tree, write_idprop_blocks, IdPropBlocks, IdPropValue,
    PtrAlloc,
};
use starbreaker_nodes::{skybox_tree, NEW_WORLD_COLOR};

use super::package_files::Package;
use super::scene_library_blend_path;
use crate::error::Error;

/// The add-on finds a skybox world, and its environment file, by this property (`_SOURCE`).
const PROP_SOURCE: &str = "starbreaker_skybox_environment";
/// `IMA_ALPHA_PREMUL`, which Blender gives an EXR image when it loads it.
const ALPHA_PREMULTIPLIED: i8 = 1;
/// The angle of the sun that Blender finds in a new world.
const NEW_WORLD_SUN_DEGREES: f32 = 0.526;

/// What becomes of the `world` of `scene.json`.
pub(super) enum SceneWorld {
    /// The package has no skybox: nothing to do.
    None,
    Skybox(Skybox),
    /// The record or its image cannot be used: the pass `world` stays open.
    Unfinished,
}

pub(super) struct Skybox {
    name: String,
    environment: String,
    image_path: String,
    image_ptr: u64,
    tile_ptr: u64,
    tree: NodeTree,
    properties: Option<IdPropBlocks>,
}

impl SceneWorld {
    pub(super) fn plan(ptrs: &mut PtrAlloc, package: &Package) -> Self {
        match skybox(package) {
            Ok(None) => Self::None,
            Ok(Some((environment, strength))) => {
                log::info!("[blend] scene.blend has the skybox {environment}");
                Self::Skybox(Skybox::new(ptrs, package.name, environment, strength, [0.0; 3]))
            }
            Err(reason) => {
                log::warn!("[blend] the skybox world cannot be made: {reason}");
                Self::Unfinished
            }
        }
    }

    pub(super) fn is_finished(&self) -> bool {
        !matches!(self, Self::Unfinished)
    }

    pub(super) fn skybox(&self) -> Option<&Skybox> {
        if let Self::Skybox(skybox) = self { Some(skybox) } else { None }
    }
}

/// The file and the strength of the skybox, by the rules of `SkyboxWorldRecord.from_value`.
fn skybox(package: &Package) -> Result<Option<(String, f64)>, String> {
    let Some(world) = package.scene.get("world") else { return Ok(None) };
    let text = |field: &str| world.get(field).and_then(Value::as_str);
    if text("kind") != Some("skybox") || text("projection") != Some("equirectangular") {
        return Ok(None);
    }
    let environment = text("environment").unwrap_or_default().replace('\\', "/").trim_start_matches('/').to_string();
    if !environment.to_ascii_lowercase().starts_with("data/") || environment.split('/').any(|part| part == "..") {
        return Err(format!("{environment:?} is no path below Data/"));
    }
    let strength = world.get("strength").and_then(Value::as_f64).filter(|strength| *strength >= 0.0).ok_or("it has no strength")?;
    if !package.files.has(&environment) {
        return Err(format!("{environment} is not in the export"));
    }
    Ok(Some((environment, strength)))
}

impl Skybox {
    /// `package`: the folder of the package below `Packages/`. `environment`: the image, relative to the export root.
    /// `turn`: the XYZ Euler angles from the axes of the scene to those of the image.
    pub(super) fn new(ptrs: &mut PtrAlloc, package: &str, environment: String, strength: f64, turn: [f64; 3]) -> Self {
        let image_ptr = ptrs.alloc();
        let source = vec![(PROP_SOURCE.to_string(), IdPropValue::String(environment.clone()))];
        Self {
            name: format!("{} Skybox", package.rsplit('/').next().unwrap_or(package)),
            image_path: scene_library_blend_path(package, &environment),
            environment,
            image_ptr,
            tile_ptr: ptrs.alloc(),
            tree: skybox_tree(ptrs, image_ptr, strength, turn),
            properties: allocate_idprop_blocks(ptrs, source),
        }
    }

    /// Write the world at `world_ptr` with its tree at `tree_ptr`, and its image.
    pub(super) fn write(&self, out: &mut dyn starbreaker_blend::BlendSink, world_ptr: u64, tree_ptr: u64) -> Result<(), Error> {
        let mut world = Record::from_bytes("World", build_world_with_node_tree(&self.name, tree_ptr));
        for channel in ["horr", "horg", "horb"] {
            world.f32(channel, NEW_WORLD_COLOR);
        }
        world
            .f32("sun_angle", NEW_WORLD_SUN_DEGREES.to_radians())
            .number("use_nodes", 1.0)
            .ptr("id.properties", self.properties.as_ref().map_or(0, |properties| properties.root_ptr))
            .write(out, b"WO\0\0", world_ptr);
        if let Some(properties) = &self.properties {
            write_idprop_blocks(out, properties);
        }
        let written = self.tree.write_world(out, world_ptr, tree_ptr);
        written.map_err(|error| Error::Other(format!("skybox world of scene.blend: {error}")))?;
        let name = self.environment.rsplit('/').next().unwrap_or(&self.environment);
        let image = build_image_with_tile(name, &self.image_path, self.tile_ptr, "Linear Rec.709");
        Record::from_bytes("Image", image).i8("alpha_mode", ALPHA_PREMULTIPLIED).write(out, b"IM\0\0", self.image_ptr);
        Record::from_bytes("ImageTile", build_image_tile()).write(out, b"DATA", self.tile_ptr);
        Ok(())
    }
}
