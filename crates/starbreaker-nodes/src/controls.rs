//! The live face controls of a character: the port of `character/face_controls.py` and
//! `character/face_nodes.py`, which have the reasons.
//!
//! [`FaceControls::parse`] reads `root_entity.character.controls` of a `scene.json`.
//! [`FaceControls::of_material`] gives the controls of one submaterial, for
//! [`MaterialInputs::face`](crate::MaterialInputs::face). The materials then share one node
//! group with a node for each colour or number, which the add-on's sliders write.

use rustc_hash::FxHashMap;
use serde_json::{Map, Value};
use starbreaker_blend::node_tree::{NodeGroup, SocketValue};
use starbreaker_blend::{IdPropValue, PtrAlloc};

use crate::builder::Builder;
use crate::library::Library;
use crate::python_json::python_float;

/// The name and the label of the group node in the tree of a material.
pub(crate) const NODE_NAME: &str = "SB Character Controls";
const PROP_SIGNATURE: &str = "starbreaker_controls_signature";
const PROP_PATTERN: &str = "starbreaker_pattern:";
/// Blender keeps this many bytes of the name of a node, a socket or a custom property.
const NAME_BYTES: usize = 63;

#[derive(Debug, Clone, Copy, PartialEq)]
enum ControlValue {
    Colour([f64; 3]),
    Float(f64),
    /// A texture slot has the image of the character file, or its engine default.
    Pattern(bool),
}

/// One control, with the material path and submaterials that it reaches.
#[derive(Debug, Clone)]
struct Control {
    id: String,
    input: String,
    value: ControlValue,
    range: Option<[f64; 2]>,
    targets: Vec<(String, Vec<u64>)>,
}

/// The controls of one character package.
#[derive(Debug, Clone)]
pub struct FaceControls {
    package: String,
    controls: Vec<Control>,
}

/// The controls of one submaterial.
#[derive(Debug, Clone)]
pub struct MaterialControls<'a> {
    pub(crate) all: &'a FaceControls,
    /// Graph input or texture slot -> its control.
    by_input: FxHashMap<&'a str, &'a Control>,
}

/// A material path as both sides write it: no `Data/` root, `/`, lower case.
fn material_key(path: &str) -> String {
    let key = path.replace('\\', "/").to_lowercase();
    key.strip_prefix("data/").map(str::to_string).unwrap_or(key)
}

fn numbers<const N: usize>(value: &Value) -> Option<[f64; N]> {
    value.as_array()?.iter().map(Value::as_f64).collect::<Option<Vec<_>>>()?.try_into().ok()
}

impl Control {
    fn parse(data: &Value) -> Option<Self> {
        let text = |field: &str| data.get(field).and_then(Value::as_str).filter(|text| !text.is_empty()).map(str::to_string);
        let value = data.get("value")?;
        let value = match data.get("type")?.as_str()? {
            "colour" => ControlValue::Colour(numbers(value)?),
            "float" => ControlValue::Float(value.as_f64()?),
            "pattern" => ControlValue::Pattern(value.as_bool()?),
            _ => return None,
        };
        let targets = data.get("targets").and_then(Value::as_array).into_iter().flatten().filter_map(|target| {
            let submaterials = target.get("submaterials").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_u64);
            Some((material_key(target.get("material")?.as_str()?), submaterials.collect()))
        });
        Some(Self { id: text("id")?, input: text("input")?, value, range: data.get("range").and_then(numbers), targets: targets.collect() })
    }

    /// The value and the range as Python prints them.
    fn signature(&self) -> String {
        let tuple = |values: &[f64]| format!("({})", values.iter().map(|value| python_float(*value)).collect::<Vec<_>>().join(", "));
        let (kind, value) = match &self.value {
            ControlValue::Colour(value) => ("colour", tuple(value)),
            ControlValue::Float(value) => ("float", python_float(*value)),
            ControlValue::Pattern(true) => ("pattern", "True".into()),
            ControlValue::Pattern(false) => ("pattern", "False".into()),
        };
        format!("{}:{kind}:{value}:{}", self.id, self.range.map_or_else(|| "None".into(), |range| tuple(&range)))
    }

    /// The bytes of the longest name that Blender gets from the id.
    fn longest_name(&self) -> usize {
        let prefix = if self.socket_value().is_none() { PROP_PATTERN.len() } else { 0 };
        prefix + self.id.len()
    }

    /// The value of the control's node. `None`: a pattern has no node.
    fn socket_value(&self) -> Option<SocketValue> {
        match self.value {
            ControlValue::Colour([r, g, b]) => Some(SocketValue::Color([r as f32, g as f32, b as f32, 1.0])),
            ControlValue::Float(value) => Some(SocketValue::Float(value as f32)),
            ControlValue::Pattern(_) => None,
        }
    }
}

