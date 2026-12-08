//! The opt-in two-lobe prototype for the old `Hair` family's single-pass cap
//! (`ShaderGraphOptions::hair_prototype`, lighting type `hair_lobes`).
//!
//! - [`export_tables`]: the binding tables of an export. Without the option
//!   they are the shipped tables ([`tables`]) and nothing changes; with it the
//!   prototype table ([`hair_prototype_table`], with the supplied lab state)
//!   is added for the family `Hair`.
//! - [`hair_cut`]: the colour of a lit forward pass whose table has hair
//!   roles, cut into its two hair lobes, diffuse and rest
//!   ([`starbreaker_shadergraph::tidy::hair::cut`]) in place of the glass cut.
//!
//! The table has one forward pass, `HairPS` with `%HAIR_CAP` and the cap
//! technique's SRC1_ALPHA blend. A sorted or unsorted old `Hair` material has
//! no pass in it and is refused; the report classifies each `hair_lobes`
//! graph as a compatibility prototype (`record::GraphClass`).

use std::collections::BTreeMap;

use starbreaker_shadergraph::binding::{MeshSource, Table, hair_prototype_table, tables};
use starbreaker_shadergraph::graph::{Graph, NodeId};
use starbreaker_shadergraph::light::LightRule;
use starbreaker_shadergraph::tidy::hair::{self, HairCut, HairRoles};

use super::ShaderGraphOptions;

/// The binding tables of an export with these options.
pub(crate) fn export_tables(options: &ShaderGraphOptions) -> Result<Vec<Table>, String> {
    let mut all = tables()?;
    if options.hair_prototype {
        let prototype = hair_prototype_table()?;
        if all.iter().any(|t| t.family == prototype.family) {
            return Err(format!("the family {} already has a binding table", prototype.family));
        }
        all.push(prototype);
    }
    Ok(all)
}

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
