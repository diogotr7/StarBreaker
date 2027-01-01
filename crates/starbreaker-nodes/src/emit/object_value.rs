//! The values of the object in a graph (class `object_value`): [`object_value`].
//!
//! An object that is placed as an instance on points gives each value as an attribute of the points
//! ([`object_value_attribute`]). An Attribute node of the type Instancer reads it, also from a linked model.

use starbreaker_blend::node_tree::SocketRef;
use starbreaker_shadergraph::{GraphInput, Ref, ValueType};

use crate::builder::{Builder, Constant, Setting};

/// The name of the point attribute with the value `name` of the shader graph contract. A number is a
/// float attribute and a vector a vector attribute.
pub fn object_value_attribute(name: &str) -> String {
    format!("starbreaker_{name}")
}

/// The value, or the default of the graph when the points do not have it: the node then gives 0, and 0
/// for Alpha. It gives 1 for Alpha when they have it.
pub(crate) fn object_value(builder: &mut Builder, input: &GraphInput) -> SocketRef {
    let node = builder.labelled("ShaderNodeAttribute", &input.name);
    builder.set(node, "attribute_type", Setting::Text("INSTANCER"));
    builder.set(node, "attribute_name", Setting::Text(&object_value_attribute(&input.name)));
    let vector = input.value_type == Some(ValueType::Vector);
    let seen = builder.output(node, if vector { "Vector" } else { "Fac" });
    let is_there = builder.output(node, "Alpha");
    let default = match input.default {
        Some(Ref::Vector(value)) => Constant::Vector(value),
        Some(Ref::Float(value)) => Constant::Float(value),
        _ => unreachable!("the contract has a default for each value of the object"),
    };
    let absent = builder.number("SUBTRACT", &[1.0.into(), is_there.into()], "Not there");
    let add = if vector { Builder::vector_math } else { Builder::math };
    let value = add(builder, "MULTIPLY_ADD", 3, "Value or default");
    builder.link(absent, (value, 0));
    builder.set_input((value, 1), default);
    builder.link(seen, (value, 2));
    (value, 0)
}
