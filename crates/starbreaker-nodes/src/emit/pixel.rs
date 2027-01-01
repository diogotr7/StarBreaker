//! The change of the UV set from one pixel to the next: [`Body::uv_pixel`].
//!
//! The port of `importer/graph_emit_pixel.py` at the tag `last-material-builder`, which has the
//! method and the reasons. The size of a pixel comes from drivers on the camera and the render
//! settings.

use starbreaker_blend::node_tree::{DriverVariable, SocketRef};

use super::{number, Body, CAMERA, GEOMETRY};
use crate::builder::Builder;

/// The point attribute that the exporter writes: `(Pu.Pu, Pu.Pv, Pv.Pv)`.
const UV_METRIC_ATTRIBUTE: &str = "starbreaker_uv_metric";
/// The scene property that holds the pixel sizes of the rendered viewport.
const VIEWPORT_PIXEL: &str = "starbreaker_viewport_pixel";
/// Name, path on the active scene, and the value with no scene camera.
const PIXEL_VARIABLES: [(&str, &str, f32); 9] = [
    ("kind", "camera.data.type", 2.0),
    ("lens", "camera.data.lens", 1.0),
    ("sw", "camera.data.sensor_width", 1.0),
    ("sh", "camera.data.sensor_height", 1.0),
    ("fit", "camera.data.sensor_fit", 0.0),
    ("ortho", "camera.data.ortho_scale", 1.0),
    ("rx", "render.resolution_x", 1.0),
    ("ry", "render.resolution_y", 1.0),
    ("pct", "render.resolution_percentage", 100.0),
];
/// Pixels across the sensor's fitted side.
const PIXELS: &str = "((rx if fit == 1 else (ry if fit == 2 else max(rx, ry))) * pct / 100)";
const AXES: [&str; 2] = ["X", "Y"];

/// The values that both axes share.
#[derive(Debug, Clone, Copy)]
pub(super) struct Frame {
    /// World length -> the mesh's own length.
    units: SocketRef,
    normal: SocketRef,
    /// From the camera to the point, in world axes.
    ray: SocketRef,
    tangent: SocketRef,
    bitangent: SocketRef,
    /// `|Pu|`, and the parts of `Pv` along the tangent and the bitangent.
    a: SocketRef,
    c: SocketRef,
    q: SocketRef,
    normal_ray: SocketRef,
}

