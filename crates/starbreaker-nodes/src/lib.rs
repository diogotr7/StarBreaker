//! Blender material nodes for the decomposed export.
//!
//! For now this crate only holds the node data that
//! `blender_addon/scripts/dump_node_data.py` writes with Blender 5.1. Do not edit
//! the files by hand: `blender_addon/tests/test_node_data_blender.py` finds old ones.

/// The add-on's fixed node groups: nodes, settings, sockets, links, version stamps.
pub const FIXED_GROUPS_JSON: &str = include_str!("../data/fixed_groups.json");

/// Each node type that the add-on uses: its number, storage, settings and sockets.
pub const NODE_CATALOGUE_JSON: &str = include_str!("../data/node_catalogue.json");
