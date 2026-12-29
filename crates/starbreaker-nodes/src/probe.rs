//! The materials that need the environment probes of the game, for the Game match lighting mode:
//! [`probe_tree`], the port of `build_fill_material` in the add-on's
//! `importer/environment_probe_nodes.py`, and [`fog_ambient`], the port of
//! `importer/fog_ambient_nodes.py`. Those two files, at the tag `last-material-builder`, have the
//! engine's rules and the reasons.
//!
//! The nodes are added in the order of those files: the number in the name of a node comes from it.
//! The matrices are in single precision, as Blender has them.
//!
//! No material holds a place in the world (WOR-4289): each one starts from the space of its object. So the
//! light goes with a ship that the user moves, turns or duplicates.

use starbreaker_blend::node_tree::{NodeTree, SocketRef, NODE_DO_OUTPUT};
use starbreaker_blend::PtrAlloc;

use crate::builder::{Builder, Constant, Setting};
use crate::layout::arrange;

/// The constants of the add-on's `env_probe_utils.py` and `fog_volume_utils.py`.
const CUBE_TO_SPHERE_CROSS: f64 = 0.333;
const AMBIENT_RAY_DIRECTION_SCALE: f64 = 1.5;
const FOG_PROBE_FALLOFF_MAX: f64 = 1.0 / 1.25;
const FOG_AMBIENT_EDGE_SCALE: f64 = 5.0;

/// The frame of a probe box as seen from the box that has the material.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProbeFrame {
    pub location: [f32; 3],
    /// XYZ Euler angles, in radians.
    pub rotation: [f32; 3],
}

/// One probe that a probe box shows.
#[derive(Debug, Clone)]
pub struct BoxProbe {
    /// `None`: the probe of the box itself.
    pub frame: Option<ProbeFrame>,
    /// Half of each edge.
    pub half: [f64; 3],
    pub falloff_max: f64,
    pub color: [f64; 3],
    pub intensity: f64,
    pub specular_multiplier: f64,
    /// The addresses of the images that a diffuse and a glossy ray see.
    pub diffuse_image: u64,
    pub specular_image: u64,
}

/// The light of the probes in a fog volume.
#[derive(Debug, Clone, Copy)]
pub struct FogLight<'a> {
    /// The rows from the space of the object to the space that `probes` and `ambient` are in: the
    /// place that the object has in the file.
    pub place: [[f32; 4]; 3],
    /// In the engine's order.
    pub probes: &'a [FogProbe],
    pub ambient: &'a [AmbientLight],
}

/// One probe that lights a fog volume.
#[derive(Debug, Clone)]
pub struct FogProbe {
    /// The rows to the box, whose faces are at -1 and 1.
    pub to_box: [[f32; 4]; 3],
    /// The rows to the frame of the cube.
    pub to_cube: [[f32; 3]; 3],
    /// The address of the image of the diffuse cube.
    pub image: u64,
    pub color: [f64; 3],
    pub intensity: f64,
}

/// An Ambient light of the engine. It scales the light of the probes. For a probe box it is in the space
/// of the box, for a fog volume in that of [`FogLight::place`].
#[derive(Debug, Clone, PartialEq)]
pub struct AmbientLight {
    pub position: [f64; 3],
    pub radius: f64,
    /// The colour of its state, times the intensity.
    pub color: [f64; 3],
}

/// A socket or a constant.
#[derive(Debug, Clone, Copy)]
enum Value {
    Socket(SocketRef),
    Constant(Constant),
}

impl From<SocketRef> for Value {
    fn from(socket: SocketRef) -> Self {
        Self::Socket(socket)
    }
}

impl From<f64> for Value {
    fn from(number: f64) -> Self {
        Self::Constant(Constant::Float(number))
    }
}

impl From<[f64; 3]> for Value {
    fn from(vector: [f64; 3]) -> Self {
        Self::Constant(Constant::Vector(vector))
    }
}

/// The tree while it is made.
struct Shader<'a>(Builder<'a>);

