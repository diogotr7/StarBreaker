//! Each operation of the tidy graph gets a region.
//!
//! [`assign`] gives each node a [`Place`]: the top level, or a part. A part
//! becomes one region of the contract file. The read of a material texture is
//! always at the top level, because a shared node group cannot hold the image
//! of one material.
//!
//! A part is a class and a depth:
//!
//! - The class ([`Class`]) says what the node is for: one surface value
//!   (`Base Color`, `Normal`, ...), one material layer, the blend of layers,
//!   texture coordinates, or the inputs that more than one of them reads.
//! - The depth is the number of material texture reads before the node. One
//!   parallax step reads the height map and then computes the next
//!   coordinates, so each step has its own depth and is its own part.
//!
//! Along each edge of the graph the class and the depth can only go up
//! (`Inputs`, then `Coordinates`, then a layer, then `Blend`, then a surface
//! value). So the parts and the top-level reads never make a loop.

use std::collections::HashMap;

use super::Bindings;
use super::ir::{Roots, TOp, TRef, Tidy};
use crate::{InputClass, OpKind};

/// What a node is for. The order is the order along the edges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Class {
    /// More than one surface value reads it, and no material texture is before it.
    Inputs,
    /// Only texture coordinates read it: of more than one texture, or of the texture with this index.
    Coordinates(Option<u32>),
    /// One material layer (index into [`Parts::layers`]).
    Layer(u32),
    /// More than one layer.
    Blend,
    /// One surface value (index into the roots).
    Output(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// A graph input: it is an operand, not an operation.
    Input,
    /// The read of a material texture.
    Top,
    /// Index into [`Parts::parts`].
    Part(u32),
}

#[derive(Debug, Default)]
pub struct Parts {
    /// The place of each node of the graph.
    pub place: Vec<Place>,
    /// Class and depth of each part.
    pub parts: Vec<(Class, u32)>,
    pub layers: Vec<String>,
    /// Names of the material textures that are read, for `Class::Coordinates`.
    pub textures: Vec<String>,
}

/// The node operands of a node.
fn operands(t: &Tidy, n: u32) -> impl Iterator<Item = u32> + '_ {
    t.node(n).args.iter().filter_map(|r| if let TRef::N(a, _) = r { Some(*a) } else { None })
}

fn index_of(list: &mut Vec<String>, name: &str) -> u32 {
    let at = list.iter().position(|x| x == name).unwrap_or_else(|| {
        list.push(name.to_owned());
        list.len() - 1
    });
    at as u32
}

