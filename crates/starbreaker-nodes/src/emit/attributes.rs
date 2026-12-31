//! The mesh attributes of a graph, in the game's convention: [`Body::attribute`].
//!
//! The port of the `_attribute_*` functions in `importer/graph_emit.py` at the tag
//! `last-material-builder`, which has the reasons. Each one is made one time in a group.

use starbreaker_blend::node_tree::{SocketRef, SocketValue};
use starbreaker_shadergraph::MeshAttribute;

use super::{number, uv_layer, Body, Setting, View, GEOMETRY, V_FLIP};
use crate::builder::Constant;

/// The exporter writes the mesh colour with this name.
pub const COLOR_ATTRIBUTE: &str = "Color";
/// The exporter writes the unpacked vertex colour of a plant with these names (`mesh_steps.rs`).
pub const UNPACKED_COLOR_ATTRIBUTE: &str = "starbreaker_unpacked_color";
pub const UNPACKED_COLOR_ALPHA_ATTRIBUTE: &str = "starbreaker_unpacked_color_alpha";
/// The exporter writes these into the box of a model that is a grid of pictures (`picture_box.rs`): the point from the centre of
/// the box and the size of the box, both in the axes of the game's model, and those axes in the axes of the Blender object: the
/// exporter turns a mesh when it places it.
pub const BOX_POINT_ATTRIBUTE: &str = "starbreaker_box_point";
pub const BOX_SIZE_ATTRIBUTE: &str = "starbreaker_box_size";
pub const BOX_AXIS_ATTRIBUTES: [&str; 3] = ["starbreaker_box_x", "starbreaker_box_y", "starbreaker_box_z"];
pub const VERTEX_COLOR: &str = "ShaderNodeVertexColor";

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
            MeshAttribute::UvPixelX => self.uv_pixel(0),
            MeshAttribute::UvPixelY => self.uv_pixel(1),
            MeshAttribute::UnpackedColor => {
                let node = self.attribute_node("Unpacked Colour", "GEOMETRY", UNPACKED_COLOR_ATTRIBUTE);
                self.builder.output(node, "Vector")
            }
            MeshAttribute::UnpackedColorAlpha => {
                let node = self.attribute_node("Unpacked Colour Alpha", "GEOMETRY", UNPACKED_COLOR_ALPHA_ATTRIBUTE);
                self.builder.output(node, "Fac")
            }
            MeshAttribute::BoxPoint => {
                let node = self.attribute_node("Point In The Box", "GEOMETRY", BOX_POINT_ATTRIBUTE);
                self.builder.output(node, "Vector")
            }
            MeshAttribute::BoxSize => {
                let node = self.attribute_node("Size Of The Box", "GEOMETRY", BOX_SIZE_ATTRIBUTE);
                self.builder.output(node, "Vector")
            }
            step => self.step(step),
        };
        self.attributes.push((attribute, socket));
        socket
    }

    pub(super) fn tangent(&mut self) -> SocketRef {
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

    /// The stored bitangent points along rising V of the game's UV: minus Blender's.
    fn bitangent(&mut self) -> SocketRef {
        let bitangent = self.blender_bitangent();
        self.scaled_by_facing(bitangent, 2.0, -1.0, "Bitangent")
    }

    /// Blender's bitangent with its sign: a Normal Map node with the colour (0.5, 1, 0.5).
    pub(super) fn blender_bitangent(&mut self) -> SocketRef {
        let node = self.builder.add("ShaderNodeNormalMap");
        self.builder.set(node, "space", Setting::Text("TANGENT"));
        self.builder.set(node, "uv_map", Setting::Text(uv_layer(MeshAttribute::Uv)));
        let (strength, color) = (self.builder.input(node, "Strength"), self.builder.input(node, "Color"));
        self.builder.set_input(strength, Constant::Float(1.0));
        self.builder.tree.set_input(color, SocketValue::Color([0.5, 1.0, 0.5, 1.0])).expect("the colour of a Normal Map node");
        (node, 0)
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

    /// The position from the camera, in world axes and in metres.
    fn position(&mut self) -> SocketRef {
        let incoming = self.shared_output(GEOMETRY, "Incoming");
        let distance = self.view(View::Distance);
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