impl Shader<'_> {
    fn feed(&mut self, to: SocketRef, value: impl Into<Value>) {
        match value.into() {
            Value::Socket(from) => self.0.link(from, to),
            Value::Constant(value) => self.0.set_input(to, value),
        }
    }

    fn math_node(&mut self, operation: &str, operands: &[Value]) -> usize {
        let node = self.0.add("ShaderNodeMath");
        self.0.set(node, "operation", Setting::Text(operation));
        self.0.use_sockets(node, &[0, 1, 2][..operands.len()], &[0]);
        for index in 0..3 {
            // An input that the operation does not use gets a number too.
            self.feed((node, index), operands.get(index).copied().unwrap_or(0.0.into()));
        }
        node
    }

    fn math(&mut self, operation: &str, a: impl Into<Value>, b: impl Into<Value>) -> SocketRef {
        (self.math_node(operation, &[a.into(), b.into()]), 0)
    }

    /// `a * b + c`.
    fn math_add(&mut self, a: impl Into<Value>, b: impl Into<Value>, c: impl Into<Value>) -> SocketRef {
        (self.math_node("MULTIPLY_ADD", &[a.into(), b.into(), c.into()]), 0)
    }

    /// The result between 0 and 1.
    fn clamped(&mut self, (node, output): SocketRef) -> SocketRef {
        self.0.set(node, "use_clamp", Setting::Bool(true));
        (node, output)
    }

    fn vector(&mut self, operation: &str, operands: &[Value]) -> SocketRef {
        let output = usize::from(matches!(operation, "DOT_PRODUCT" | "LENGTH"));
        let node = self.0.add("ShaderNodeVectorMath");
        self.0.set(node, "operation", Setting::Text(operation));
        self.0.use_sockets(node, &[0, 1, 2][..operands.len()], &[output]);
        for (index, value) in operands.iter().enumerate() {
            self.feed((node, index), *value);
        }
        (node, output)
    }

    fn scale(&mut self, vector: impl Into<Value>, factor: impl Into<Value>) -> SocketRef {
        let node = self.0.add("ShaderNodeVectorMath");
        self.0.set(node, "operation", Setting::Text("SCALE"));
        let scale = self.0.input(node, "Scale");
        self.0.use_sockets(node, &[0, scale.1], &[0]);
        self.feed((node, 0), vector);
        self.feed(scale, factor);
        (node, 0)
    }

    /// From world space to the space of the object.
    fn to_object(&mut self, kind: &str, vector: SocketRef) -> SocketRef {
        let node = self.0.add("ShaderNodeVectorTransform");
        for (name, value) in [("vector_type", kind), ("convert_from", "WORLD"), ("convert_to", "OBJECT")] {
            self.0.set(node, name, Setting::Text(value));
        }
        self.feed((node, 0), vector);
        (node, 0)
    }

    fn mapping(&mut self, kind: &str, vector: SocketRef, frame: &ProbeFrame) -> SocketRef {
        let node = self.0.add("ShaderNodeMapping");
        self.0.set(node, "vector_type", Setting::Text(kind));
        let [to, location, rotation, scale] = ["Vector", "Location", "Rotation", "Scale"].map(|name| self.0.input(node, name));
        self.feed(to, vector);
        self.feed(rotation, frame.rotation.map(f64::from));
        if kind == "POINT" {
            self.feed(location, frame.location.map(f64::from));
        } else {
            self.0.use_sockets(node, &[to.1, rotation.1, scale.1], &[0]);
        }
        (node, 0)
    }

    fn environment(&mut self, image: u64) -> usize {
        let node = self.0.add("ShaderNodeTexEnvironment");
        self.0.set(node, "interpolation", Setting::Text("Linear"));
        self.0.tree.node_mut(node).id_ptr = image;
        node
    }

    /// `probe_attenuation`: the weight of a probe at a point of its box, whose faces are at -1 and 1.
    fn attenuation(&mut self, cube: SocketRef, falloff_max: f64) -> SocketRef {
        let squared = self.vector("MULTIPLY", &[cube.into(), cube.into()]);
        let split = self.0.add("ShaderNodeSeparateXYZ");
        self.feed((split, 0), squared);
        let [yzx, zxy] = [(); 2].map(|_| self.0.add("ShaderNodeCombineXYZ"));
        for (target, axes) in [(yzx, [1, 2, 0]), (zxy, [2, 0, 1])] {
            for (input, axis) in axes.into_iter().enumerate() {
                self.feed((target, input), (split, axis));
            }
        }
        let [yzx, zxy] = [yzx, zxy].map(|node| Value::from((node, 0)));
        let pair_sum = self.vector("ADD", &[yzx, zxy]);
        let base = self.vector("MULTIPLY_ADD", &[pair_sum.into(), [-0.5; 3].into(), [1.0; 3].into()]);
        let pair_product = self.vector("MULTIPLY", &[yzx, zxy]);
        let factor = self.vector("MULTIPLY_ADD", &[pair_product.into(), [CUBE_TO_SPHERE_CROSS; 3].into(), base.into()]);
        let sphere = self.vector("DOT_PRODUCT", &[squared.into(), factor.into()]);
        let mut falloff = self.math("SUBTRACT", 1.0, sphere);
        falloff = self.clamped(falloff);
        if falloff_max > 0.0 {
            let t = self.math("DIVIDE", falloff, falloff_max);
            let t = self.clamped(t);
            let square = self.math("MULTIPLY", t, t);
            let rest = self.math_add(t, -2.0, 3.0);
            falloff = self.math("MULTIPLY", square, rest);
        } else {
            falloff = self.math("GREATER_THAN", falloff, 0.0);
        }
        let extent = self.0.add("ShaderNodeSeparateXYZ");
        let absolute = self.vector("ABSOLUTE", &[cube.into()]);
        self.feed((extent, 0), absolute);
        let largest = self.math("MAXIMUM", (extent, 0), (extent, 1));
        let largest = self.math("MAXIMUM", largest, (extent, 2));
        let inside = self.math("LESS_THAN", largest, 1.0 + 1e-6);
        self.math("MULTIPLY", falloff, inside)
    }

    /// The weight that the probes before this one leave, and the new sum.
    fn blend(&mut self, total: Option<SocketRef>, attenuation: SocketRef) -> (SocketRef, SocketRef) {
        let Some(total) = total else { return (attenuation, attenuation) };
        let rest = self.math("SUBTRACT", 1.0, total);
        let weight = self.math("MULTIPLY", rest, attenuation);
        (weight, self.math("ADD", total, weight))
    }

    fn sum(&mut self, total: Option<SocketRef>, light: SocketRef) -> SocketRef {
        total.map_or(light, |total| self.vector("ADD", &[total.into(), light.into()]))
    }

    /// `ambient_light_gain` of one light at the point `origin`, with the direction of the ray
    /// for the normal of the surface.
    fn surface_gain(&mut self, light: &AmbientLight, origin: SocketRef, ray: SocketRef) -> SocketRef {
        let to_light = self.vector("SUBTRACT", &[light.position.into(), origin.into()]);
        let distance = self.vector("LENGTH", &[to_light.into()]);
        let ratio = self.math("DIVIDE", distance, light.radius);
        let square = self.math("MULTIPLY", ratio, ratio);
        let falloff = self.math_add(square, -1.0, 1.0);
        let falloff = self.clamped(falloff);
        let weight = self.math("MULTIPLY", falloff, falloff);
        let toward = self.vector("NORMALIZE", &[to_light.into()]);
        let facing = self.vector("DOT_PRODUCT", &[ray.into(), toward.into()]);
        let facing = self.math("MAXIMUM", facing, 0.0);
        let direction = self.math("MULTIPLY", facing, AMBIENT_RAY_DIRECTION_SCALE);
        let mask = light.color.map(|channel| if channel > 1.0 { 1.0 } else { 0.0 });
        let channels = self.vector("MULTIPLY_ADD", &[mask.into(), direction.into(), mask.map(|channel| 1.0 - channel).into()]);
        let amount = self.scale(channels, weight);
        self.vector("MULTIPLY_ADD", &[light.color.map(|channel| channel - 1.0).into(), amount.into(), [1.0; 3].into()])
    }

    /// `fog_ambient_light_gain` of one light at `position`.
    fn fog_gain(&mut self, light: &AmbientLight, position: SocketRef) -> SocketRef {
        let to_light = self.vector("SUBTRACT", &[light.position.into(), position.into()]);
        let distance = self.vector("LENGTH", &[to_light.into()]);
        let ratio = self.math("DIVIDE", distance, light.radius);
        let square = self.math("MULTIPLY", ratio, ratio);
        let inner = self.math_add(square, -1.0, 1.0);
        let inner = self.clamped(inner);
        let edge = self.math_add(ratio, -FOG_AMBIENT_EDGE_SCALE, FOG_AMBIENT_EDGE_SCALE);
        let edge = self.clamped(edge);
        let edge = self.math("MULTIPLY", edge, edge);
        let root = self.math("MULTIPLY", inner, edge);
        let amount = self.math("MULTIPLY", root, root);
        let change = self.scale(light.color.map(|channel| channel - 1.0), amount);
        self.vector("ADD", &[change.into(), [1.0; 3].into()])
    }

    /// From the space of `rows` to the one that they give, a point with the fourth column.
    fn rows(&mut self, kind: &str, vector: SocketRef, rows: &[[f32; 4]; 3]) -> SocketRef {
        self.affine(vector, rows.map(|[x, y, z, _]| [x, y, z]), (kind == "POINT").then(|| rows.map(|row| row[3])))
    }

    /// `rows * vector`, with the fourth column when `translate`.
    fn affine(&mut self, vector: SocketRef, rows: [[f32; 3]; 3], translate: Option<[f32; 3]>) -> SocketRef {
        let combine = self.0.add("ShaderNodeCombineXYZ");
        for (axis, row) in rows.into_iter().enumerate() {
            let mut value = self.vector("DOT_PRODUCT", &[vector.into(), row.map(f64::from).into()]);
            if let Some(translate) = translate {
                value = self.math("ADD", value, f64::from(translate[axis]));
            }
            self.feed((combine, axis), value);
        }
        (combine, 0)
    }
}

