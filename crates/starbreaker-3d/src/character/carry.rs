//! The carry ports of a dressed character: the rows of the builder's section 5
//! (weapons and gear), plan sections 3.2 and 3.3, step W1. All rules come from
//! the port definitions in DataCore; no port name is in the code.
//!
//! - [`PortInfo::of`] / [`port_infos`]: one `SItemPortDef` (its name, display
//!   key, flags, bone, types, sizes, required tags, pendulum values).
//! - [`ItemNode`]: the dressed tree (the body, the worn pieces, the carried
//!   items) with the ports and bones of each worn item.
//! - [`carry_ports`]: the port list (pure). A port is a row when it hangs its
//!   item on a bone (`SItemPortDefAttachmentImplementationBone`) and either is a
//!   hand (flag `usegripdata`) or has no flag `invisible` / `uneditable` and is
//!   not an armour slot (it accepts no armour type of the catalogue: those are
//!   section 4's rows). A port with the flag `transferable` gives way to the port
//!   of the same name on an item worn below its owner (the backpack's back ports
//!   over the core's, the core's over the undersuit's). A row whose bone the
//!   outfit lacks has a reason (C0 spike, WOR-1436 sections 2.1, 2.4, 2.6).
//! - [`ports_given_back`]: for each worn rigid item, the rows that come back
//!   when it comes off (the port list of the tree without it, less the rows
//!   of the list): the ports of the same name that its ports took over (a
//!   backpack's back ports give the core's back), WOR-1983. Each
//!   [`GivenRow`] has its place in that list, so the add-on rebuilds it in
//!   the program's order.
//! - [`CarryPort::accepts`]: an item fits a row (type and sub-type, size,
//!   required tags).
//! - [`carry_types`]: the item types (with sub-types) that the carry rows of
//!   the catalogue's armour accept: the types of the item catalogue
//!   ([`super::catalogue::ItemCatalogue`]).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use starbreaker_datacore::Database;
use starbreaker_datacore::query::value::Value;
use starbreaker_datacore::types::Record;

use super::CharacterError;
use super::wear::PortType;

/// The port attachment that hangs the item on a bone.
const BONE_ATTACHMENT: &str = "SItemPortDefAttachmentImplementationBone";
/// A hand: the engine places a held item with its grip data.
pub(crate) const HAND_FLAG: &str = "usegripdata";
/// Ports that are not shown or not changed by the player.
const HIDDEN_FLAGS: [&str; 2] = ["invisible", "uneditable"];
/// The port gives way to a port of the same name on an item worn below it.
const TRANSFERABLE_FLAG: &str = "transferable";

/// One item port of an item, as the port list needs it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PortInfo {
    pub name: String,
    /// `DisplayName` (a localization key, `@itemPort_wep_stocked_2`).
    pub display_key: String,
    pub flags: Vec<String>,
    /// A bone port; `false`: skin, entity or other.
    pub bone_port: bool,
    /// The bone of the port's own helper (no sub-helper chosen).
    pub bone: String,
    pub types: Vec<PortType>,
    pub min_size: i64,
    pub max_size: i64,
    pub required_tags: Vec<String>,
    /// The helper's `SimulationParams` (`null`: none).
    pub pendulum: serde_json::Value,
}

/// One item of the dressed tree.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ItemNode {
    /// The port on the parent item.
    pub port: String,
    /// Entity class name; empty: an item the `.chf` keeps (the body).
    pub class: String,
    /// English display name (empty when none).
    pub name: String,
    /// The item is carried on a carry port: its own ports are not rows.
    pub carried: bool,
    /// No `.skin`: its port bones are nodes of its own mesh.
    pub rigid: bool,
    pub ports: Vec<PortInfo>,
    /// Bones of its skin (or nodes of its rigid mesh).
    pub bones: BTreeSet<String>,
    pub children: Vec<ItemNode>,
}

/// An item on a port.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CarriedItem {
    pub class: String,
    pub name: String,
}

/// One row of the port list (see the module docs).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CarryPort {
    pub port: String,
    /// The ports from the body down to this one (as an outfit piece's).
    pub port_path: Vec<String>,
    /// Display text of the port (its `DisplayName` in `global.ini`, else its name).
    pub label: String,
    /// Class of the item that owns the port; empty: the body.
    pub owner: String,
    /// Display name of that item; empty: the body.
    pub owner_name: String,
    /// The port bone (a node of the owner's mesh when `owner_rigid`).
    pub bone: String,
    pub owner_rigid: bool,
    /// A hand (`usegripdata`).
    pub hand: bool,
    /// The hand of a hand port (`EHandMode`: `RightHand` / `LeftHand`, from
    /// its bone's side; [`super::carry_build`] fills it); empty otherwise.
    pub hand_mode: String,
    pub types: Vec<PortTypeOut>,
    pub min_size: i64,
    pub max_size: i64,
    pub required_tags: Vec<String>,
    pub item: Option<CarriedItem>,
    /// Why the port cannot be used; empty: it can.
    pub reason: String,
    pub pendulum: serde_json::Value,
}