impl Body<'_, '_> {
    /// `(du, dv, 0)` along the screen x (axis 0) or y (axis 1), game V down.
    pub(super) fn uv_pixel(&mut self, axis: usize) -> SocketRef {
        let frame = self.pixel_frame();
        let direction = self.camera_axis(&format!("Camera {}", AXES[axis]), if axis == 0 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] });
        let size = self.pixel_size(axis);
        let step = self.scaled(direction, size, "Pixel Step");
        // w = e - D (N . e) / (N . D): the step moved along the ray onto the surface plane.
        let along = self.dot(frame.normal, step, "");
        let along = self.math("DIVIDE", &[along.into(), frame.normal_ray.into()], "");
        let back = self.scaled(frame.ray, along, "");
        let surface = self.vector_node("SUBTRACT", 2, "Surface Step");
        self.builder.link(step, (surface, 0));
        self.builder.link(back, (surface, 1));
        let w = self.scaled((surface, 0), frame.units, "Surface Step, object units");
        let dv = self.dot(w, frame.bitangent, "");
        let dv = self.math("DIVIDE", &[dv.into(), frame.q.into()], "dV (Blender)");
        let along = self.dot(w, frame.tangent, "");
        let skew = self.math("MULTIPLY", &[frame.c.into(), dv.into()], "");
        let du = self.math("SUBTRACT", &[along.into(), skew.into()], "");
        let du = self.math("DIVIDE", &[du.into(), frame.a.into()], "dU");
        let out = self.node("ShaderNodeCombineXYZ", &format!("UV Pixel {}", AXES[axis]));
        self.builder.link(du, (out, 0));
        let down = self.math("MULTIPLY", &[dv.into(), number(-1.0)], "dV (game)");
        self.builder.link(down, (out, 1));
        (out, 0)
    }

    fn pixel_frame(&mut self) -> Frame {
        if let Some(frame) = self.pixel_frame {
            return frame;
        }
        let normal = self.shared_output(GEOMETRY, "True Normal");
        let view = self.shared_output(CAMERA, "View Vector");
        let ray = self.transform_node("View Ray", "CAMERA", "WORLD");
        self.builder.link(view, (ray, 0));
        let ray = (ray, 0);
        let tangent = self.tangent();
        let bitangent = self.blender_bitangent();
        // The Normal Map node turns to the viewer on a back face. The UV map does not.
        let backfacing = self.shared_output(GEOMETRY, "Backfacing");
        let front = self.math("MULTIPLY_ADD", &[backfacing.into(), number(-2.0), number(1.0)], "Front Sign");
        let bitangent = self.scaled(bitangent, front, "Bitangent");
        let metric = self.attribute_node("UV Metric", "GEOMETRY", UV_METRIC_ATTRIBUTE);
        let parts = self.node("ShaderNodeSeparateXYZ", "UV Metric Parts");
        let metric = self.builder.output(metric, "Vector");
        self.builder.link(metric, (parts, 0));
        let a = self.math("SQRT", &[(parts, 0).into()], "|Pu|");
        // Blender's V rises where the game's falls: Pu.Pv changes sign.
        let c = self.math("MULTIPLY", &[(parts, 1).into(), number(-1.0)], "");
        let c = self.math("DIVIDE", &[c.into(), a.into()], "Pv along T");
        let square = self.math("MULTIPLY", &[c.into(), c.into()], "");
        let q = self.math("SUBTRACT", &[(parts, 2).into(), square.into()], "");
        let q = self.math("SQRT", &[q.into()], "Pv along B");
        let own = self.transform_node("Tangent, object", "WORLD", "OBJECT");
        self.builder.link(tangent, (own, 0));
        let length = self.vector_node("LENGTH", 1, "Object Units");
        self.builder.link((own, 0), (length, 0));
        let normal_ray = self.dot(normal, ray, "N . Ray");
        let frame = Frame { units: (length, 1), normal, ray, tangent, bitangent, a, c, q, normal_ray };
        self.pixel_frame = Some(frame);
        frame
    }

    /// The size of one pixel at the depth of the point, in Blender units: `Frame::units` takes these to the mesh.
    fn pixel_size(&mut self, axis: usize) -> SocketRef {
        let depth = self.shared_output(CAMERA, "View Z Depth");
        let [perspective, orthographic] = pixel_angle(&mut self.builder, axis);
        self.math("MULTIPLY_ADD", &[depth.into(), perspective.into(), orthographic.into()], "Pixel Size")
    }
}

/// The size of one pixel along the screen x (axis 0) or y (axis 1), in Blender units: the first number times the depth, plus the second. No
/// scene camera gives 0 for both.
pub(crate) fn pixel_angle(builder: &mut Builder, axis: usize) -> [SocketRef; 2] {
    // Camera type PERSP 0, ORTHO 1. Simple expressions, so they run with scripts off.
    let perspective = format!("((sh if fit == 2 else sw) / lens / {PIXELS}) if kind == 0 else 0");
    let orthographic = format!("(ortho / {PIXELS}) if kind == 1 else 0");
    [("persp", "vp", perspective), ("ortho", "vo", orthographic)].map(|(mode, viewport, expression)| {
        let node = builder.labelled("ShaderNodeValue", &format!("Pixel Size ({mode}, {})", AXES[axis]));
        let own = [("vp", 2 * axis), ("vo", 2 * axis + 1)].map(|(name, index)| (name, format!("{VIEWPORT_PIXEL}[{index}]"), 0.0));
        let variables = PIXEL_VARIABLES.map(|(name, path, fallback)| (name, path.to_string(), fallback)).into_iter().chain(own);
        let variables = variables.map(|(name, data_path, fallback)| DriverVariable { name: name.into(), object: None, data_path, fallback: Some(fallback) });
        let expression = format!("{viewport} if vp or vo else ({expression})");
        builder.tree.drive_output(builder.ptrs, (node, 0), &expression, variables.collect());
        (node, 0)
    })
}