/// The material of a probe box. It sends out the light of `probes` (in the engine's order, the one
/// of the box itself has no `frame`) times the gain of each light in `ambient`.
pub fn probe_tree(ptrs: &mut PtrAlloc, probes: &[BoxProbe], ambient: &[AmbientLight]) -> NodeTree {
    let mut tree = NodeTree::default();
    let mut shader = Shader(Builder { ptrs, tree: &mut tree });
    let geometry = shader.0.add("ShaderNodeNewGeometry");
    let path = shader.0.add("ShaderNodeLightPath");
    let [incoming, position] = ["Incoming", "Position"].map(|name| shader.0.output(geometry, name));
    let [length, glossy] = ["Ray Length", "Is Glossy Ray"].map(|name| shader.0.output(path, name));
    let world_origin = shader.vector("MULTIPLY_ADD", &[incoming.into(), length.into(), position.into()]);
    let origin = shader.to_object("POINT", world_origin);
    let toward = shader.scale(incoming, -1.0);
    let direction = shader.to_object("VECTOR", toward);
    let (mut weights, mut total, mut own) = (None, None, None);
    for probe in probes {
        let (point, ray) = match &probe.frame {
            None => (origin, direction),
            Some(frame) => (shader.mapping("POINT", origin, frame), shader.mapping("VECTOR", direction, frame)),
        };
        let cube = shader.vector("MULTIPLY", &[point.into(), probe.half.map(|half| 1.0 / half).into()]);
        let attenuation = shader.attenuation(cube, probe.falloff_max);
        if probe.frame.is_none() {
            own = Some(attenuation);
        }
        let (weight, sum) = shader.blend(weights, attenuation);
        weights = Some(sum);
        let [diffuse, specular] = [probe.diffuse_image, probe.specular_image].map(|image| {
            let texture = shader.environment(image);
            shader.feed((texture, 0), ray);
            shader.0.output(texture, "Color")
        });
        let change = shader.vector("SUBTRACT", &[specular.into(), diffuse.into()]);
        let pick = shader.vector("MULTIPLY_ADD", &[change.into(), glossy.into(), diffuse.into()]);
        let tinted = shader.vector("MULTIPLY", &[pick.into(), probe.color.into()]);
        let ray_scale = shader.math_add(glossy, probe.specular_multiplier - 1.0, 1.0);
        let strength = shader.math("MULTIPLY", weight, probe.intensity);
        let strength = shader.math("MULTIPLY", strength, ray_scale);
        let light = shader.scale(tinted, strength);
        total = Some(shader.sum(total, light));
    }
    let mut total = total.expect("a box shows its own probe");
    if !ambient.is_empty() {
        // The user can also scale the ship.
        let ray = shader.vector("NORMALIZE", &[direction.into()]);
        for light in ambient {
            let gain = shader.surface_gain(light, origin, ray);
            total = shader.vector("MULTIPLY", &[total.into(), gain.into()]);
        }
    }
    let emission = shader.0.add("ShaderNodeEmission");
    let color = shader.0.input(emission, "Color");
    shader.feed(color, total);
    let strength = shader.0.input(emission, "Strength");
    shader.feed(strength, 1.0);
    let filled = shader.math("GREATER_THAN", own.expect("a box shows its own probe"), 0.0);
    let passing = shader.0.add("ShaderNodeBsdfTransparent");
    let mix = shader.0.add("ShaderNodeMixShader");
    shader.feed((mix, 0), filled);
    shader.feed((mix, 1), (passing, 0));
    shader.feed((mix, 2), (emission, 0));
    let output = shader.0.add("ShaderNodeOutputMaterial");
    shader.0.tree.node_mut(output).flag |= NODE_DO_OUTPUT;
    let surface = shader.0.input(output, "Surface");
    shader.feed(surface, (mix, 0));
    arrange(&mut tree);
    tree
}

