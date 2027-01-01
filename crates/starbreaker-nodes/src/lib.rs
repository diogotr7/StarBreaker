//! Blender material nodes for the decomposed export: a translated shader graph
//! becomes a node tree. This crate is the only place that makes materials: the Blender add-on makes
//! none.
//!
//! - [`refusal`]: why a graph cannot be written. Its slot then has no finished material.
//! - [`Library::card_tree`]: the material of a radar hologram, which reads its [`Canvas`].
//! - [`Library::relief_host_tree`]: a relief decal that shades as the surface under it ([`relief`]).
//! - [`Library::projected_decal_tree`]: a material with a projected decal on it ([`projector`]).
//! - [`Library::shared_receiver`]: the nodes that all projected decals of a material share ([`shared_receiver`]).
//! - [`Library::raised_sheet_tree`]: a material that casts no shadow.
//! - [`fog_tree`]: the material of a fog volume.
//! - [`Library::surface_tree`]: a surface whose shader has no graph (sky, water, beams).
//! - [`Library::glow_surface_tree`]: a shader that only adds light (`Ping`, `VFX_Transparent`).
//! - [`Library::planet_tree`]: a planet or moon from space ([`planet`]), with its sea of ice ([`planet_sea`]) or water ([`planet_water`]).
//! - [`Library::star_tree`]: the disc of a star ([`star`]).
//! - [`probe_tree`]: the material of an environment probe box, for the Game match lighting mode.
//! - [`Glows`]: the textures that a glow reads.
//! - [`nodraw_faces_group`], [`glass_panes_group`]: the modifiers that change faces by their slot.
//! - [`write_points`], [`placed_objects_group`]: many placed objects as the points of one mesh, and the modifier that puts a model on each.
//! - [`write_model_levels`]: the simpler models that this modifier shows for the objects far from the camera ([`model_levels`]).
//! - [`zones_group`]: the modifier that takes the covered zones out of a character's body or garment.
//! - [`skybox_tree`]: the nodes of a skybox world.
//! - [`MeshObject`]: a new object with a fixed mesh, for the fog volumes and the radar holograms.
//! - [`Library::cloud_tree`]: its clouds, as one flat layer ([`planet_clouds`]).
//! - [`Camera`], [`Sun`], [`write_sphere`], [`radius_around`]: what the scene of a planet has beside its material.
//! - [`SceneValue`]: the values of the scene that a material reads at render time.
//! - [`Library`]: the node groups and images of one `scene.blend`. [`Library::material_tree`]
//!   gives the tree of one material and adds the groups and images that it needs.
//!   [`Library::add_mips`] comes first: it makes the mip images that the graph reads, and
//!   [`Library::add_smaller_textures`] those for a material that is seen from far away.
//!
//! The code was ported from the add-on at the tag `last-material-builder`, folder
//! `blender_addon/starbreaker_addon/runtime/`: `shader_graph_plan.py` ([`plan`]), `importer/graph_emit.py` ([`names`],
//! [`emit`]) and `importer/translated.py` ([`material`], [`print`]), `importer/palette.py` ([`palette`]),
//! `importer/graph_emit_mip.py` with `mip_chain.py` ([`mip`], [`mip_chain`]). The decals are in [`relief`] and
//! [`group_copy`]. A surface with no graph is `_build_principled_material` in `importer/builders.py` ([`surface`]) or
//! `importer/glow_surfaces.py` ([`glow_surface`]). For a character also `character/face_controls.py` and
//! `character/face_nodes.py` ([`controls`]), and `importer/skin_medium.py` ([`skin_medium`]). "The old add-on" in a
//! comment is that one. Its files have the reasons for many rules. The add-on still has its side of the face controls,
//! the skin medium and [`face_modifiers`]: change these on both sides.
//!
//! [`data`] reads the node data that was recorded with Blender 5.1 (`data/README.md`). Do not edit
//! those files by hand. [`builder`] makes nodes from it, [`fixed`] the groups that need no graph.

mod builder;
mod card;
mod card_light;
mod controls;
mod data;
mod display;
mod emit;
mod far_texture;
mod face_modifiers;
mod fixed;
mod fixed_material;
mod fog;
mod glow;
mod glow_surface;
mod group_copy;
mod layout;
mod library;
mod material;
mod mesh_data;
mod mesh_object;
mod mip;
mod mip_chain;
mod names;
mod object_air;
mod palette;
mod model_levels;
mod placed_objects;
pub mod plan;
mod planet;
mod planet_air;
mod planet_air_fog;
mod planet_air_fog_sky;
mod planet_air_inside;
mod planet_air_shadow;
mod planet_air_steps;
mod planet_clouds;
mod planet_clouds_camera;
mod planet_clouds_density;
mod planet_clouds_sun;
mod planet_clouds_volume;
mod planet_clouds_way;
mod planet_ground_bumps;
mod planet_ground_cells;
mod planet_ground_texture;
mod planet_sea;
mod planet_sky_light;
mod planet_sun_glow;
mod planet_water;
mod print;
mod probe;
mod projector;
mod python_json;
mod raised_sheet;
mod relief;
mod scene_value;
mod shadow_gap;
mod shared_receiver;
mod skin_medium;
mod skybox;
mod star;
mod support;
mod surface;
mod surface_use;
mod translucent;
mod view;

