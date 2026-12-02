//! The surface values of a G-buffer pixel shader, from its three targets.
//!
//! A G-buffer shader writes the surface packed for its render targets.
//! [`decode_gbuffer`] adds the unpack to the scalar graph, the way the game's
//! deferred pass reads the targets:
//!
//! ```text
//! normal      = normalize(target0.xyz * 2 - 1)
//! lighting    = round(target0.w * 255) & 15
//! albedo      = target1.xyz ^ 2
//! smoothness  = target2.x
//! reflectance = (luma, blue and red difference in target2.yzw, to RGB) ^ 2
//! ```
//!
//! The reflectance form is the one of the lighting models 0 to 5. This is
//! the plain decode: the encode of the shader stays in the graph in front of
//! it. It is the reference for a later pass that removes both.

use crate::Error;
use crate::graph::{Graph, NodeId, Op, ScalarOp};

/// The surface values, as nodes of the graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Surface {
    pub albedo: [NodeId; 3],
    pub normal: [NodeId; 3],
    pub smoothness: NodeId,
    pub reflectance: [NodeId; 3],
    /// `target0.w`: the lighting model number divided by 255, with the
    /// geometry type in the bits above it.
    pub lighting_model: NodeId,
    /// Boolean: the pixel is not drawn.
    pub discard: NodeId,
}

impl Surface {
    /// The lighting model numbers that the shader can write, in rising
    /// order: the constant, or each constant of a selection between
    /// constants (a shader can select the model for each pixel). `None` if
    /// the number is computed in another way.
    pub fn lighting_models(&self, g: &Graph) -> Option<Vec<u32>> {
        let mut models = std::collections::BTreeSet::new();
        let mut stack = vec![self.lighting_model];
        let mut seen = std::collections::HashSet::new();
        while let Some(n) = stack.pop() {
            if !seen.insert(n) {
                continue;
            }
            let node = g.node(n);
            match node.op {
                Op::Const(bits) => drop(models.insert((f32::from_bits(bits) * 255.0).round() as u32 & 0x0F)),
                Op::Select => stack.extend(&node.args[1..]),
                _ => return None,
            }
        }
        Some(models.into_iter().collect())
    }

    /// All nodes, for a liveness walk.
    pub fn roots(&self) -> Vec<NodeId> {
        let mut roots = Vec::new();
        roots.extend(self.albedo);
        roots.extend(self.normal);
        roots.push(self.smoothness);
        roots.extend(self.reflectance);
        roots.push(self.discard);
        roots
    }
}

/// The surface of the 13 roots of a G-buffer shader: the four scalars of
/// target 0, of target 1 and of target 2, then the discard condition.
pub fn decode_gbuffer(g: &mut Graph, roots: &[NodeId]) -> Result<Surface, Error> {
    let [n0, n1, n2, model, a0, a1, a2, _, smoothness, luma, blue, red, discard] = *roots else {
        return Err(Error::Malformed(format!("a G-buffer shader has 13 roots, not {}", roots.len())));
    };
    use ScalarOp::{Add, Div, Mul, Sqrt, Sub};
    let (one, two) = (g.float(1.0), g.float(2.0));
    let albedo = [a0, a1, a2].map(|x| g.op(Mul, &[x, x]));

    let signed = [n0, n1, n2].map(|x| {
        let doubled = g.op(Mul, &[x, two]);
        g.op(Sub, &[doubled, one])
    });
    let mut length = g.float(0.0);
    for x in signed {
        let square = g.op(Mul, &[x, x]);
        length = g.op(Add, &[length, square]);
    }
    let length = g.op(Sqrt, &[length]);
    let normal = signed.map(|x| g.op(Div, &[x, length]));

    // The two colour differences are stored around the midpoint 127 / 255.
    let midpoint = g.float(127.0 / 255.0);
    let difference = |g: &mut Graph, x: NodeId| {
        let scaled = g.op(Div, &[x, midpoint]);
        g.op(Sub, &[scaled, one])
    };
    let (blue, red) = (difference(g, blue), difference(g, red));
    let term = |g: &mut Graph, x: NodeId, factor: f32| {
        let factor = g.float(factor);
        g.op(Mul, &[x, factor])
    };
    let r = {
        let from_red = term(g, red, 1.402);
        g.op(Add, &[luma, from_red])
    };
    let green = {
        let from_blue = term(g, blue, -0.3441);
        let from_red = term(g, red, -0.7141);
        let sum = g.op(Add, &[luma, from_blue]);
        g.op(Add, &[sum, from_red])
    };
    let b = {
        let from_blue = term(g, blue, 1.772);
        g.op(Add, &[luma, from_blue])
    };
    let reflectance = [r, green, b].map(|x| g.op(Mul, &[x, x]));
    Ok(Surface { albedo, normal, smoothness, reflectance, lighting_model: model, discard })
}
