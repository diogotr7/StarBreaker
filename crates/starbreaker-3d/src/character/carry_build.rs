//! Items on ports in `character build` (step W1): the dressed tree of a
//! placement with the ports and bones of each worn item, the port list of
//! [`super::carry`], and `--attach <port>=<class>`.
//!
//! - [`AttachRequest`]: one `--attach` argument.
//! - [`place_carried`]: the port list of the dressed character before the
//!   requests, each request checked against its row (the row's reason, a free
//!   port, the item's type, size and tags, a geometry; on a hand port a grip
//!   for that hand with its helper in the mesh) and added to the
//!   loadout tree under the port's owner, and the port list after, each
//!   usable hand row with its hand (`hand_mode`, from its bone), and the rows
//!   each worn rigid item gives back when it comes off
//!   ([`super::carry::ports_given_back`]). The export
//!   then places each carried item as a rigid item ([`super::rigid`],
//!   [`super::outfit`]): the one rule for an item on a bone.
//! - [`Carried::held_by`]: an attached item that the export did not hold is
//!   moved to `not_attached`.
//! - [`dressed_tree`]: the [`ItemNode`] tree of a loadout entry tree on a
//!   `.chf`: an item the `.chf` keeps (empty name) has the record of its CHF
//!   port. The bones of a skinned item are its skin's (the body's also the
//!   actor skeleton's: the hands' bones); those of a rigid item are the
//!   nodes of its own mesh.

use std::collections::{BTreeSet, HashMap};

use serde::Serialize;
use starbreaker_chf::{ChfData, ItemPort};
use starbreaker_datacore::Database;
use starbreaker_datacore::loadout::EntityIndex;
use starbreaker_datacore::types::Record;
use starbreaker_p4k::MappedP4k;

use super::CharacterError;
use super::carry::{CarryPort, GivenBack, ItemFit, ItemNode, PortInfo, attach_size, carry_ports, port_infos, ports_given_back};
use super::loadout::{LoadoutEntry, worn_geometry};
use super::wear::first_text;

/// One `--attach <port>=<class>`: `port` is a row's key (its port path
/// joined with `/`) or its port name when one row has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachRequest {
    pub port: String,
    pub class: String,
}

impl std::str::FromStr for AttachRequest {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s.split_once('=') {
            Some((port, class)) if !port.trim().is_empty() && !class.trim().is_empty() => {
                Ok(Self { port: port.trim().into(), class: class.trim().into() })
            }
            _ => Err(format!("--attach {s:?}: use <port>=<class>")),
        }
    }
}

/// An item that a request put on a port.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Attached {
    pub port_path: Vec<String>,
    pub class: String,
    pub name: String,
}

/// A request that is not met, with the cause.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NotAttached {
    pub port: String,
    pub class: String,
    pub cause: String,
}

/// What [`place_carried`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Carried {
    /// The port list of the dressed character with the carried items.
    pub ports: Vec<CarryPort>,
    /// The rows each worn rigid item gives back when it comes off.
    pub given_back: Vec<GivenBack>,
    pub attached: Vec<Attached>,
    pub not_attached: Vec<NotAttached>,
}

impl Carried {
    /// `self` with each attached item that the export's `outfit` block does
    /// not hold (in `rigid[]` at its port path) moved to `not_attached`: it
    /// failed to load (the log has the cause).
    pub fn held_by(mut self, outfit: &serde_json::Value) -> Self {
        let rigid = outfit["rigid"].as_array().cloned().unwrap_or_default();
        let (held, lost): (Vec<_>, Vec<_>) = std::mem::take(&mut self.attached)
            .into_iter()
            .partition(|a| rigid.iter().any(|r| r["port_path"] == serde_json::json!(a.port_path)));
        self.attached = held;
        self.not_attached.extend(lost.into_iter().map(|a| NotAttached {
            port: a.port_path.join("/"),
            class: a.class,
            cause: "the item did not load (see the log)".into(),
        }));
        self
    }
}

/// What the port list reads besides the tree.
pub struct CarryContext<'a> {
    pub p4k: &'a MappedP4k,
    pub db: &'a Database<'a>,
    pub chf: &'a ChfData,
    pub localization: &'a HashMap<String, String>,
    pub is_slot: &'a dyn Fn(&PortInfo) -> bool,
}

