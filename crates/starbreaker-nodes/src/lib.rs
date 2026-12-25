//! Blender material nodes for the decomposed export: a translated shader graph
//! becomes the node tree that the add-on would build for it.
//!
//! - [`refusal`]: why a graph cannot be written yet. Its material stays for the add-on.
//! - [`Library`]: the node groups and images of one `scene.blend`. [`Library::material_tree`]
//!   gives the tree of one material and adds the groups and images that it needs.
//!
//! The add-on's side is `blender_addon/starbreaker_addon/runtime/`: `shader_graph_plan.py`
//! ([`plan`]), `importer/graph_emit.py` ([`names`], [`emit`]) and `importer/translated.py`
//! ([`material`], [`print`]) and `importer/palette.py` ([`palette`]). Both sides give the same groups, node names, settings and links, so the
//! add-on uses a group of this crate as its own. `blender_addon/scripts/ready_file_check.py`
//! compares the two.
//!
//! [`data`] reads the node data that `blender_addon/scripts/dump_node_data.py` writes with
//! Blender 5.1. Do not edit those files by hand: `blender_addon/tests/test_node_data_blender.py`
//! finds old ones. [`builder`] makes nodes from it, [`fixed`] the groups that need no graph.

mod builder;
mod data;
mod emit;
mod fixed;
mod fixed_material;
mod layout;
mod library;
mod material;
mod names;
mod palette;
pub mod plan;
mod print;
mod python_json;
mod support;

pub use data::{FIXED_GROUPS_JSON, NODE_CATALOGUE_JSON};
pub use library::{Image, Library};
pub use material::{compatibility_class, uses_instance_wear, MaterialInputs};
pub use palette::Palette;
pub use names::{region_key, PROP_EMITTER_VERSION, PROP_VARIANT_KEY};
pub use python_json::{to_compact_python_json, to_python_json};
pub use support::refusal;
