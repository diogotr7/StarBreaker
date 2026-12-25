//! The mesh attributes of a graph, in the game's convention: [`Body::attribute`].
//!
//! The port of the `_attribute_*` functions in `importer/graph_emit.py`, which has the
//! reasons. Each one is made one time in a group. The mesh steps and the pixel
//! derivatives are not here yet: `refusal` stops them.

use starbreaker_blend::node_tree::{SocketRef, SocketValue};
use starbreaker_shadergraph::MeshAttribute;

use super::{uv_layer, Body, Operand, Setting, V_FLIP};
use crate::builder::Constant;

/// The exporter writes the mesh colour with this name.
const COLOR_ATTRIBUTE: &str = "Color";
const GEOMETRY: &str = "ShaderNodeNewGeometry";
const CAMERA: &str = "ShaderNodeCameraData";
const VERTEX_COLOR: &str = "ShaderNodeVertexColor";

fn number(value: f64) -> Operand {
    Operand::Constant(Constant::Float(value))
}

impl Body<'_, '_> {
    pub(super) fn attribute(&mut self, attribute: MeshAttribute) -> SocketRef {
        if let Some((_, socket)) = self.attributes.iter().find(|(made, _)| *made == attribute) {
            return *socket;
        }
        let socket = match attribute {
            MeshAttribute::Uv | MeshAttribute::Uv2 => {
                let uv = self.uv_map(attribute);
                self.multiply_add(uv, V_FLIP, "V down")
            }
            MeshAttribute::Tangent => self.tangent(),
            MeshAttribute::Bitangent => self.bitangent(),
            MeshAttribute::Normal => self.normal(),
            MeshAttribute::Position => self.position(),
            MeshAttribute::Color => self.color(),
            MeshAttribute::ColorAlpha => {
                let node = self.vertex_color();
                self.builder.output(node, "Alpha")
            }
            MeshAttribute::FrontFacing => {
                let backfacing = self.shared_output(GEOMETRY, "Backfacing");
                self.math("SUBTRACT", &[number(1.0), backfacing.into()], "Front Facing")
            }
            step => unreachable!("`refusal` does not let {step:?} through"),
        };
        self.attributes.push((attribute, socket));
        socket
    }

    fn shared_output(&mut self, idname: &'static str, identifier: &str) -> SocketRef {
        let node = self.once(idname);
        self.builder.output(node, identifier)
    }

    fn tangent(&mut self) -> SocketRef {
        let node = self.builder.add("ShaderNodeTangent");
        self.builder.set(node, "direction_type", Setting::Text("UV_MAP"));
        self.builder.set(node, "uv_map", Setting::Text(uv_layer(MeshAttribute::Uv)));
        (node, 0)
    }

    /// Blender turns the normal to the viewer on a back face. The shader does that itself.
    fn normal(&mut self) -> SocketRef {
        let normal = self.shared_output(GEOMETRY, "Normal");
        self.scaled_by_facing(normal, -2.0, 1.0, "Mesh Normal")
    }

    /// Minus Blender's bitangent, which a Normal Map node gives for the colour (0.5, 1, 0.5).
    fn bitangent(&mut self) -> SocketRef {
        let node = self.builder.add("ShaderNodeNormalMap");
        self.builder.set(node, "space", Setting::Text("TANGENT"));
        self.builder.set(node, "uv_map", Setting::Text(uv_layer(MeshAttribute::Uv)));
        let (strength, color) = (self.builder.input(node, "Strength"), self.builder.input(node, "Color"));
        self.builder.set_input(strength, Constant::Float(1.0));
        self.builder.tree.set_input(color, SocketValue::Color([0.5, 1.0, 0.5, 1.0])).expect("the colour of a Normal Map node");
        self.scaled_by_facing((node, 0), 2.0, -1.0, "Bitangent")
    }

    /// `vector * (backfacing * scale + offset)`.
    fn scaled_by_facing(&mut self, vector: SocketRef, scale: f64, offset: f64, text: &str) -> SocketRef {
        let backfacing = self.shared_output(GEOMETRY, "Backfacing");
        let node = self.vector_node("SCALE", 2, text);
        self.builder.link(vector, (node, 0));
        let factor = self.math("MULTIPLY_ADD", &[backfacing.into(), number(scale), number(offset)], "");
        self.builder.link(factor, (node, 3));
        (node, 0)
    }

    /// The position from the camera, in world axes.
    fn position(&mut self) -> SocketRef {
        let incoming = self.shared_output(GEOMETRY, "Incoming");
        let distance = self.shared_output(CAMERA, "View Distance");
        let node = self.vector_node("SCALE", 2, "Position From Camera");
        self.builder.link(incoming, (node, 0));
        let factor = self.math("MULTIPLY", &[distance.into(), number(-1.0)], "");
        self.builder.link(factor, (node, 3));
        (node, 0)
    }

    fn vertex_color(&mut self) -> usize {
        let node = self.once(VERTEX_COLOR);
        self.builder.set(node, "layer_name", Setting::Text(COLOR_ATTRIBUTE));
        node
    }

    /// Blender gives the RGB of a byte colour as linear. The shader wants the stored (sRGB) value.
    fn color(&mut self) -> SocketRef {
        let separate = self.builder.add("ShaderNodeSeparateColor");
        let vertex_color = self.vertex_color();
        let color = self.builder.output(vertex_color, "Color");
        self.builder.link(color, (separate, 0));
        let combine = self.node("ShaderNodeCombineXYZ", "Vertex Colour, stored value");
        for index in 0..3 {
            let linear = (separate, index);
            let power = self.math("POWER", &[linear.into(), number(1.0 / 2.4)], "");
            let high = self.math("MULTIPLY_ADD", &[power.into(), number(1.055), number(-0.055)], "");
            let mix = self.mix_node("");
            let is_high = self.math("GREATER_THAN", &[linear.into(), number(0.0031308)], "");
            self.builder.link(is_high, (mix, 0));
            let low = self.math("MULTIPLY", &[linear.into(), number(12.92)], "");
            self.builder.link(low, (mix, 2));
            self.builder.link(high, (mix, 3));
            self.builder.link((mix, 0), (combine, index));
        }
        (combine, 0)
    }
}