pub use builder::is_set_to as has_setting;
pub use card::{Canvas, PROP_HOLO_VOLUME_ID};
pub use controls::{FaceControls, MaterialControls};
pub use data::{FIXED_GROUPS_JSON, NODE_CATALOGUE_JSON};
pub use display::{lamp_followers, Display, SunStep, DISPLAY_SWITCH, DISPLAY_TREE, GAME_DISPLAY};
pub use emit::{object_value_attribute, BOX_AXIS_ATTRIBUTES, BOX_POINT_ATTRIBUTE, BOX_SIZE_ATTRIBUTE, UNPACKED_COLOR_ALPHA_ATTRIBUTE, UNPACKED_COLOR_ATTRIBUTE};
pub use face_modifiers::{glass_panes_group, nodraw_faces_group, zones_group, GLASS_PANES_MODIFIER, NODRAW_FACES_MODIFIER, ZONES_MODIFIER};
pub use far_texture::UV_DENSITY_ATTRIBUTE;
pub use fog::{fog_tree, FogMedium, FogShape};
pub use glow::{GlowTexture, Glows};
pub use glow_surface::{GlowKind, GlowSurface};
pub use library::{Image, Library};
pub use material::{compatibility_class, uses_instance_wear, MaterialInputs, TextureSlot};
pub use relief::{relief_clear_tree, DecalSurface};
pub use palette::Palette;
pub use model_levels::{write_model_levels, ModelLevels, MOST_LEVELS};
pub use placed_objects::{placed_objects_group, placed_objects_modifier, write_points, Point, PointValue, PointValues, PLACED_OBJECTS_MODIFIER};
pub use planet::{AreaColors, Ground, GroundFades, PlanetSurface, GROUND_COLOR, GROUND_COLOR_CLOSE, GROUND_COLOR_MIDDLE, GROUND_HEIGHT};
pub use planet_air::{AirLayout, AirShell, AirView, GroundAir, Sight};
pub use planet_air_fog::{FogLoss, FogPart, GroundFog};
pub use planet_air_inside::{AirInside, AirInsideLayout, AirLayer, AirPart, LightInside};
pub use planet_air_shadow::CloudShade;
pub use planet_sun_glow::SunGlow;
pub use planet_clouds::{CloudPhases, CloudShell, extinction_to_sun};
pub use planet_clouds_camera::{cloud_camera_group, cloud_dome_group, CLOUD_CAMERA_MODIFIER, CLOUD_DOME_MODIFIER};
pub use planet_clouds_density::{ByShape, CloudDensity, CloudNoiseImage};
pub use planet_clouds_sun::{CloudSunMap, NearSteps};
pub use planet_clouds_volume::{CloudControls, CloudEdgeRule, CloudVolume};
pub use planet_clouds_way::{CloudMesh, CloudPart};
pub use planet_ground_bumps::GROUND_GLOSS;
pub use planet_ground_cells::{CubeFace, GroundCells, CELL_FADE, GROUND_COLOR_ROCK, GROUND_COLOR_STONE};
pub use planet_ground_texture::{GroundTextures, TextureAtlas, GROUND_CLIMATE, GROUND_COLOR_BARE, NO_TEXTURE};
pub use planet_sea::{Ice, Sea, SeaLook, SeaPart};
pub use planet_water::Water;
pub use probe::{probe_tree, AmbientLight, BoxProbe, FogLight, FogProbe, ProbeFrame};
pub use mesh_data::{MeshData, VertexLayer};
pub use mesh_object::{
    new_mesh, Follower, MeshObject, SceneObject, Shape, Shows, HIDE_DIFFUSE, HIDE_GLOSSY, HIDE_RAYCAST, HIDE_RENDER, HIDE_SHADOW, HIDE_TRANSMISSION, HIDE_VIEWPORT, HIDE_VOLUME,
};
pub use names::{region_key, PROP_EMITTER_VERSION, PROP_VARIANT_KEY};
pub use scene_value::SceneValue;
pub use projector::{DecalMaterial, DecalTexture, Projector, TakesProjectors, PROP_DECAL_PROJECTOR};
pub use python_json::{to_compact_python_json, to_python_json};
pub use shared_receiver::PROP_DECAL_RECEIVER;
pub use skybox::{skybox_tree, NEW_WORLD_COLOR};
pub use star::{StarImage, StarSurface};
pub use skin_medium::{skin_medium_group, type_scatters, SkinSource, SKIN_MEDIUM_MODIFIER};
pub use support::{card_refusal, refusal};
pub use surface::{Alpha, HandMadeSurface, Roughness, TextureFile};
pub use surface_use::{SurfaceUse, SurfaceUses};
pub use translucent::lit_by_normal_alone;
pub use view::{radius_around, write_sphere, Camera, Sun};
