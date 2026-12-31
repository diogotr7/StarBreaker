//! The values of the object in a graph (class `object_value`): [`Body::object_value`].
//!
//! An object that is placed as an instance on points gives each value as an attribute of the points
//! ([`object_value_attribute`]). An Attribute node of the type Instancer reads it, also from a linked model.

use starbreaker_blend::node_tree::SocketRef;
use starbreaker_shadergraph::{GraphInput, Ref, ValueType};

use super::{number, Body};
use crate::builder::Constant;

/// The name of the point attribute with the value `name` of the shader graph contract. A number is a
/// float attribute and a vector a vector attribute.
pub fn object_value_attribute(name: &str) -> String {
    format!("starbreaker_{name}")
}

impl<'g> Body<'_, 'g> {
    /// The value, or the default of the graph when the points do not have it: the node then gives 0, and 0
    /// for Alpha. It gives 1 for Alpha when they have it.
    pub(super) fn object_value(&mut self, input: &'g GraphInput) -> SocketRef {
        let node = self.attribute_node(&input.name, "INSTANCER", &object_value_attribute(&input.name));
        let vector = input.value_type == Some(ValueType::Vector);
        let seen = self.builder.output(node, if vector { "Vector" } else { "Fac" });
        let is_there = self.builder.output(node, "Alpha");
        let default = match input.default {
            Some(Ref::Vector(value)) => Constant::Vector(value),
            Some(Ref::Float(value)) => Constant::Float(value),
            _ => unreachable!("the contract has a default for each value of the object"),
        };
        let absent = self.math("SUBTRACT", &[number(1.0), is_there.into()], "Not there");
        let value = if vector {
            self.vector_node("MULTIPLY_ADD", 3, "Value or default")
        } else {
            self.math_node("MULTIPLY_ADD", 3, "Value or default")
        };
        self.builder.link(absent, (value, 0));
        self.builder.set_input((value, 1), default);
        self.builder.link(seen, (value, 2));
        (value, 0)
    }
}
