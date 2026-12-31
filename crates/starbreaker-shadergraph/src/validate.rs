//! Reader and validator of the shader graph contract.
//!
//! [`parse_graph`] / [`parse_graph_value`] read a file: the version first,
//! then the shape (serde), then [`validate`]. [`validate`] checks the rules
//! between the parts and is also what a writer runs before it writes.
//! A refusal is a [`ContractError`] with an [`ErrorCode`]; the codes are part of the contract.

use std::collections::{HashMap, HashSet};
use std::fmt;

use serde_json::Value;

use crate::contract::{
    CONTRACT_VERSION, GraphInput, InputClass, LightingType, Op, OpKind, OpOutputs, Ref, Region, ShaderGraph,
    Signature, Socket, ValueType,
};

/// Why a file is refused. `as_str` is the name in the contract document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    UnknownVersion,
    Malformed,
    DuplicateName,
    UnknownReference,
    TypeMismatch,
    BadArity,
    MaterialDataInRegion,
}

impl ErrorCode {
    pub const ALL: &'static [ErrorCode] = &[
        Self::UnknownVersion,
        Self::Malformed,
        Self::DuplicateName,
        Self::UnknownReference,
        Self::TypeMismatch,
        Self::BadArity,
        Self::MaterialDataInRegion,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::UnknownVersion => "unknown_version",
            Self::Malformed => "malformed",
            Self::DuplicateName => "duplicate_name",
            Self::UnknownReference => "unknown_reference",
            Self::TypeMismatch => "type_mismatch",
            Self::BadArity => "bad_arity",
            Self::MaterialDataInRegion => "material_data_in_region",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractError {
    pub code: ErrorCode,
    pub message: String,
}

impl fmt::Display for ContractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "shader graph refused ({}): {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for ContractError {}

type Check<T = ()> = Result<T, ContractError>;
use ErrorCode::{
    BadArity, DuplicateName, Malformed, MaterialDataInRegion, TypeMismatch, UnknownReference,
    UnknownVersion,
};

fn refuse<T>(code: ErrorCode, message: impl Into<String>) -> Check<T> {
    Err(ContractError { code, message: message.into() })
}

/// Read and validate the text of one graph file.
pub fn parse_graph(text: &str) -> Check<ShaderGraph> {
    match serde_json::from_str(text) {
        Ok(value) => parse_graph_value(value),
        Err(e) => refuse(Malformed, e.to_string()),
    }
}

/// Read and validate one graph file that is already JSON.
pub fn parse_graph_value(value: Value) -> Check<ShaderGraph> {
    // The version comes first: a file of another version has another shape.
    let Some(version) = value.get("contract_version").and_then(Value::as_u64) else {
        return refuse(Malformed, "contract_version is not a non-negative integer");
    };
    if version != u64::from(CONTRACT_VERSION) {
        let message = format!("contract version {version}, this build reads {CONTRACT_VERSION}");
        return refuse(UnknownVersion, message);
    }
    let graph: ShaderGraph = match serde_json::from_value(value.clone()) {
        Ok(graph) => graph,
        Err(e) => return refuse(Malformed, e.to_string()),
    };
    // serde also reads forms that the contract does not have (a list for an object,
    // an object for an enum word). Such a file does not write back to itself.
    let written = match serde_json::to_value(&graph) {
        Ok(written) => written,
        Err(e) => return refuse(Malformed, e.to_string()),
    };
    if !same_document(&value, &written) {
        return refuse(Malformed, "a value does not have the form of the contract");
    }
    validate(&graph)?;
    Ok(graph)
}

/// `read` and `written` are the same document. A field that is `null` is absent,
/// and `1` and `1.0` are the same number.
fn same_document(read: &Value, written: &Value) -> bool {
    match (read, written) {
        (Value::Object(a), Value::Object(b)) => {
            a.iter().filter(|(_, v)| !v.is_null()).count() == b.len()
                && b.iter().all(|(key, v)| a.get(key).is_some_and(|u| same_document(u, v)))
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(u, v)| same_document(u, v))
        }
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (a, b) => a == b,
    }
}

