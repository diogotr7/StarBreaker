//! The material of a fog volume: [`fog_tree`], the port of `_fog_material` in the add-on's
//! `importer/fog_volumes.py`. The add-on's `fog_volume_utils.py` has the engine's rule for the
//! density.
//!
//! In the Game match lighting mode the fog also has the light of the environment probes
//! ([`crate::probe`]).

use starbreaker_blend::node_tree::{NodeTree, SocketRef, SocketValue, NODE_DO_OUTPUT};
use starbreaker_blend::PtrAlloc;

use crate::builder::{Builder, Constant, Setting};
use crate::layout::arrange;
use crate::probe::{fog_ambient, tint, AmbientLight, FogProbe};

/// The shape of a fog volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FogShape {
    Box,
    Ellipsoid,
}

/// What the engine reads for the density of a fog volume.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FogMedium {
    pub density: f64,
    pub offset: f64,
    /// `None`: a hard edge.
    pub inv_soft_edge: Option<f64>,
    pub noise_offset: f64,
}

/// A Principled Volume of `color`. The density is
/// `noise_offset * density * max(soft edge - offset, 0)`. With `probes` (Game match) it also sends
/// out their light, which the lights in `ambient` scale.
pub fn fog_tree(
    ptrs: &mut PtrAlloc, shape: FogShape, color: [f64; 3], medium: &FogMedium, probes: &[FogProbe], ambient: &[AmbientLight],
) -> NodeTree {
    let mut tree = NodeTree::default();
    let mut fog = Fog(Builder { ptrs, tree: &mut tree });
    let volume = fog.0.add("ShaderNodeVolumePrincipled");
    let [r, g, b] = color.map(|value| value as f32);
    let color_input = fog.0.input(volume, "Color");
    fog.0.tree.set_input(color_input, SocketValue::Color([r, g, b, 1.0])).expect("the colour of a volume");
    let density = fog.0.input(volume, "Density");
    let scale = medium.noise_offset * medium.density;
    let value = match medium.inv_soft_edge {
        None => Operand::Number((scale * (1.0 - medium.offset)).max(0.0)),
        Some(inv_soft_edge) => {
            let soft = fog.soft_edge(shape, inv_soft_edge);
            let above = fog.math("SUBTRACT", soft, medium.offset);
            let above = fog.math("MAXIMUM", above, 0.0);
            fog.math("MULTIPLY", above, scale).into()
        }
    };
    fog.feed(density, value);
    if let Some(light) = fog_ambient(fog.builder(), probes, ambient) {
        let light = tint(fog.builder(), light, color);
        let [emission, strength] = ["Emission Color", "Emission Strength"].map(|name| fog.0.input(volume, name));
        fog.0.link(light, emission);
        fog.feed(strength, value);
    }
    let output = fog.0.add("ShaderNodeOutputMaterial");
    fog.0.tree.node_mut(output).flag |= NODE_DO_OUTPUT;
    let (from, to) = (fog.0.output(volume, "Volume"), fog.0.input(output, "Volume"));
    fog.0.link(from, to);
    arrange(&mut tree);
    tree
}

#[derive(Clone, Copy)]
enum Operand {
    Socket(SocketRef),
    Number(f64),
}

impl From<SocketRef> for Operand {
    fn from(socket: SocketRef) -> Self {
        Self::Socket(socket)
    }
}

impl From<f64> for Operand {
    fn from(number: f64) -> Self {
        Self::Number(number)
    }
}

/// Adds the nodes in the add-on's order: the number in the name of a node comes from it.
struct Fog<'a>(Builder<'a>);