/// A [`PortType`] in the result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortTypeOut {
    #[serde(rename = "type")]
    pub item_type: String,
    pub sub_types: Vec<String>,
}

/// What [`CarryPort::accepts`] checks of an item.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ItemFit {
    pub item_type: String,
    pub sub_type: String,
    pub size: i64,
    pub tags: Vec<String>,
}

impl CarryPort {
    /// The key `--attach` takes: the port path joined with `/`.
    pub fn key(&self) -> String {
        self.port_path.join("/")
    }

    /// Why `item` does not fit this port (`None`: it fits): its type with a
    /// listed sub-type (an empty sub-type list takes any), its size in
    /// `min_size..=max_size`, and each required port tag on the item (`$tag`
    /// matches `tag`, as for worn pieces).
    pub fn accepts(&self, item: &ItemFit) -> Option<String> {
        let typed = self.types.iter().any(|t| {
            t.item_type.eq_ignore_ascii_case(&item.item_type)
                && (t.sub_types.is_empty() || t.sub_types.iter().any(|s| s.eq_ignore_ascii_case(&item.sub_type)))
        });
        if !typed {
            return Some(format!("the port does not take {}/{}", item.item_type, item.sub_type));
        }
        if item.size < self.min_size || item.size > self.max_size {
            return Some(format!("size {} is not in {}..{}", item.size, self.min_size, self.max_size));
        }
        let missing: Vec<&String> = self
            .required_tags
            .iter()
            .filter(|tag| !item.tags.iter().any(|t| t.eq_ignore_ascii_case(tag.trim_start_matches('$'))))
            .collect();
        (!missing.is_empty()).then(|| format!("the item lacks the port tags {missing:?}"))
    }
}

impl PortInfo {
    /// The [`PortInfo`] of an `SItemPortDef` value; `None` with no name.
    pub fn of(port: &Value) -> Option<Self> {
        let implementation = field(port, "AttachmentImplementation");
        let bone_port = matches!(implementation, Some(Value::Object { type_name, .. }) if *type_name == BONE_ATTACHMENT);
        let helper = implementation.and_then(|i| field(i, "Helper")).and_then(|n| field(n, "Helper"));
        let types = match field(port, "Types") {
            Some(Value::Array(types)) => types
                .iter()
                .filter_map(|t| {
                    let sub_types = match field(t, "SubTypes") {
                        Some(Value::Array(subs)) => subs.iter().map(|s| text(s).unwrap_or_default()).collect(),
                        _ => Vec::new(),
                    };
                    Some(PortType { name: text(field(t, "Type")?)?, sub_types })
                })
                .collect(),
            _ => Vec::new(),
        };
        Some(Self {
            name: text(field(port, "Name")?)?,
            display_key: field(port, "DisplayName").and_then(text).unwrap_or_default(),
            flags: words(field(port, "Flags").and_then(text)),
            bone_port,
            bone: helper.and_then(|h| field(h, "Name")).and_then(text).unwrap_or_default(),
            types,
            min_size: field(port, "MinSize").map(int).unwrap_or(0),
            max_size: field(port, "MaxSize").map(int).unwrap_or(0),
            required_tags: words(field(port, "RequiredPortTags").and_then(text)),
            pendulum: helper
                .and_then(|h| field(h, "SimulationParams"))
                .map(super::rigid::value_json)
                .unwrap_or_default(),
        })
    }

    fn has_flag(&self, flag: &str) -> bool {
        self.flags.iter().any(|f| f.eq_ignore_ascii_case(flag))
    }
}

/// The ports of `record` (`SItemPortContainerComponentParams.Ports`); none
/// for a record type with no item ports.
pub fn port_infos(db: &Database, record: &Record) -> Result<Vec<PortInfo>, CharacterError> {
    let Ok(path) = db.compile_path::<Value>(record.struct_id(), "Components[SItemPortContainerComponentParams].Ports") else {
        return Ok(Vec::new());
    };
    let values = db
        .query::<Value>(&path, record)
        .map_err(|e| CharacterError::Loadout(format!("item ports of {}: {e}", record.id)))?;
    Ok(values
        .iter()
        .flat_map(|ports| match ports {
            Value::Array(items) => items.iter().collect::<Vec<_>>(),
            other => vec![other],
        })
        .filter_map(PortInfo::of)
        .collect())
}

