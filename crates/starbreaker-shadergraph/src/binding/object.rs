//! The values that a graph reads from the object, and the cover of another
//! material: the rules [`ObjectRule`] and [`CoverRule`] of a [`super::Table`].
//!
//! The game sets some inputs of a shader from the place where an object
//! stands (the ground colour of a planet, WOR-4758). No material has them. The
//! graph reads each as a named value of the object ([`ObjectValue`], the input
//! class `object_value` of the contract). An object without the value gets the
//! default of the rule.
//!
//! Some shaders pass such a value in an input whose name depends on the flags of
//! the material (`TEXCOORD5` or `TEXCOORD7`). A rule finds it by the texture
//! that the vertex shader reads it from ([`ObjectRule::vertex_texture`]).
//!
//! A value can also be some bits of a word of the instance that the shader uses
//! as a whole number ([`ObjectRule::field`]): the number of a plant, which is the
//! column of its tint (WOR-4780). It fills those bits only where the shader does
//! integer logic with them. The same bits as a plain float stay the input that
//! `instance_words` makes of them: the engine keeps two things in one byte.
//! With [`BitsAs::Unorm`] or [`BitsAs::Half`] the value is the float that the
//! shader makes of the bits, also where the vertex shader does it: the season
//! and the health of a plant (WOR-4833).
//!
//! A cover is a second material that the shader puts on the surface (snow,
//! sand). Its textures are one element of the engine's texture arrays, and the
//! element depends on the place. The caller names the cover material, so the
//! element is fixed when the graph is made. With no cover the shader's own
//! switch turns that code off.

use std::collections::BTreeMap;

use serde::Deserialize;

use super::TextureSlot;
use crate::variant::Unpack;
use crate::vertex::Component;

/// One value of the object: the leaves of the shader that it fills.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectRule {
    /// One leaf for a number, or the leaves of the three components of a
    /// vector. An integer leaf reads the number as a flag: 1 above 0.5, else 0.
    /// Empty with `vertex_texture`.
    #[serde(default)]
    pub leaves: Vec<String>,
    /// In place of `leaves`: the texture of the engine that the vertex shader
    /// reads the value from. The value is then the one pixel input with as many
    /// components as `default` that the vertex shader reads from this texture.
    /// Two such inputs give no source.
    #[serde(default)]
    pub vertex_texture: Option<String>,
    /// In place of `leaves`: bits of a word in `instance_words`. The value is
    /// what [`WordBits::read`] makes of them.
    #[serde(default)]
    pub field: Option<WordBits>,
    /// The value for an object that does not have it: one number, or three
    /// for a vector.
    pub default: Vec<f64>,
    /// Where the default comes from.
    pub why: String,
}

/// Bits `shift .. shift + width` of the word `word`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WordBits {
    pub word: String,
    pub shift: u32,
    pub width: u32,
    #[serde(default)]
    pub read: BitsAs,
}

/// How the shader reads the bits of a word: the value of the object replaces
/// only that use of them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BitsAs {
    /// Integer logic. The value is the whole number.
    #[default]
    Integer,
    /// 8 bits times 1/255. The value is the result, 0 to 1.
    Unorm,
    /// 16 bits as a half float. The value is that float.
    Half,
}

impl BitsAs {
    /// The unpack that the value replaces. `None`: integer logic.
    pub(super) fn unpack(self) -> Option<Unpack> {
        match self {
            Self::Integer => None,
            Self::Unorm => Some(Unpack::Unorm),
            Self::Half => Some(Unpack::Half),
        }
    }
}

/// The compiled shader for an object that a planet places: the game draws it
/// with other runtime flags, and that shader reads the words of the object
/// (WOR-4833). Only the G-buffer pass takes it, as an addition to the runtime
/// flags of the table. If the cache has no such shader for the flags of the
/// material, the nearest one is the shader without it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlacedBuild {
    pub runtime_flag: String,
    /// The generation flag of a material that needs no such shader: it is the
    /// same picture for all objects.
    pub not_flag: String,
    pub why: String,
}

/// The leaf that has the value of bits `shift .. shift + width` of `word`.
pub(super) fn field_leaf(word: &str, shift: u32, width: u32) -> String {
    format!("{word}[{shift}:{width}]")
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

impl CoverRule {
    /// True for a material with the flag of the rule in its `StringGenMask`.
    pub fn applies(&self, string_gen_mask: &str) -> bool {
        string_gen_mask.split('%').any(|token| token.eq_ignore_ascii_case(&self.flag))
    }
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
        let elsewhere = self.vertex_texture.is_some() || self.field.is_some();
        let leaves = if elsewhere { 0 } else { self.default.len() };
        let bits = self.field.as_ref().is_none_or(|f| {
            let width = match f.read {
                // A whole number of up to 24 bits is exact as a float.
                BitsAs::Integer => (1..=24).contains(&f.width),
                BitsAs::Unorm => f.width == 8,
                BitsAs::Half => f.width == 16,
            };
            self.vertex_texture.is_none() && width && f.shift + f.width <= 32 && self.default.len() == 1
        });
        let fits = matches!(self.default.len(), 1 | 3) && self.leaves.len() == leaves && bits;
        if !fits || self.default.iter().any(|v| !v.is_finite()) || self.why.trim().is_empty() {
            return Err(format!(
                "{name}: a value of the object has one or three leaves, a vertex texture or up to 24 bits of a word, one or three finite defaults to match, and says where the default comes from"
            ));
        }
        Ok(())
    }

    /// Each leaf with its source. `name` is the name of the value, `inputs`
    /// the pixel inputs that the vertex stage found.
    pub(super) fn sources(&self, name: &str, inputs: &BTreeMap<String, Component>) -> Vec<(String, ObjectValue)> {
        let leaves = match (&self.vertex_texture, &self.field) {
            (Some(texture), _) => self.input_read_from(texture, inputs),
            (None, Some(f)) => vec![field_leaf(&f.word, f.shift, f.width)],
            (None, None) => self.leaves.clone(),
        };
        let source = |(i, leaf)| {
            let component = (self.default.len() > 1).then_some(i as u8);
            (leaf, ObjectValue { name: name.to_owned(), component, default: self.default.clone() })
        };
        leaves.into_iter().enumerate().map(source).collect()
    }

    /// The leaves of the one input of this rule's size that the vertex shader
    /// reads from `texture`.
    fn input_read_from(&self, texture: &str, inputs: &BTreeMap<String, Component>) -> Vec<String> {
        // `x`, `y`, `z` and `w` are in the order of the map.
        let mut found: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for (leaf, component) in inputs {
            if matches!(component, Component::VertexTexture(read) if read.iter().any(|image| image == texture)) {
                let input = [".x", ".y", ".z", ".w"].iter().find_map(|c| leaf.strip_suffix(c)).unwrap_or(leaf);
                found.entry(input).or_default().push(leaf.clone());
            }
        }
        let mut fits = found.into_values().filter(|leaves| leaves.len() == self.default.len());
        match (fits.next(), fits.next()) {
            (Some(leaves), None) => leaves,
            _ => Vec::new(),
        }
    }
}
