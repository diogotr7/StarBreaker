//! The two-lobe cut of the old `Hair` family (lighting type `hair_lobes`).
//!
//! [`hair_cut`]: the colour of a lit forward pass whose table has hair roles,
//! cut into its two hair lobes, diffuse and rest
//! ([`starbreaker_shadergraph::tidy::hair::cut`]) in place of the glass cut.
//! The `Hair` table (`data/Hair.json`) has two SRC1_ALPHA forward passes:
//! `HairPS` for `%HAIR_CAP` and `HairTransparentPS` for every other
//! material. The report classifies each `hair_lobes` graph as a
//! compatibility graph (`record::GraphClass`): the Blender hair lobe is not
//! Kajiya-Kay.

use std::collections::BTreeMap;

use starbreaker_shadergraph::binding::MeshSource;
use starbreaker_shadergraph::graph::{Graph, NodeId};
use starbreaker_shadergraph::light::LightRule;
use starbreaker_shadergraph::tidy::hair::{self, HairCut, HairRoles};

/// The two-lobe hair cut of the lit colour `colour` (the first target).
pub(crate) fn hair_cut(
    graph: &mut Graph,
    light: &LightRule,
    witness: &BTreeMap<NodeId, NodeId>,
    mesh: &BTreeMap<String, MeshSource>,
    roles: &HairRoles,
    colour: [NodeId; 3],
) -> Result<HairCut, String> {
    hair::cut(graph, light, witness, mesh, roles, colour)
        .map_err(|e| format!("the two-lobe hair colour does not fit the rules of the table: {e}"))
}
