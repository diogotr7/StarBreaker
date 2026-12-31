//! The camera and scene inputs of a graph (class `view`): [`View`] and [`Body::view`].
//!
//! The port of `_view`, `scene_time` and the `view` part of `attribute` in `importer/graph_emit.py`
//! at the tag `last-material-builder`, which has the reasons. Each one is made one time in a group.

use starbreaker_blend::node_tree::{DriverVariable, SocketRef};
use starbreaker_shadergraph::bind::{OBJECT_AXES, VIEW_OBJECT};
use starbreaker_shadergraph::{GraphInput, InputClass, MeshAttribute, ValueType};

use super::attributes::BOX_AXIS_ATTRIBUTES;
use super::{number, Body, Setting, CAMERA, GEOMETRY};
use crate::builder::Constant;
use crate::scene_value::SceneValue;

/// Window (0..1 from the bottom) -> the game's screen position (from the top, z = 0).
const SCREEN_FLIP: [[f64; 3]; 2] = [[1.0, -1.0, 0.0], [0.0, 1.0, 0.0]];
/// Seconds from the scene's first frame. `frame` is the driver's own frame.
const TIME_EXPRESSION: &str = "(frame - start) * base / fps";
const TIME_VARIABLES: [(&str, &str); 3] = [("start", "frame_start"), ("fps", "render.fps"), ("base", "render.fps_base")];

/// A `view` input with a source in Blender (`VIEW_INPUTS` in `shader_graph_plan.py` at the tag
/// `last-material-builder`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Distance,
    Depth,
    Tangent,
    ScreenPosition,
    Dither,
    CameraRight,
    /// The game's direction points toward the camera.
    CameraFront,
    /// The vector from the point to the viewer, in the axes and the lengths of the object.
    Viewer,
    /// An axis of the object in the world: 0 to 2.
    ObjectAxis(u8),
    Time,
    /// The buffer that holds the time in `x`. A graph can read only that, through `separate`.
    TimeBuffer,
    Season,
    AdaptedLuminance,
    MeanLogLuminance,
}

impl View {
    /// `None`: the input is of another class, or has no source in Blender.
    pub fn of(input: &GraphInput) -> Option<Self> {
        use ValueType::{Float, Vector};
        if input.class != InputClass::View {
            return None;
        }
        let (view, value_type) = match &*input.name {
            "view_distance" => (Self::Distance, Float),
            "view_depth" => (Self::Depth, Float),
            "view_tangent" => (Self::Tangent, Vector),
            "screen_position" => (Self::ScreenPosition, Vector),
            "view_dither" => (Self::Dither, Float),
            "camera_right" => (Self::CameraRight, Vector),
            "CB_PER_VIEW_COMMON.g_CameraFront" => (Self::CameraFront, Vector),
            VIEW_OBJECT => (Self::Viewer, Vector),
            "time" => (Self::Time, Float),
            "CB_PER_VIEW_COMMON.g_Time" => (Self::TimeBuffer, Vector),
            "season" => (Self::Season, Float),
            "adapted_luminance" => (Self::AdaptedLuminance, Float),
            "mean_log_luminance" => (Self::MeanLogLuminance, Float),
            name => (Self::ObjectAxis(OBJECT_AXES.iter().position(|axis| *axis == name)? as u8), Vector),
        };
        (input.value_type == Some(value_type)).then_some(view)
    }
}

impl Body<'_, '_> {
    pub(super) fn view(&mut self, view: View) -> SocketRef {
        if let Some((_, socket)) = self.views.iter().find(|(made, _)| *made == view) {
            return *socket;
        }
        let socket = match view {
            View::Distance => self.camera_length("View Distance"),
            View::Depth => self.camera_length("View Z Depth"),
            View::Tangent => self.view_tangent(),
            View::ScreenPosition => self.screen_position(),
            View::Dither => self.dither(),
            View::CameraRight => self.camera_direction("Camera Right", [1.0, 0.0, 0.0]),
            // Blender's camera space has positive depth into the scene.
            View::CameraFront => self.camera_direction("Camera Back", [0.0, 0.0, -1.0]),
            View::Viewer => self.viewer(),
            View::ObjectAxis(axis) => self.object_axis(axis),
            View::Time => self.time(),
            View::TimeBuffer => unreachable!("`refusal` lets only `separate` read the time buffer"),
            View::Season => self.scene_value(SceneValue::Season),
            View::AdaptedLuminance => self.scene_value(SceneValue::AdaptedLuminance),
            View::MeanLogLuminance => self.scene_value(SceneValue::MeanLogLuminance),
        };
        self.views.push((view, socket));
        socket
    }

    /// This length of the Camera Data node, in metres.
    fn camera_length(&mut self, identifier: &str) -> SocketRef {
        let length = self.shared_output(CAMERA, identifier);
        self.library.in_meters(&mut self.builder, length)
    }

    /// A direction of the camera, in world axes.
    fn camera_direction(&mut self, text: &str, axis: [f64; 3]) -> SocketRef {
        self.once(CAMERA); // made for each input of the camera
        self.camera_axis(text, axis)
    }