/// Put the `requests` on the ports of the character dressed in `entries`
/// (the [`super::wear::Placement`] tree; changed in place) and return the
/// port list after (see the module docs).
pub fn place_carried(
    cx: &CarryContext<'_>,
    entries: &mut [LoadoutEntry],
    requests: &[AttachRequest],
) -> Result<Carried, CharacterError> {
    let index = EntityIndex::new(cx.db);
    let gender = super::gender_tag(cx.chf.dna.gender_hash);
    let mut bones = HashMap::new();
    let label = |key: &str| super::catalogue::localized(key, cx.localization);
    let mut carried_paths: Vec<Vec<String>> = Vec::new();
    let mut out = Carried::default();
    if !requests.is_empty() {
        let tree = dressed_tree(cx, &index, entries, &carried_paths, &mut bones)?;
        let rows = carry_ports(&tree, cx.is_slot, label);
        for request in requests {
            let refuse = |cause: String| NotAttached { port: request.port.clone(), class: request.class.clone(), cause };
            let matches: Vec<&CarryPort> = rows
                .iter()
                .filter(|r| r.key().eq_ignore_ascii_case(&request.port) || r.port.eq_ignore_ascii_case(&request.port))
                .collect();
            let row = match matches.as_slice() {
                [row] => *row,
                [] => {
                    out.not_attached.push(refuse("the outfit has no such carry port".into()));
                    continue;
                }
                _ => {
                    out.not_attached.push(refuse("more than one port has that name; give the port path".into()));
                    continue;
                }
            };
            match check(cx, &index, gender, row, &request.class, &carried_paths) {
                Err(cause) => out.not_attached.push(refuse(cause)),
                Ok(name) => {
                    insert(entries, &row.port_path, &request.class);
                    carried_paths.push(row.port_path.clone());
                    out.attached.push(Attached { port_path: row.port_path.clone(), class: request.class.clone(), name });
                }
            }
        }
    }
    let tree = dressed_tree(cx, &index, entries, &carried_paths, &mut bones)?;
    out.ports = carry_ports(&tree, cx.is_slot, label);
    out.given_back = ports_given_back(&tree, cx.is_slot, label);
    let rows = out.ports.iter_mut().chain(out.given_back.iter_mut().flat_map(|g| g.ports.iter_mut().map(|r| &mut r.port)));
    for row in rows.filter(|r| r.hand && r.reason.is_empty()) {
        row.hand_mode = super::outfit::held_hand(cx.p4k, cx.db, gender, &row.bone)?.mode().to_owned();
    }
    Ok(out)
}

/// Whether `class` may go on `row`: its display name, or the cause.
fn check(
    cx: &CarryContext<'_>,
    index: &EntityIndex,
    gender: &str,
    row: &CarryPort,
    class: &str,
    carried: &[Vec<String>],
) -> Result<String, String> {
    if !row.reason.is_empty() {
        return Err(row.reason.clone());
    }
    if let Some(item) = &row.item {
        return Err(format!("the port holds {}", item.class));
    }
    if carried.contains(&row.port_path) {
        return Err("another --attach took the port".into());
    }
    let record = index.find_record(class).ok_or_else(|| "no such item".to_owned())?;
    let attach = |field: &str| first_text(cx.db, record, &format!("Components[SAttachableComponentParams].AttachDef.{field}"));
    let fit = ItemFit {
        item_type: attach("Type").ok_or_else(|| "the item has no AttachDef type".to_owned())?,
        sub_type: attach("SubType").unwrap_or_default(),
        size: attach_size(cx.db, record),
        tags: attach("Tags").map(|t| t.split_whitespace().map(str::to_owned).collect()).unwrap_or_default(),
    };
    if let Some(cause) = row.accepts(&fit) {
        return Err(cause);
    }
    let geometry = super::rigid::rigid_geometry(cx.db, record, gender).ok_or_else(|| "the item has no geometry".to_owned())?;
    if row.hand {
        // A hand holds the item by its grip for that hand (`super::grip`),
        // at the grip's helper of the item's mesh.
        let hand = super::outfit::held_hand(cx.p4k, cx.db, gender, &row.bone).map_err(|e| e.to_string())?;
        let grip = super::grip::grip(cx.db, record, hand)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("the item has no {} grip", hand.mode()))?;
        if !grip.helper.is_empty() && super::rigid::helper_transform(cx.p4k, &geometry, &grip.helper).is_err() {
            return Err(format!("the item's mesh has no grip helper {}", grip.helper));
        }
    }
    Ok(super::catalogue::display_name(cx.db, record, cx.localization).unwrap_or_default())
}

/// Add `class` on the port at `path` (from the root entry down).
fn insert(entries: &mut [LoadoutEntry], path: &[String], class: &str) {
    let (Some((port, owners)), Some(root)) = (path.split_last(), entries.first_mut()) else { return };
    let mut node = root;
    for name in &owners[1..] {
        let Some(i) = node.children.iter().position(|c| c.port.eq_ignore_ascii_case(name)) else { return };
        node = &mut node.children[i];
    }
    node.children.push(LoadoutEntry { port: port.clone(), item: class.to_owned(), children: Vec::new() });
}

