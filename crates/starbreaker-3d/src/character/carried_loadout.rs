//! The default loadout of a carried item (step W1c): a rifle on a back port
//! keeps its magazine and sight, as `entity export <weapon>` gives them.
//!
//! - [`LoadoutPart`]: one item of the carried item's default loadout
//!   (`SEntityComponentDefaultLoadoutParams`, every level), with its object
//!   name in the package and the object it hangs on; recorded in the outfit's
//!   `rigid[].loadout`.
//! - [`loadout_parts`]: those parts, from DataCore. A port that the worn
//!   loadout already fills (an item under the carried item) keeps that item.
//! - [`loadout_payloads`]: the parts as package children, each one's mesh at
//!   its shared path, on its port helper of its parent: the pipeline's child
//!   loader ([`crate::pipeline::load_child_payloads`]); on an FPS weapon the
//!   direct parts take the weapon's anchor rule
//!   ([`crate::pipeline::resolve_weapon_assembly`]), as in the entity export.
//!
//! Object names: `<class>@<carry port>` like the carried item's own
//! ([`super::outfit::rigid_object`]), so the same rifle on two ports gives
//! two magazines; a class twice in one item adds its port
//! (`<class>@<carry port>/<port>`).

use std::collections::HashSet;

use serde::Serialize;
use starbreaker_datacore::Database;
use starbreaker_datacore::loadout::{LoadoutNode, resolve_loadout};
use starbreaker_datacore::types::Record;
use starbreaker_p4k::MappedP4k;

use crate::pipeline::ExportOptions;
use crate::types::{EntityPayload, ResolvedNode};

/// One item of a carried item's default loadout (see the module docs).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LoadoutPart {
    /// Object name in the package.
    pub object: String,
    pub class: String,
    pub record: String,
    /// The port on the parent.
    pub port: String,
    /// The object it hangs on: the carried item's, or another part's.
    pub parent: String,
}

/// The default loadout of `record` (the item carried on `carry_port`, object
/// `object`) less the ports in `filled` (port names of the item that the worn
/// loadout fills), depth first.
pub fn loadout_parts(db: &Database, record: &Record, object: &str, carry_port: &str, filled: &[String]) -> Vec<LoadoutPart> {
    let tree = resolve_loadout(db, record);
    let mut out = Vec::new();
    let top: Vec<&LoadoutNode> = tree.root.children.iter().filter(|n| !is_filled(n, filled)).collect();
    walk(&top, object, carry_port, &mut HashSet::new(), &mut out);
    out
}

fn is_filled(node: &LoadoutNode, filled: &[String]) -> bool {
    filled.iter().any(|p| p.eq_ignore_ascii_case(&node.item_port_name))
}

fn walk(nodes: &[&LoadoutNode], parent: &str, carry_port: &str, used: &mut HashSet<String>, out: &mut Vec<LoadoutPart>) {
    for node in nodes {
        let mut object = format!("{}@{carry_port}", node.entity_name);
        if !used.insert(object.clone()) {
            object = format!("{object}/{}", node.item_port_name);
            used.insert(object.clone());
        }
        out.push(LoadoutPart {
            object: object.clone(),
            class: node.entity_name.clone(),
            record: node.record.id.to_string(),
            port: node.item_port_name.clone(),
            parent: parent.to_owned(),
        });
        let children: Vec<&LoadoutNode> = node.children.iter().collect();
        walk(&children, &object, carry_port, used, out);
    }
}

/// The package children of `parts` (from [`loadout_parts`] of the same
/// `record`, `object`, `filled`): the item's loadout resolved and loaded by
/// the pipeline, renamed to the parts' objects. `item` is the carried item's
/// own payload (its mesh, nodes and bones place the parts on an FPS
/// weapon); `source_geometry` its DataCore geometry (a `.cdf`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn loadout_payloads(
    db: &Database,
    p4k: &MappedP4k,
    record: &Record,
    object: &str,
    filled: &[String],
    parts: &[LoadoutPart],
    source_geometry: &str,
    item: &EntityPayload,
    opts: &ExportOptions,
) -> Vec<EntityPayload> {
    if parts.is_empty() {
        return Vec::new();
    }
    let tree = resolve_loadout(db, record);
    let top: Vec<LoadoutNode> = tree.root.children.into_iter().filter(|n| !is_filled(n, filled)).collect();
    let mut resolved = crate::pipeline::resolve_children(db, p4k, &top, opts, &HashSet::new());
    let top: Vec<&LoadoutNode> = top.iter().collect();
    rename(&top, &mut resolved, &mut parts.iter());
    let mut specs = Vec::new();
    crate::pipeline::collect_child_payload_specs(&resolved, object, None, &mut specs);
    let mut payloads: Vec<_> = crate::pipeline::load_child_payloads(specs, db, p4k, opts, opts.material_mode, None)
        .into_iter()
        .map(|(_, payload)| payload)
        .collect();
    if crate::pipeline::classify_entity_kind(db, record) == crate::pipeline::EntityAssemblyKind::FpsWeapon {
        // The parts on the weapon itself take its anchor rule; a part's own
        // parts keep their port helpers on that part.
        let (mut direct, rest): (Vec<_>, Vec<_>) = payloads.into_iter().partition(|p| p.parent_entity_name == object);
        crate::pipeline::resolve_weapon_assembly(
            p4k,
            object,
            source_geometry,
            &item.geometry_path,
            &item.material_path,
            &item.mesh,
            item.nmc.as_ref(),
            &item.bones,
            item.skeleton_source_path.as_deref(),
            &mut direct,
        );
        payloads = direct.into_iter().chain(rest).collect();
    }
    payloads
}

/// Give each resolved node the object of its part: `parts` is in the order
/// of [`walk`] over `loadout`, and `resolved` mirrors `loadout` level by
/// level, except that the resolver drops the children of a node it skips (a
/// shield, an invisible port); their parts are passed over.
fn rename<'a>(loadout: &[&LoadoutNode], resolved: &mut [ResolvedNode], parts: &mut impl Iterator<Item = &'a LoadoutPart>) {
    for (i, node) in loadout.iter().enumerate() {
        let part = parts.next();
        let target = resolved.get_mut(i);
        let children: &mut [ResolvedNode] = match target {
            Some(r) => {
                if let Some(part) = part {
                    r.entity_name = part.object.clone();
                }
                &mut r.children
            }
            None => &mut [],
        };
        let next: Vec<&LoadoutNode> = node.children.iter().collect();
        rename(&next, children, parts);
    }
}