/// Check the rules that the types do not hold.
pub fn validate(graph: &ShaderGraph) -> Check {
    if graph.contract_version != CONTRACT_VERSION {
        return refuse(UnknownVersion, format!("contract version {}", graph.contract_version));
    }
    // First the shape of the whole file, then the rules between its parts, in the
    // document's order. The order decides the code of a file with more than one defect.
    check_shape(graph)?;
    unique("input", graph.inputs.iter().map(|i| i.name.as_str()))?;
    let mut inputs = HashMap::new();
    for input in &graph.inputs {
        let fixed = input.attribute.map(|a| a.value_type()).or(input.part.map(|p| p.value_type()));
        if fixed.is_some() && fixed != input.value_type {
            let message = format!("input '{}': its type is fixed by the contract", input.name);
            return refuse(TypeMismatch, message);
        }
        inputs.insert(input.name.as_str(), input);
    }
    unique("region", graph.regions.iter().map(|r| r.name.as_str()))?;
    let mut regions: HashMap<&str, &Region> = HashMap::new();
    for region in &graph.regions {
        let place = format!("region '{}'", region.name);
        unique("region input", region.inputs.iter().map(|s| s.name.as_str()))?;
        unique("region output", region.outputs.iter().map(|o| o.name.as_str()))?;
        let mut body = Body {
            place: &place,
            inputs: &inputs,
            regions: &regions,
            sockets: Some(&region.inputs),
            ops: HashMap::new(),
        };
        body.check_ops(&region.ops)?;
        for output in &region.outputs {
            body.expect(output.value_type, &output.value, &output.name)?;
        }
        regions.insert(region.name.as_str(), region);
    }
    let ops = HashMap::new();
    let mut body = Body { place: "graph", inputs: &inputs, regions: &regions, sockets: None, ops };
    body.check_ops(&graph.ops)?;
    for (name, value_type, value) in graph.outputs.values() {
        if let Some(value) = value {
            body.expect(value_type, value, name)?;
        }
    }
    // The reads of the picture behind are a part of the lit forward pass only.
    if graph.outputs.refraction.is_some() && graph.outputs.lighting_type != LightingType::Glass {
        return refuse(Malformed, "outputs: `refraction` is for lighting type `glass` only");
    }
    Ok(())
}

/// The shape rules that serde does not hold: no empty name, the fields of each
/// input class, `texture` and `region` on the right operations, no empty output list,
/// no constant that is not finite.
fn check_shape(graph: &ShaderGraph) -> Check {
    named("source.spirv_hash", &graph.source.spirv_hash)?;
    named("source.translator_version", &graph.source.translator_version)?;
    named("family", &graph.family)?;
    named("variant_key", &graph.variant_key)?;
    for input in &graph.inputs {
        named("input name", &input.name)?;
        check_input_fields(input)?;
    }
    for region in &graph.regions {
        named("region name", &region.name)?;
        for socket in &region.inputs {
            named("region input name", &socket.name)?;
        }
        for output in &region.outputs {
            named("region output name", &output.name)?;
        }
        if region.outputs.is_empty() {
            return refuse(Malformed, format!("region '{}' has no output", region.name));
        }
    }
    for op in graph.regions.iter().flat_map(|r| &r.ops).chain(&graph.ops) {
        named("op id", &op.id)?;
        let has = (op.texture.is_some(), op.region.is_some());
        if has != (op.op.is_sample(), op.op == OpKind::Call) {
            let rule = "`texture` is for sample and sample_level only and `region` is for call only";
            return refuse(Malformed, format!("op '{}': {rule}", op.id));
        }
    }
    if graph.outputs.values().iter().all(|(_, _, value)| value.is_none()) {
        return refuse(Malformed, "outputs has no surface value");
    }
    // A reader cannot get such a number from JSON, but a writer can make one. serde
    // writes it as `null`, and a `null` field is an absent field: the value is lost.
    let region_refs = graph.regions.iter().flat_map(|r| r.outputs.iter().map(|o| &o.value));
    let op_refs = graph.regions.iter().flat_map(|r| &r.ops).chain(&graph.ops).flat_map(|o| &o.args);
    let surface_refs = graph.outputs.values().into_iter().filter_map(|(_, _, value)| value);
    for value in region_refs.chain(op_refs).chain(surface_refs) {
        let finite = match value {
            Ref::Float(x) => x.is_finite(),
            Ref::Vector(v) => v.iter().all(|x| x.is_finite()),
            _ => true,
        };
        if !finite {
            return refuse(Malformed, "a constant is not a finite number");
        }
    }
    Ok(())
}