    pub(super) fn camera_axis(&mut self, text: &str, axis: [f64; 3]) -> SocketRef {
        let node = self.transform_node(text, "CAMERA", "WORLD");
        self.builder.set_input((node, 0), Constant::Vector(axis));
        (node, 0)
    }

    /// The vector to the camera, in the tangent frame and in metres.
    fn view_tangent(&mut self) -> SocketRef {
        self.once(CAMERA);
        let incoming = self.shared_output(GEOMETRY, "Incoming");
        let distance = self.view(View::Distance);
        let to_camera = self.scaled(incoming, distance, "To Camera");
        let combine = self.node("ShaderNodeCombineXYZ", "View Vector, tangent frame");
        for (index, axis) in [MeshAttribute::Tangent, MeshAttribute::Bitangent, MeshAttribute::Normal].into_iter().enumerate() {
            let dot = self.vector_node("DOT_PRODUCT", 2, "");
            let axis = self.attribute(axis);
            self.builder.link(axis, (dot, 0));
            self.builder.link(to_camera, (dot, 1));
            self.builder.link((dot, 1), (combine, index));
        }
        (combine, 0)
    }

    /// The vector to the viewer in the axes and the lengths of the object. A shadow ray goes from the ground to the light, and
    /// the game draws a shadow as the light sees the object, so there it is the direction of the ray. The length is that to the
    /// camera for each kind of ray: a ray has no viewer nearer than the ground around the object.
    fn viewer(&mut self) -> SocketRef {
        let incoming = self.shared_output(GEOMETRY, "Incoming");
        let distance = self.shared_output(CAMERA, "View Distance");
        let shadow = self.shared_output("ShaderNodeLightPath", "Is Shadow Ray");
        let side = self.math("MULTIPLY_ADD", &[shadow.into(), number(-2.0), number(1.0)], "Away From The Light");
        let length = self.math("MULTIPLY", &[distance.into(), side.into()], "");
        let to_viewer = self.scaled(incoming, length, "To The Viewer");
        let node = self.transform_node("Viewer, axes of the mesh", "WORLD", "OBJECT");
        self.builder.link(to_viewer, (node, 0));
        let combine = self.node("ShaderNodeCombineXYZ", "Viewer, axes of the object");
        for axis in 0..3 {
            let direction = self.box_axis(axis);
            let part = self.dot((node, 0), direction, "");
            self.builder.link(part, (combine, axis));
        }
        (combine, 0)
    }

    /// An axis of the game's model in the axes of the Blender object.
    fn box_axis(&mut self, axis: usize) -> SocketRef {
        let node = self.attribute_node("Axis Of The Box", "GEOMETRY", BOX_AXIS_ATTRIBUTES[axis]);
        self.builder.output(node, "Vector")
    }

    /// An axis of the object in the world, length 1 also for an object with a scale.
    fn object_axis(&mut self, axis: u8) -> SocketRef {
        let node = self.transform_node("Axis of the object", "OBJECT", "WORLD");
        let direction = self.box_axis(axis.into());
        self.builder.link(direction, (node, 0));
        let unit = self.vector_node("NORMALIZE", 1, "");
        self.builder.link((node, 0), (unit, 0));
        (unit, 0)
    }

    /// The game's screen position before its divide by the clip-space w (the depth).
    fn screen_position(&mut self) -> SocketRef {
        self.once(CAMERA);
        let window = self.shared_output("ShaderNodeTexCoord", "Window");
        let flipped = self.multiply_add(window, SCREEN_FLIP, "Screen position");
        let depth = self.view(View::Depth);
        self.scaled(flipped, depth, "Screen Position Times Depth")
    }

    /// A new number for each render sample: the shaded point moves with each one.
    fn dither(&mut self) -> SocketRef {
        let noise = self.once("ShaderNodeTexWhiteNoise");
        self.builder.set(noise, "noise_dimensions", Setting::Text("3D"));
        let position = self.shared_output(GEOMETRY, "Position");
        self.builder.link(position, (noise, 0));
        self.builder.output(noise, "Value")
    }

    fn time(&mut self) -> SocketRef {
        let node = self.node("ShaderNodeValue", "Time");
        let variables = TIME_VARIABLES.map(|(name, path)| DriverVariable { name: name.into(), object: None, data_path: path.into(), fallback: None });
        self.builder.tree.drive_output(self.builder.ptrs, (node, 0), TIME_EXPRESSION, variables.into());
        (node, 0)
    }

    fn scene_value(&mut self, value: SceneValue) -> SocketRef {
        let node = self.node("ShaderNodeAttribute", "");
        value.set_on(&mut self.builder, node);
        let (seen, is_there) = (self.builder.output(node, "Fac"), self.builder.output(node, "Alpha"));
        let default = value.at_start();
        if default == 0.0 {
            return seen; // what the node gives for a property that the scene does not have
        }
        let mix = self.mix_node("Scene value or default");
        self.builder.link(is_there, (mix, 0));
        self.builder.set_input((mix, 2), Constant::Float(default));
        self.builder.link(seen, (mix, 3));
        (mix, 0)
    }
}