/// Whether `port` is a row of the port list for an owner that is worn
/// (the module docs): `is_slot` says whether a port is an armour slot.
fn is_row(port: &PortInfo, is_slot: &impl Fn(&PortInfo) -> bool) -> bool {
    port.bone_port
        && (port.has_flag(HAND_FLAG) || (!HIDDEN_FLAGS.iter().any(|f| port.has_flag(f)) && !is_slot(port)))
}

/// The port list of the dressed tree `root` (the module docs), in tree order
/// (the body's ports first). `label` gives a port's display text from its
/// display key (`None`: the port name is the label).
pub fn carry_ports(
    root: &ItemNode,
    is_slot: impl Fn(&PortInfo) -> bool,
    label: impl Fn(&str) -> Option<String>,
) -> Vec<CarryPort> {
    fn port_names_below(node: &ItemNode, out: &mut BTreeSet<String>) {
        for child in node.children.iter().filter(|c| !c.carried) {
            out.extend(child.ports.iter().map(|p| p.name.to_ascii_lowercase()));
            port_names_below(child, out);
        }
    }
    fn armature(node: &ItemNode, out: &mut BTreeSet<String>) {
        if !node.rigid {
            out.extend(node.bones.iter().map(|b| b.to_ascii_lowercase()));
        }
        node.children.iter().filter(|c| !c.carried).for_each(|c| armature(c, out));
    }
    let mut bones = BTreeSet::new();
    armature(root, &mut bones);
    let mut rows = Vec::new();
    let mut stack: Vec<(&ItemNode, Vec<String>)> = vec![(root, vec![root.port.clone()])];
    while let Some((node, path)) = stack.pop() {
        let mut below = BTreeSet::new();
        port_names_below(node, &mut below);
        for port in node.ports.iter().filter(|p| is_row(p, &is_slot)) {
            if port.has_flag(TRANSFERABLE_FLAG) && below.contains(&port.name.to_ascii_lowercase()) {
                continue;
            }
            let item = node
                .children
                .iter()
                .find(|c| c.port.eq_ignore_ascii_case(&port.name) && !c.class.is_empty())
                .map(|c| CarriedItem { class: c.class.clone(), name: c.name.clone() });
            let has_bone = if node.rigid { node.bones.iter().any(|b| b.eq_ignore_ascii_case(&port.bone)) } else { bones.contains(&port.bone.to_ascii_lowercase()) };
            let reason = if port.bone.is_empty() {
                "the port names no bone".to_owned()
            } else if !has_bone {
                format!("the outfit has no bone {} for this port", port.bone)
            } else {
                String::new()
            };
            rows.push(CarryPort {
                port: port.name.clone(),
                port_path: [path.clone(), vec![port.name.clone()]].concat(),
                label: label(&port.display_key).unwrap_or_else(|| port.name.clone()),
                owner: node.class.clone(),
                owner_name: if node.class.is_empty() { String::new() } else { node.name.clone() },
                bone: port.bone.clone(),
                owner_rigid: node.rigid,
                hand: port.has_flag(HAND_FLAG),
                hand_mode: String::new(),
                types: port.types.iter().map(|t| PortTypeOut { item_type: t.name.clone(), sub_types: t.sub_types.clone() }).collect(),
                min_size: port.min_size,
                max_size: port.max_size,
                required_tags: port.required_tags.clone(),
                item,
                reason,
                pendulum: port.pendulum.clone(),
            });
        }
        // Children in reverse so the stack pops them in tree order.
        for child in node.children.iter().rev().filter(|c| !c.carried) {
            stack.push((child, [path.clone(), vec![child.port.clone()]].concat()));
        }
    }
    rows
}

/// The rows that one worn rigid item gives back when it comes off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GivenBack {
    /// The item's port path (as an outfit item's `port_path`).
    pub port_path: Vec<String>,
    /// The rows of the port list without the item that the list does not have.
    pub ports: Vec<GivenRow>,
}

/// A row that comes back, with its place in the port list without the item:
/// the list less the item's rows, with each such row inserted at its `index`
/// (in order), is that list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GivenRow {
    pub index: usize,
    #[serde(flatten)]
    pub port: CarryPort,
}