fn named(what: &str, text: &str) -> Check {
    if text.is_empty() {
        return refuse(Malformed, format!("{what} is empty"));
    }
    Ok(())
}

fn unique<'a>(what: &str, names: impl Iterator<Item = &'a str>) -> Check {
    let mut seen = HashSet::new();
    for name in names {
        if !seen.insert(name) {
            return refuse(DuplicateName, format!("{what} '{name}' is defined two times"));
        }
    }
    Ok(())
}

/// The fields that each class has.
fn check_input_fields(input: &GraphInput) -> Check {
    let has = (
        input.value_type.is_some(),
        input.encoding.is_some(),
        input.attribute.is_some(),
        input.entry.is_some(),
        input.part.is_some(),
        input.default.is_some(),
    );
    let want = match input.class {
        InputClass::Parameter | InputClass::PackedField | InputClass::View => {
            (true, false, false, false, false, false)
        }
        InputClass::PaletteEntry => (true, false, false, true, true, false),
        InputClass::Texture | InputClass::EngineTexture => (false, true, false, false, false, false),
        InputClass::MeshAttribute => (true, false, true, false, false, false),
        InputClass::ObjectValue => (true, false, false, false, false, true),
    };
    if has != want {
        return refuse(Malformed, format!("input '{}': wrong fields for its class", input.name));
    }
    let constant = match (&input.default, input.value_type) {
        (None, _) => true,
        (Some(Ref::Float(x)), Some(ValueType::Float)) => x.is_finite(),
        (Some(Ref::Vector(v)), Some(ValueType::Vector)) => v.iter().all(|x| x.is_finite()),
        _ => false,
    };
    if !constant {
        return refuse(Malformed, format!("input '{}': its default is not a finite constant of its type", input.name));
    }
    Ok(())
}

/// What a reference to an operation can select.
enum Results<'a> {
    Fixed(OpOutputs),
    Region(&'a Region),
}

/// One list of operations (a region, or the top level) while it is checked.
struct Body<'a> {
    place: &'a str,
    inputs: &'a HashMap<&'a str, &'a GraphInput>,
    /// The regions before this body. A region can call only these, so there is no recursion.
    regions: &'a HashMap<&'a str, &'a Region>,
    sockets: Option<&'a [Socket]>,
    /// The operations before the one that is checked. A reference can name only these.
    ops: HashMap<&'a str, Results<'a>>,
}

impl<'a> Body<'a> {
    fn fail<T>(&self, code: ErrorCode, user: &str, message: impl fmt::Display) -> Check<T> {
        refuse(code, format!("{} '{user}': {message}", self.place))
    }

    fn check_ops(&mut self, ops: &'a [Op]) -> Check {
        for op in ops {
            let results = self.check_op(op)?;
            if self.ops.insert(&op.id, results).is_some() {
                return self.fail(DuplicateName, &op.id, "this id is used two times");
            }
        }
        Ok(())
    }

