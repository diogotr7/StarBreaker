//! The node data files, read one time: [`catalogue`] and [`fixed_groups`]. `mesh_object` reads
//! `mesh_objects.json`.
//!
//! `data/README.md` says where the files come from; `blender_addon/scripts/dump_node_data.py` at
//! the tag `last-material-builder` has their shape in its header. [`spec`] turns the stored form of
//! a node into a [`NodeSpec`].

use std::collections::BTreeMap;
use std::sync::LazyLock;

use rustc_hash::FxHashMap;
use serde::Deserialize;
use serde_json::{Map, Value};
use starbreaker_blend::dna::Record;
use starbreaker_blend::node_tree::{NodeSpec, SocketRange, SocketSpec, SocketValue, SOCK_HIDDEN, SOCK_HIDE_VALUE, SOCK_MULTI_INPUT, SOCK_UNAVAILABLE};

/// The node groups that do not depend on a material: nodes, settings, sockets, links, version
/// stamps.
pub const FIXED_GROUPS_JSON: &str = include_str!("../data/fixed_groups.json");

/// Each node type of the compositor that the display of a planet scene uses, as `node_catalogue.json` has those of a material.
const COMPOSITOR_NODES_JSON: &str = include_str!("../data/compositor_nodes.json");

/// Each node type that a material uses: its number, storage, settings and sockets.
pub const NODE_CATALOGUE_JSON: &str = include_str!("../data/node_catalogue.json");

#[derive(Debug, Deserialize)]
pub struct Catalogue {
    /// The version of the graph groups: a new number when `emit` makes other nodes for a graph.
    pub emitter_version: i32,
    pub nodes: FxHashMap<String, CatalogueNode>,
}

#[derive(Debug, Deserialize)]
pub struct CompositorNodes {
    pub nodes: FxHashMap<String, CatalogueNode>,
}

#[derive(Debug, Deserialize)]
pub struct CatalogueNode {
    /// The name that Blender gives a new node of this type.
    pub name: String,
    pub width: f32,
    pub settings: FxHashMap<String, Setting>,
    #[serde(flatten)]
    pub node: StoredNode,
}

#[derive(Debug, Deserialize)]
pub struct Setting {
    /// The number of each value of an enum.
    #[serde(default)]
    pub values: FxHashMap<String, i32>,
}

/// The parts of a node as the file has them.
#[derive(Debug, Deserialize)]
pub struct StoredNode {
    #[serde(rename = "type")]
    pub node_type: i16,
    pub custom: (i16, i16, f32, f32),
    pub storage: Option<Map<String, Value>>,
    pub inputs: Vec<StoredSocket>,
    pub outputs: Vec<StoredSocket>,
}

#[derive(Debug, Deserialize)]
pub struct StoredSocket {
    pub identifier: String,
    pub name: String,
    pub idname: String,
    pub flag: i16,
    pub default: Option<StoredDefault>,
}

/// A `bNodeSocketValue*` struct.
#[derive(Debug, Deserialize)]
pub struct StoredDefault {
    #[serde(rename = "struct")]
    pub name: String,
    #[serde(alias = "value_euler")]
    pub value: Value,
    pub subtype: Option<i32>,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

#[derive(Debug, Deserialize)]
pub struct FixedGroups {
    pub groups: FxHashMap<String, FixedGroup>,
}

#[derive(Debug, Deserialize)]
pub struct FixedGroup {
    pub properties: Map<String, Value>,
    pub interface: Vec<InterfaceItem>,
    /// By name: Blender does not use the order of nodes.
    pub nodes: BTreeMap<String, FixedNode>,
    /// `[from node, socket identifier, to node, socket identifier]`.
    pub links: Vec<[String; 4]>,
}

#[derive(Debug, Deserialize)]
pub struct InterfaceItem {
    pub identifier: String,
    pub name: String,
    pub socket_type: String,
    /// 1 input, 2 output.
    pub flag: i32,
    pub data: Option<StoredDefault>,
}

#[derive(Debug, Deserialize)]
pub struct FixedNode {
    pub idname: String,
    pub label: String,
    pub group: Option<String>,
    pub location: [f32; 2],
    pub width: f32,
    pub settings: Map<String, Value>,
    #[serde(flatten)]
    pub node: StoredNode,
}

pub fn catalogue() -> &'static Catalogue {
    static DATA: LazyLock<Catalogue> =
        LazyLock::new(|| serde_json::from_str(NODE_CATALOGUE_JSON).expect("node_catalogue.json is as the dump script writes it"));
    &DATA
}

pub fn compositor_nodes() -> &'static CompositorNodes {
    static DATA: LazyLock<CompositorNodes> =
        LazyLock::new(|| serde_json::from_str(COMPOSITOR_NODES_JSON).expect("compositor_nodes.json is as its script writes it"));
    &DATA
}

pub fn fixed_groups() -> &'static FixedGroups {
    static DATA: LazyLock<FixedGroups> =
        LazyLock::new(|| serde_json::from_str(FIXED_GROUPS_JSON).expect("fixed_groups.json is as the dump script writes it"));
    &DATA
}