impl Fog<'_> {
    fn builder(&mut self) -> Builder<'_> {
        Builder { ptrs: self.0.ptrs, tree: self.0.tree }
    }

    fn feed(&mut self, to: SocketRef, operand: Operand) {
        match operand {
            Operand::Socket(from) => self.0.link(from, to),
            Operand::Number(value) => self.0.set_input(to, Constant::Float(value)),
        }
    }

    fn math_node(&mut self, operation: &str, a: impl Into<Operand>, b: impl Into<Operand>) -> usize {
        let node = self.0.add("ShaderNodeMath");
        self.0.set(node, "operation", Setting::Text(operation));
        self.0.use_sockets(node, &[0, 1], &[0]);
        for (index, operand) in [a.into(), b.into()].into_iter().enumerate() {
            self.feed((node, index), operand);
        }
        node
    }

    fn math(&mut self, operation: &str, a: impl Into<Operand>, b: impl Into<Operand>) -> SocketRef {
        (self.math_node(operation, a, b), 0)
    }

    fn clamped(&mut self, operation: &str, a: impl Into<Operand>, b: impl Into<Operand>) -> SocketRef {
        let node = self.math_node(operation, a, b);
        self.0.set(node, "use_clamp", Setting::Bool(true));
        (node, 0)
    }

    /// `smoothstep(clamp(clamp(1 - |q|^2) * inv))` on the Object coordinate.
    fn soft_edge(&mut self, shape: FogShape, inv_soft_edge: f64) -> SocketRef {
        let coordinate = self.0.add("ShaderNodeTexCoord");
        let object = self.0.output(coordinate, "Object");
        let xyz = self.0.add("ShaderNodeSeparateXYZ");
        self.0.link(object, (xyz, 0));
        let [x2, y2, z2] = [0, 1, 2].map(|axis| self.math("MULTIPLY", (xyz, axis), (xyz, axis)));
        let terms = match shape {
            FogShape::Ellipsoid => [x2, y2, z2],
            FogShape::Box => [(x2, y2, z2), (y2, z2, x2), (z2, x2, y2)].map(|(a2, b2, c2)| {
                // a^2 * (1 - b^2/2 - c^2/2 + b^2 * c^2/3)
                let sum = self.math("ADD", b2, c2);
                let half_sum = self.math("MULTIPLY", sum, 0.5);
                let product = self.math("MULTIPLY", b2, c2);
                let third = self.math("MULTIPLY", product, 1.0 / 3.0);
                let rest = self.math("SUBTRACT", 1.0, half_sum);
                let factor = self.math("ADD", rest, third);
                self.math("MULTIPLY", a2, factor)
            }),
        };
        let sum = self.math("ADD", terms[0], terms[1]);
        let q2 = self.math("ADD", sum, terms[2]);
        let edge = self.clamped("SUBTRACT", 1.0, q2);
        let t = self.clamped("MULTIPLY", edge, inv_soft_edge);
        let smooth = self.0.add("ShaderNodeMapRange");
        self.0.set(smooth, "interpolation_type", Setting::Text("SMOOTHSTEP"));
        let value = self.0.input(smooth, "Value");
        self.0.link(t, value);
        self.0.output(smooth, "Result")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(shape: FogShape, inv_soft_edge: Option<f64>) -> NodeTree {
        let medium = FogMedium { density: 0.1, offset: 0.25, inv_soft_edge, noise_offset: 0.5 };
        fog_tree(&mut PtrAlloc::new(0x1000), shape, [0.25, 0.5, 1.0], &medium, &[], &[])
    }

    /// The value of an output of the tree at a point, by the operations of the nodes.
    fn value(tree: &NodeTree, (node, output): SocketRef, point: [f64; 3]) -> f64 {
        let shown = tree.node_ref(node);
        if shown.idname() == "ShaderNodeSeparateXYZ" {
            return point[output];
        }
        let inputs: Vec<f64> = shown
            .inputs()
            .enumerate()
            .map(|(index, socket)| match (tree.links().find(|(_, to)| *to == (node, index)), socket.value) {
                (Some((from, _)), _) => value(tree, from, point),
                (None, SocketValue::Float(value)) => value.into(),
                _ => 0.0,
            })
            .collect();
        let result = match (shown.idname(), shown.custom1) {
            ("ShaderNodeMapRange", _) => inputs[0] * inputs[0] * (3.0 - 2.0 * inputs[0]),
            ("ShaderNodeMath", 0) => inputs[0] + inputs[1],
            ("ShaderNodeMath", 1) => inputs[0] - inputs[1],
            ("ShaderNodeMath", 2) => inputs[0] * inputs[1],
            ("ShaderNodeMath", 13) => inputs[0].max(inputs[1]),
            other => panic!("{other:?}"),
        };
        if shown.custom2 == 0 || shown.idname() != "ShaderNodeMath" { result } else { result.clamp(0.0, 1.0) }
    }

    fn density(tree: &NodeTree, point: [f64; 3]) -> f64 {
        let to = tree.input(0, "Density").unwrap();
        let (from, _) = tree.links().find(|(_, end)| *end == to).expect("the density is linked");
        value(tree, from, point)
    }

    /// `density` of the engine, as `soft_edge_weight` in `fog_volume_utils.py` gives it.
    fn engine(shape: FogShape, point: [f64; 3], inv_soft_edge: f64) -> f64 {
        let [x2, y2, z2] = point.map(|v| v * v);
        let q2 = match shape {
            FogShape::Ellipsoid => x2 + y2 + z2,
            FogShape::Box => {
                let term = |a: f64, b: f64, c: f64| a * (1.0 - b / 2.0 - c / 2.0 + b * c / 3.0);
                term(x2, y2, z2) + term(y2, z2, x2) + term(z2, x2, y2)
            }
        };
        let t = ((1.0 - q2).clamp(0.0, 1.0) * inv_soft_edge).clamp(0.0, 1.0);
        0.5 * 0.1 * (t * t * (3.0 - 2.0 * t) - 0.25).max(0.0)
    }

    #[test]
    fn the_nodes_give_the_density_of_the_engine() {
        for shape in [FogShape::Box, FogShape::Ellipsoid] {
            let tree = tree(shape, Some(1.6));
            for point in [[0.0; 3], [0.3, -0.5, 0.2], [0.7, 0.1, -0.4], [0.9, 0.9, 0.9]] {
                let (made, wanted) = (density(&tree, point), engine(shape, point, 1.6));
                assert!((made - wanted).abs() < 1e-6, "{shape:?} {point:?}: {made} is not {wanted}");
            }
            assert!(density(&tree, [0.0; 3]) > 0.0);
        }
    }

    #[test]
    fn a_hard_edge_is_one_number() {
        let tree = tree(FogShape::Box, None);
        assert_eq!(tree.nodes().iter().map(|node| node.name()).collect::<Vec<_>>(), ["Principled Volume", "Material Output"]);
        let inputs: Vec<_> = tree.node_ref(0).inputs().map(|socket| (&*socket.name, socket.value)).collect();
        assert_eq!(inputs[0], ("Color", SocketValue::Color([0.25, 0.5, 1.0, 1.0])));
        assert_eq!(inputs[2], ("Density", SocketValue::Float((0.05f64 * 0.75) as f32)));
        assert_eq!(inputs[3], ("Density Attribute", SocketValue::Text("density")));
        assert_eq!(tree.links().collect::<Vec<_>>(), [((0, 0), (1, 1))]);
        assert_eq!(tree.write_embedded(&mut Vec::new(), 0x10, 0x20), Ok(()));
    }
}