impl FaceControls {
    /// The controls of the character `character` (`root_entity.character` of the `scene.json`).
    /// `Err`: a control that Blender would give another name.
    pub fn parse(package: &str, character: &Map<String, Value>) -> Result<Self, String> {
        let controls = character.get("controls").and_then(Value::as_array).into_iter().flatten();
        let controls: Vec<_> = controls.filter_map(Control::parse).collect();
        match controls.iter().find(|control| control.longest_name() > NAME_BYTES) {
            Some(control) => Err(format!("face controls: `{}` is a name that Blender cuts", control.id)),
            None => Ok(Self { package: package.to_string(), controls }),
        }
    }

    /// The controls of submaterial `index` of the material at `material_path`. `None`: it has none.
    pub fn of_material(&self, material_path: &str, index: u32) -> Option<MaterialControls<'_>> {
        let key = material_key(material_path);
        let mut by_input = FxHashMap::default();
        for control in &self.controls {
            if control.targets.iter().any(|(path, submaterials)| *path == key && submaterials.contains(&u64::from(index))) {
                by_input.entry(&*control.input).or_insert(control);
            }
        }
        (!by_input.is_empty()).then_some(MaterialControls { all: self, by_input })
    }

    /// The name of the node group.
    pub(crate) fn group_name(&self) -> String {
        format!("{NODE_NAME} {}", self.package)
    }
}

impl MaterialControls<'_> {
    /// The control that gives the value of this parameter, by its name in the group.
    pub(crate) fn value(&self, input: &str) -> Option<&str> {
        self.by_input.get(input).filter(|control| control.socket_value().is_some()).map(|control| &*control.id)
    }

    /// The control that switches this texture slot, and its state.
    pub(crate) fn pattern(&self, slot: &str) -> Option<(&str, bool)> {
        let control = self.by_input.get(slot)?;
        if let ControlValue::Pattern(on) = control.value { Some((&control.id, on)) } else { None }
    }
}

impl Library {
    /// The index of the controls group of the character.
    pub(crate) fn controls_group(&mut self, ptrs: &mut PtrAlloc, face: &FaceControls) -> usize {
        let name = face.group_name();
        self.group(&name).unwrap_or_else(|| {
            let group = controls_group(ptrs, &name, &face.controls);
            // It has the state of the patterns, also when no material reads a value from it.
            self.used.insert(group.ptr());
            self.insert(group, None)
        })
    }
}

fn controls_group(ptrs: &mut PtrAlloc, name: &str, controls: &[Control]) -> NodeGroup {
    let values = || controls.iter().filter_map(|control| Some((&*control.id, control.socket_value()?)));
    let zero = |value| if let SocketValue::Color(_) = value { SocketValue::Color([0.0, 0.0, 0.0, 1.0]) } else { SocketValue::Float(0.0) };
    let mut group = NodeGroup::new(ptrs, name, &[], &values().map(|(id, value)| (id, zero(value))).collect::<Vec<_>>());
    let output = group.output_node(ptrs, [0.0; 2]);
    let mut builder = Builder { ptrs, tree: &mut group.tree };
    // A pattern has no node, but keeps its row.
    let rows = controls.iter().enumerate().filter(|(_, control)| control.socket_value().is_some()).map(|(row, _)| row);
    for (index, ((id, value), row)) in values().zip(rows).enumerate() {
        let node = builder.add(if let SocketValue::Color(_) = value { "ShaderNodeRGB" } else { "ShaderNodeValue" });
        builder.tree.set_output((node, 0), value);
        builder.tree.rename(node, id);
        let made = builder.tree.node_mut(node);
        made.label = id.to_string();
        made.location = [-450.0, row as f32 * -160.0];
        builder.link((node, 0), (output, index));
    }
    let patterns = controls.iter().filter_map(|control| match control.value {
        ControlValue::Pattern(on) => Some((format!("{PROP_PATTERN}{}", control.id), IdPropValue::Bool(on))),
        _ => None,
    });
    let signature = controls.iter().map(Control::signature).collect::<Vec<_>>().join("|");
    let properties = patterns.chain([(PROP_SIGNATURE.into(), IdPropValue::String(signature))]).collect();
    group.set_properties(ptrs, properties);
    group
}