/// The colour of the light that the fog gets from the probes, times the gain of each Ambient light.
/// `None` with no probe.
pub(crate) fn fog_ambient(builder: Builder, FogLight { place, probes, ambient }: FogLight) -> Option<SocketRef> {
    let mut shader = Shader(builder);
    let geometry = shader.0.add("ShaderNodeNewGeometry");
    let [incoming, position] = ["Incoming", "Position"].map(|name| shader.0.output(geometry, name));
    let position = shader.to_object("POINT", position);
    let position = shader.rows("POINT", position, &place);
    let view = shader.scale(incoming, -1.0);
    let view = shader.to_object("VECTOR", view);
    let view = shader.rows("VECTOR", view, &place);
    let view = shader.vector("NORMALIZE", &[view.into()]);
    let (mut weights, mut total) = (None, None);
    for probe in probes {
        let cube = shader.rows("POINT", position, &probe.to_box);
        let attenuation = shader.attenuation(cube, FOG_PROBE_FALLOFF_MAX);
        let (weight, sum) = shader.blend(weights, attenuation);
        weights = Some(sum);
        let texture = shader.environment(probe.image);
        let direction = shader.affine(view, probe.to_cube, None);
        shader.feed((texture, 0), direction);
        let color = shader.0.output(texture, "Color");
        let tinted = shader.vector("MULTIPLY", &[color.into(), probe.color.into()]);
        let strength = shader.math("MULTIPLY", weight, probe.intensity);
        let light = shader.scale(tinted, strength);
        total = Some(shader.sum(total, light));
    }
    for light in ambient {
        let gain = shader.fog_gain(light, position);
        total = total.map(|total| shader.vector("MULTIPLY", &[total.into(), gain.into()]));
    }
    total
}

/// A light on the emission of the fog, in the colour of the fog.
pub(crate) fn tint(builder: Builder, light: SocketRef, color: [f64; 3]) -> SocketRef {
    Shader(builder).vector("MULTIPLY", &[light.into(), color.into()])
}
