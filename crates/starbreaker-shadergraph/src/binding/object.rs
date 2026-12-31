//! The values that a graph reads from the object, and the cover of another
//! material: the rules [`ObjectRule`] and [`CoverRule`] of a [`super::Table`].
//!
//! The game sets some inputs of a shader from the place where an object
//! stands (the ground colour of a planet, WOR-4758). No material has them. The
//! graph reads each as a named value of the object ([`ObjectValue`], the input
//! class `object_value` of the contract). An object without the value gets the
//! default of the rule.
//!
//! A cover is a second material that the shader puts on the surface (snow,
//! sand). Its textures are one element of the engine's texture arrays, and the
//! element depends on the place. The caller names the cover material, so the
//! element is fixed when the graph is made. With no cover the shader's own
//! switch turns that code off.

use std::collections::BTreeMap;

use serde::Deserialize;

use super::TextureSlot;

/// One value of the object: the leaves of the shader that it fills.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectRule {
    /// One leaf for a number, or the leaves of the three components of a
    /// vector. An integer leaf reads the number as a flag: 1 above 0.5, else 0.
    pub leaves: Vec<String>,
    /// The value for an object that does not have it: as many numbers as
    /// there are leaves.
    pub default: Vec<f64>,
    /// Where the default comes from.
    pub why: String,
}

/// The cover of a material (see the module text).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoverRule {
    /// The generation flag of a material that can have a cover.
    pub flag: String,
    /// Leaf name of a word of the engine to its bits for a material with a
    /// cover: they switch the cover on and select element 0 of the arrays.
    /// Without a cover each is 0.
    pub words: BTreeMap<String, u32>,
    /// Texture array of the shader to the slot of the cover material whose
    /// image is its element 0.
    pub textures: BTreeMap<String, TextureSlot>,
    /// What the words are in the engine.
    pub why: String,
}

/// One component of a value of the object, as the source of a leaf.
#[derive(Debug, Clone, PartialEq)]
pub struct ObjectValue {
    /// The name of the graph input.
    pub name: String,
    /// `None` for a number.
    pub component: Option<u8>,
    /// The default of the whole value ([`ObjectRule::default`]).
    pub default: Vec<f64>,
}

impl ObjectRule {
    pub(super) fn check(&self, name: &str) -> Result<(), String> {
        let fits = matches!(self.leaves.len(), 1 | 3) && self.default.len() == self.leaves.len();
        if !fits || self.default.iter().any(|v| !v.is_finite()) || self.why.trim().is_empty() {
            return Err(format!(
                "{name}: a value of the object has one or three leaves, a finite default for each, and says where the default comes from"
            ));
        }
        Ok(())
    }

    /// Each leaf with its source. `name` is the name of the value.
    pub(super) fn sources<'a>(&'a self, name: &'a str) -> impl Iterator<Item = (&'a String, ObjectValue)> {
        self.leaves.iter().enumerate().map(move |(i, leaf)| {
            let component = (self.leaves.len() > 1).then_some(i as u8);
            (leaf, ObjectValue { name: name.to_owned(), component, default: self.default.clone() })
        })
    }
}