/// The [`ItemNode`] tree of the root entry of `entries` (see the module
/// docs); the entries at `carried` port paths are carried items. `bones`
/// caches the bones of each geometry.
pub fn dressed_tree(
    cx: &CarryContext<'_>,
    index: &EntityIndex,
    entries: &[LoadoutEntry],
    carried: &[Vec<String>],
    bones: &mut HashMap<String, BTreeSet<String>>,
) -> Result<ItemNode, CharacterError> {
    let root = entries.first().ok_or_else(|| CharacterError::Loadout("the placement has no root entry".into()))?;
    let gender = super::gender_tag(cx.chf.dna.gender_hash);
    let mut tree = node(cx, index, gender, root, Some(&cx.chf.itemport), &mut vec![root.port.clone()], carried, bones)?;
    // The armature is the actor skeleton (the hands' weapon bones are in it)
    // with each skin's bones.
    if let Some(chr) = super::body::actor_skeleton_path(cx.db, gender) {
        tree.bones.extend(geometry_bones(cx, &chr, false, bones));
    }
    Ok(tree)
}

/// The bones of the skin or skeleton `geometry`, or (`rigid`) the helpers
/// of a rigid mesh; cached in `cache`. A file that cannot be read gives no
/// bones (its ports then have the missing-bone reason) and a line on stderr.
fn geometry_bones(cx: &CarryContext<'_>, geometry: &str, rigid: bool, cache: &mut HashMap<String, BTreeSet<String>>) -> BTreeSet<String> {
    cache
        .entry(geometry.to_owned())
        .or_insert_with(|| {
            let read = if rigid {
                super::rigid::helpers(cx.p4k, geometry).map(|h| h.into_iter().map(|(n, _)| n).collect())
            } else {
                super::p4k_read(cx.p4k, &format!(r"Data\{}", geometry.trim_start_matches(['/', '\\']).replace('/', r"\")))
                    .and_then(|bytes| {
                        crate::skeleton::parse_skeleton(&bytes)
                            .map(|b| b.into_iter().map(|b| b.name).collect())
                            .ok_or_else(|| CharacterError::Loadout(format!("{geometry}: no bone table")))
                    })
            };
            read.unwrap_or_else(|e| {
                eprintln!("port bones of {geometry}: {e}");
                BTreeSet::new()
            })
        })
        .clone()
}

#[allow(clippy::too_many_arguments)]
fn node(
    cx: &CarryContext<'_>,
    index: &EntityIndex,
    gender: &str,
    entry: &LoadoutEntry,
    chf_port: Option<&ItemPort>,
    path: &mut Vec<String>,
    carried: &[Vec<String>],
    bones: &mut HashMap<String, BTreeSet<String>>,
) -> Result<ItemNode, CharacterError> {
    let record = if entry.item.is_empty() {
        chf_port.filter(|p| !p.id.is_empty()).and_then(|p| cx.db.record_by_id(&p.id))
    } else {
        index.find_record(&entry.item)
    };
    let mut out = ItemNode {
        port: entry.port.clone(),
        class: entry.item.clone(),
        carried: carried.iter().any(|c| c == path),
        ..Default::default()
    };
    if let Some(record) = record {
        out.name = super::catalogue::display_name(cx.db, record, cx.localization).unwrap_or_default();
        if !out.carried {
            out.ports = port_infos(cx.db, record)?;
            (out.rigid, out.bones) = item_bones(cx, gender, record, bones);
        }
    }
    for child in &entry.children {
        let chf_child = if child.item.is_empty() {
            chf_port.and_then(|p| p.children.iter().find(|c| c.name.to_string().eq_ignore_ascii_case(&child.port)))
        } else {
            None
        };
        path.push(child.port.clone());
        out.children.push(node(cx, index, gender, child, chf_child, path, carried, bones)?);
        path.pop();
    }
    Ok(out)
}

/// Whether `record` is a rigid item, and its bones: its skin's bones, or
/// the helpers of its rigid mesh ([`geometry_bones`]).
fn item_bones(cx: &CarryContext<'_>, gender: &str, record: &Record, cache: &mut HashMap<String, BTreeSet<String>>) -> (bool, BTreeSet<String>) {
    let skinned = worn_geometry(cx.db, record, gender, &[gender.to_owned()]).filter(|w| !w.other_gender).map(|w| w.geometry);
    let (rigid, geometry) = match skinned {
        Some(g) => (false, g),
        None => match super::rigid::rigid_geometry(cx.db, record, gender) {
            Some(g) => (true, g),
            None => return (false, BTreeSet::new()),
        },
    };
    (rigid, geometry_bones(cx, &geometry, rigid, cache))
}