/// The parts of a node as [`NodeTree::add`](starbreaker_blend::node_tree::NodeTree::add) takes
/// them. `custom` is not a part of it: the caller sets it on the node.
pub fn spec(name: &'static str, idname: &'static str, width: f32, node: &'static StoredNode) -> NodeSpec {
    NodeSpec {
        name: name.into(),
        idname: idname.into(),
        node_type: node.node_type,
        storage: node.storage.as_ref().map(storage),
        width,
        inputs: node.inputs.iter().map(socket).collect(),
        outputs: node.outputs.iter().map(socket).collect(),
    }
}

fn socket(stored: &'static StoredSocket) -> SocketSpec {
    let value = match &stored.default {
        Some(default) => socket_value(default),
        None if stored.idname == "NodeSocketVirtual" => SocketValue::Extension,
        None if stored.idname == "NodeSocketShader" => SocketValue::Shader,
        None if stored.idname == "NodeSocketGeometry" => SocketValue::Geometry,
        None if stored.idname == "NodeSocketMatrix" => SocketValue::Matrix,
        None => panic!("the writer has no {}", stored.idname),
    };
    SocketSpec {
        // The writer sets the other bits (linked, collapsed) itself.
        flag: stored.flag & (SOCK_HIDDEN | SOCK_UNAVAILABLE | SOCK_HIDE_VALUE | SOCK_MULTI_INPUT),
        ..socket_spec(&stored.identifier, &stored.name, &stored.idname, value, stored.default.as_ref())
    }
}

/// The socket of an interface item.
pub fn interface_socket(item: &'static InterfaceItem) -> SocketSpec {
    let value = match &item.data {
        Some(data) => socket_value(data),
        None if item.socket_type == "NodeSocketShader" => SocketValue::Shader,
        None => panic!("the writer has no {}", item.socket_type),
    };
    socket_spec(&item.identifier, &item.name, &item.socket_type, value, item.data.as_ref())
}

fn socket_spec(
    identifier: &'static str, name: &'static str, idname: &'static str, value: SocketValue, default: Option<&StoredDefault>,
) -> SocketSpec {
    let range = default.and_then(|d| {
        Some(SocketRange { subtype: d.subtype?, min: d.min? as f32, max: d.max? as f32 })
    });
    SocketSpec { identifier: identifier.into(), name: name.into(), value, idname: Some(idname.into()), range, flag: 0 }
}

fn socket_value(default: &'static StoredDefault) -> SocketValue {
    match (&*default.name, &default.value) {
        ("bNodeSocketValueString", Value::String(text)) => return SocketValue::Text(text),
        ("bNodeSocketValueObject", Value::Null) => return SocketValue::Object(0),
        ("bNodeSocketValueCollection", Value::Null) => return SocketValue::Collection(0),
        ("bNodeSocketValueMaterial", Value::Null) => return SocketValue::Material(0),
        _ => {}
    }
    let numbers: Vec<f32> = match &default.value {
        Value::Array(items) => items.iter().filter_map(Value::as_f64).map(|v| v as f32).collect(),
        Value::Bool(value) => vec![f32::from(u8::from(*value))],
        value => value.as_f64().map(|v| v as f32).into_iter().collect(),
    };
    match (&*default.name, &*numbers) {
        ("bNodeSocketValueFloat", &[v]) => SocketValue::Float(v),
        ("bNodeSocketValueInt", &[v]) => SocketValue::Int(v as i32),
        ("bNodeSocketValueMenu", &[v]) => SocketValue::Menu(v as i32),
        ("bNodeSocketValueBoolean", &[v]) => SocketValue::Bool(v != 0.0),
        // Blender 5.3 has whole numbers in the size of a picture. The DNA of 5.1 has no such socket: there it is a vector.
        ("bNodeSocketValueVector" | "bNodeSocketValueIntVector", &[x, y, z, ..]) => SocketValue::Vector([x, y, z]),
        ("bNodeSocketValueRGBA", &[r, g, b, a]) => SocketValue::Color([r, g, b, a]),
        ("bNodeSocketValueRotation", &[x, y, z]) => SocketValue::Rotation([x, y, z]),
        (name, _) => panic!("the writer has no socket value for {name} {:?}", default.value),
    }
}

fn storage(stored: &Map<String, Value>) -> Record {
    record(stored["struct"].as_str().expect("the name of a struct is a text"), stored)
}

/// The struct `name` with these fields.
pub fn record(name: &str, fields: &Map<String, Value>) -> Record {
    let mut record = Record::new(name);
    for (field, value) in fields.iter().filter(|(field, _)| *field != "struct") {
        fill(&mut record, field, value);
    }
    record
}

fn fill(record: &mut Record, path: &str, value: &Value) {
    match value {
        Value::Null => {}
        Value::Bool(value) => _ = record.number(path, f64::from(u8::from(*value))),
        Value::Number(value) => _ = record.number(path, value.as_f64().expect("a JSON number")),
        Value::String(value) => _ = record.text(path, value),
        Value::Array(items) => items.iter().enumerate().for_each(|(i, item)| fill(record, &format!("{path}[{i}]"), item)),
        Value::Object(fields) => fields.iter().for_each(|(field, item)| fill(record, &format!("{path}.{field}"), item)),
    }
}