    fn check_op(&self, op: &'a Op) -> Check<Results<'a>> {
        let id = op.id.as_str();
        if let Some(name) = &op.texture {
            let Some(input) = self.inputs.get(name.as_str()) else {
                return self.fail(UnknownReference, id, format!("no input '{name}'"));
            };
            if self.sockets.is_some() && input.class.is_material_data() {
                let message = format!("a region cannot read '{name}'");
                return self.fail(MaterialDataInRegion, id, message);
            }
            if !input.class.is_texture() {
                return self.fail(TypeMismatch, id, format!("input '{name}' is not a texture"));
            }
        }
        let region = match &op.region {
            None => None,
            Some(name) => match self.regions.get(name.as_str()) {
                Some(region) => Some(*region),
                None => {
                    return self.fail(UnknownReference, id, format!("no earlier region '{name}'"));
                }
            },
        };
        let (wanted, results): (Vec<ValueType>, _) = match (op.op.signature(), region) {
            (Signature::Fixed(args, outputs), _) => (args.to_vec(), Results::Fixed(outputs)),
            (Signature::Call, Some(region)) => {
                (region.inputs.iter().map(|s| s.value_type).collect(), Results::Region(region))
            }
            (Signature::Call, None) => unreachable!("check_shape: a call has a region"),
        };
        if wanted.len() != op.args.len() {
            let message = format!("{} operands, not {}", wanted.len(), op.args.len());
            return self.fail(BadArity, id, message);
        }
        for (want, arg) in wanted.iter().zip(&op.args) {
            self.expect(*want, arg, id)?;
        }
        Ok(results)
    }

    /// A float can go where a vector is wanted (all three components). Not the reverse.
    fn expect(&self, want: ValueType, value: &Ref, user: &str) -> Check {
        let got = self.type_of(value, user)?;
        if want == ValueType::Float && got == ValueType::Vector {
            return self.fail(TypeMismatch, user, "a vector where a float is wanted");
        }
        Ok(())
    }

    fn type_of(&self, value: &Ref, user: &str) -> Check<ValueType> {
        match value {
            Ref::Float(_) => Ok(ValueType::Float),
            Ref::Vector(_) => Ok(ValueType::Vector),
            Ref::Input { input } => {
                let Some(found) = self.inputs.get(input.as_str()) else {
                    return self.fail(UnknownReference, user, format!("no input '{input}'"));
                };
                if self.sockets.is_some() && found.class.is_material_data() {
                    let message = format!("a region cannot read '{input}'");
                    return self.fail(MaterialDataInRegion, user, message);
                }
                match found.value_type {
                    Some(value_type) => Ok(value_type),
                    None => {
                        self.fail(TypeMismatch, user, format!("texture '{input}' is not a value"))
                    }
                }
            }
            Ref::Socket { socket } => {
                let found = self.sockets.and_then(|s| s.iter().find(|s| s.name == *socket));
                match found {
                    Some(found) => Ok(found.value_type),
                    None => {
                        self.fail(UnknownReference, user, format!("no region input '{socket}'"))
                    }
                }
            }
            Ref::Op { op, output } => {
                let Some(results) = self.ops.get(op.as_str()) else {
                    return self.fail(UnknownReference, user, format!("no earlier op '{op}'"));
                };
                let found = match (results, output) {
                    (Results::Fixed(OpOutputs::One(value_type)), None) => Some(*value_type),
                    (Results::Fixed(OpOutputs::Named(list)), Some(name)) => {
                        list.iter().find(|(n, _)| n == name).map(|(_, t)| *t)
                    }
                    (Results::Region(region), Some(name)) => {
                        region.outputs.iter().find(|o| o.name == *name).map(|o| o.value_type)
                    }
                    _ => None,
                };
                match found {
                    Some(value_type) => Ok(value_type),
                    None => {
                        let message = format!("op '{op}' has no output {output:?}");
                        self.fail(UnknownReference, user, message)
                    }
                }
            }
        }
    }
}