/// The place of each node. Every node of `t` must be live.
pub fn assign(t: &Tidy, roots: &Roots, b: &Bindings) -> Parts {
    let count = t.nodes.len();
    let class_of: HashMap<&str, InputClass> = b.inputs.iter().map(|i| (i.name.as_str(), i.class)).collect();
    let layer_of: HashMap<&str, &str> =
        b.textures.values().filter_map(|x| Some((x.input.as_str(), x.layer.as_deref()?))).collect();
    let mut out = Parts::default();
    // Forward: the layers before each node, and its depth. Sets are bit masks.
    // Above 64 names two of them share a bit: the parts are then coarser, not wrong.
    let (mut top, mut layers, mut depth) = (vec![false; count], vec![0u64; count], vec![0u32; count]);
    let mut texture = vec![0u64; count];
    for n in 0..count as u32 {
        for a in operands(t, n) {
            layers[n as usize] |= layers[a as usize];
            depth[n as usize] = depth[n as usize].max(depth[a as usize] + top[a as usize] as u32);
        }
        if let TOp::Sample(name) = &t.node(n).op {
            if class_of.get(name.as_str()) == Some(&InputClass::Texture) {
                top[n as usize] = true;
                texture[n as usize] = 1 << (index_of(&mut out.textures, name) % 64);
                if let Some(layer) = layer_of.get(name.as_str()) {
                    layers[n as usize] |= 1 << (index_of(&mut out.layers, layer) % 64);
                }
            }
        }
    }
    // Backward: the surface values after each node (`reach`), those with no
    // material texture read on the way (`direct`), and the textures whose
    // coordinates it makes (`feeds`).
    let (mut reach, mut direct, mut feeds) = (vec![0u32; count], vec![0u32; count], vec![0u64; count]);
    for (i, &(_, r, _)) in roots.iter().enumerate() {
        if let TRef::N(n, _) = r {
            reach[n as usize] |= 1 << i;
            direct[n as usize] |= 1 << i;
        }
    }
    for n in (0..count as u32).rev() {
        let (r, d, f) = (reach[n as usize], direct[n as usize], feeds[n as usize]);
        for a in operands(t, n) {
            reach[a as usize] |= r;
            if top[n as usize] {
                feeds[a as usize] |= texture[n as usize];
            } else {
                direct[a as usize] |= d;
                feeds[a as usize] |= f;
            }
        }
    }
    let mut index: HashMap<(Class, u32), u32> = HashMap::new();
    for n in 0..count {
        let node = t.node(n as u32);
        // A component stays with its vector.
        let with_source = match (&node.op, node.args.first()) {
            (TOp::Math(OpKind::Separate), Some(&TRef::N(a, _))) => Some(out.place[a as usize]).filter(|p| matches!(p, Place::Part(_))),
            _ => None,
        };
        let place = match (&node.op, with_source) {
            (TOp::Input { .. }, _) => Place::Input,
            _ if top[n] => Place::Top,
            (_, Some(place)) => place,
            _ => {
                let one = |mask: u64| (mask.count_ones() == 1).then(|| mask.trailing_zeros());
                let class = if reach[n].count_ones() == 1 {
                    Class::Output(reach[n].trailing_zeros())
                } else if layers[n] == 0 && direct[n] == 0 {
                    Class::Coordinates(one(feeds[n]))
                } else if layers[n] == 0 {
                    Class::Inputs
                } else {
                    one(layers[n]).map_or(Class::Blend, Class::Layer)
                };
                let next = out.parts.len() as u32;
                Place::Part(*index.entry((class, depth[n])).or_insert_with(|| {
                    out.parts.push((class, depth[n]));
                    next
                }))
            }
        };
        out.place.push(place);
    }
    out
}

/// The display name of a surface value's region.
fn output_name(surface: &str) -> &'static str {
    match surface {
        "albedo" => "Base Color",
        "normal" => "Normal",
        "smoothness" => "Smoothness",
        "reflectance" => "Reflectance",
        "emission" => "Emission",
        "alpha" => "Alpha",
        "cloth" => "Cloth",
        "specular_weight" => "Specular Weight",
        "transmission" => "Transmission",
        "refraction" => "Refraction",
        "transmittance" => "Transmittance",
        "translucency" => "Translucency",
        "grass" => "Grass",
        "coat" => "Coat",
        "hair_tangent" => "HairTangent",
        "hair_exponent" => "HairExponent",
        "hair_colour" => "HairColour",
        "hair_tangent_secondary" => "HairTangentSecondary",
        "hair_exponent_secondary" => "HairExponentSecondary",
        "hair_colour_secondary" => "HairColourSecondary",
        _ => "Alpha Test",
    }
}

impl Parts {
    /// The name of a class, without the number of the part.
    pub fn class_name(&self, class: Class, roots: &Roots) -> String {
        match class {
            Class::Inputs => "Inputs".to_owned(),
            Class::Coordinates(None) => "Coordinates".to_owned(),
            Class::Coordinates(Some(i)) => format!("Coordinates {}", self.textures[i as usize]),
            Class::Layer(i) => format!("Layer {}", self.layers[i as usize]),
            Class::Blend => "Blend".to_owned(),
            Class::Output(i) => output_name(roots[i as usize].0).to_owned(),
        }
    }

    /// The name of each part: the class name, and a number from the second
    /// part of the class on (in the order of the depth).
    pub fn names(&self, roots: &Roots) -> Vec<String> {
        self.parts
            .iter()
            .map(|&(class, depth)| {
                let before = self.parts.iter().filter(|&&(c, d)| c == class && d < depth).count();
                let name = self.class_name(class, roots);
                if before == 0 { name } else { format!("{name} {}", before + 1) }
            })
            .collect()
    }
}