/// [`GivenBack`] of each worn (not carried) rigid item of `root` that gives
/// back a row, in tree order (the module docs). A rigid item is not in the
/// armature (`carry_ports`), so its removal changes no bone reason: the rows
/// that come back are the whole change of the list besides its own rows.
pub fn ports_given_back(
    root: &ItemNode,
    is_slot: impl Fn(&PortInfo) -> bool,
    label: impl Fn(&str) -> Option<String>,
) -> Vec<GivenBack> {
    fn rigid_paths(node: &ItemNode, path: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
        for child in node.children.iter().filter(|c| !c.carried) {
            path.push(child.port.clone());
            if child.rigid {
                out.push(path.clone());
            }
            rigid_paths(child, path, out);
            path.pop();
        }
    }
    fn without(node: &mut ItemNode, path: &[String]) {
        match path {
            [port] => node.children.retain(|c| c.port != *port || c.carried),
            [port, rest @ ..] => node.children.iter_mut().filter(|c| c.port == *port && !c.carried).for_each(|c| without(c, rest)),
            [] => {}
        }
    }
    let mut paths = Vec::new();
    rigid_paths(root, &mut vec![root.port.clone()], &mut paths);
    let now: BTreeSet<String> = carry_ports(root, &is_slot, &label).iter().map(CarryPort::key).collect();
    paths
        .into_iter()
        .filter_map(|path| {
            let mut tree = root.clone();
            without(&mut tree, &path[1..]);
            let ports: Vec<GivenRow> = carry_ports(&tree, &is_slot, &label)
                .into_iter()
                .enumerate()
                .filter(|(_, r)| !now.contains(&r.key()))
                .map(|(index, port)| GivenRow { index, port })
                .collect();
            (!ports.is_empty()).then_some(GivenBack { port_path: path, ports })
        })
        .collect()
}

/// The item types (each with its sub-types; empty: any) that the carry rows
/// of `pieces` accept, hands left out: the hand accepts almost any type
/// (armour, food, cargo), so the types a carry port of the armour takes are
/// the ones the item menus offer (C0 spike, WOR-1436 section 2.3).
pub fn carry_types<'p>(pieces: impl IntoIterator<Item = &'p [PortInfo]>, is_slot: impl Fn(&PortInfo) -> bool) -> Vec<PortType> {
    let mut out: Vec<PortType> = Vec::new();
    for port in pieces.into_iter().flatten().filter(|p| is_row(p, &is_slot) && !p.has_flag(HAND_FLAG)) {
        for t in &port.types {
            match out.iter_mut().find(|o| o.name.eq_ignore_ascii_case(&t.name)) {
                // An empty list takes any sub-type and stays empty.
                Some(o) if o.sub_types.is_empty() => {}
                Some(o) if t.sub_types.is_empty() => o.sub_types.clear(),
                Some(o) => {
                    for s in &t.sub_types {
                        if !o.sub_types.iter().any(|x| x.eq_ignore_ascii_case(s)) {
                            o.sub_types.push(s.clone());
                        }
                    }
                }
                None => out.push(t.clone()),
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// An item's `AttachDef.Size` (0 when it has none).
pub fn attach_size(db: &Database, record: &Record) -> i64 {
    db.compile_path::<Value>(record.struct_id(), "Components[SAttachableComponentParams].AttachDef.Size")
        .ok()
        .and_then(|path| db.query::<Value>(&path, record).ok())
        .and_then(|values| values.first().map(int))
        .unwrap_or(0)
}

fn words(s: Option<String>) -> Vec<String> {
    s.map(|s| s.split_whitespace().map(str::to_owned).collect()).unwrap_or_default()
}

fn int(v: &Value) -> i64 {
    match v {
        Value::Int8(v) => *v as i64,
        Value::Int16(v) => *v as i64,
        Value::Int32(v) => *v as i64,
        Value::Int64(v) => *v,
        Value::UInt8(v) => *v as i64,
        Value::UInt16(v) => *v as i64,
        Value::UInt32(v) => *v as i64,
        Value::UInt64(v) => *v as i64,
        _ => 0,
    }
}

fn text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) | Value::Enum(s) | Value::Locale(s) if !s.is_empty() => Some((*s).to_owned()),
        _ => None,
    }
}

fn field<'v, 'a>(v: &'v Value<'a>, name: &str) -> Option<&'v Value<'a>> {
    match v {
        Value::Object { fields, .. } => fields.iter().find(|(k, _)| *k == name).map(|(_, v)| v),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
