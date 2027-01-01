//! The nodes of a body against values that were worked out by hand. `Reader` does what Cycles does
//! with these few nodes.

use std::cell::RefCell;
use std::collections::HashMap;

use starbreaker_blend::node_tree::SocketValue;

use super::*;
use crate::AirLayout;
use crate::builder::text_setting;
use crate::has_setting;

/// An image with its rows from the top, as in a file. The values are what the node gives.
pub(crate) struct Picture {
    pub(crate) size: [usize; 2],
    pub(crate) texels: Vec<[f64; 3]>,
}

impl Picture {
    pub(crate) fn one(texel: [f64; 3]) -> Self {
        Self { size: [1, 1], texels: vec![texel] }
    }

    /// The texel at a place, or the nearest one of the border.
    fn texel(&self, [u, v]: [f64; 2]) -> [f64; 3] {
        let nearest = |at: f64, size: usize| ((at * size as f64).max(0.0) as usize).min(size - 1);
        let (column, line) = (nearest(u, self.size[0]), nearest(1.0 - v, self.size[1]));
        self.texels[line * self.size[0] + column]
    }

    /// Linear filtering between the centres of the texels, with `v` up.
    pub(crate) fn sample(&self, [u, v]: [f64; 2], repeats: bool) -> [f64; 3] {
        let [(left, right, across), (bottom, top, up)] = [0, 1].map(|axis| {
            let size = self.size[axis] as i64;
            let place = [u, v][axis] * size as f64 - 0.5;
            let texel = |index: i64| if repeats { index.rem_euclid(size) } else { index.clamp(0, size - 1) } as usize;
            (texel(place.floor() as i64), texel(place.floor() as i64 + 1), place - place.floor())
        });
        let texel = |column: usize, line: usize| self.texels[(self.size[1] - 1 - line) * self.size[0] + column];
        std::array::from_fn(|channel| {
            let row = |line| texel(left, line)[channel] * (1.0 - across) + texel(right, line)[channel] * across;
            row(bottom) * (1.0 - up) + row(top) * up
        })
    }
}

pub(crate) struct Reader<'a> {
    pub(crate) tree: &'a NodeTree,
    /// The point on the mesh, in the space of its object.
    pub(crate) point: [f64; 3],
    /// The same point in the space of the shell of the air.
    pub(crate) in_shell: [f64; 3],
    /// The way to the sun in the space of the object, as long as the empties of [`AIR`] are away from its centre.
    pub(crate) sun: [f64; 3],
    /// Empties that are turned as the shell, with their places from its centre in its axes. For a tree that reads more of them than `sun` has.
    pub(crate) empties: &'a [(u64, [f64; 3])],
    /// The direction to the viewer. The object is not turned.
    pub(crate) incoming: [f64; 3],
    /// The point is on a face that looks away from the viewer.
    pub(crate) is_back: bool,
    pub(crate) is_shadow_ray: bool,
    /// The same point in the space of [`BODY`], and the layers of the mesh there: the linear colour with its alpha far from the
    /// camera, the one close to it and the one between the two, and the height.
    pub(crate) in_body: [f64; 3],
    pub(crate) near_color: [f64; 4],
    pub(crate) close_colors: [[f64; 3]; 2],
    pub(crate) height: f64,
    /// The attributes of the instance, by name. For a tree that reads them also the attributes of the mesh, and by its label the
    /// value that a driver gives to a node.
    pub(crate) instance: &'a [(&'a str, [f64; 3])],
    /// By the label of the node.
    pub(crate) pictures: &'a [(&'a str, &'a Picture)],
    /// The way from the camera, and if the ray comes from there.
    pub(crate) view_distance: f64,
    /// The way from the start of the ray, for any ray.
    pub(crate) ray_length: f64,
    /// The part of that way along the axis of the camera, and the place in the picture from its lower left corner.
    pub(crate) view_depth: f64,
    pub(crate) window: [f64; 2],
    pub(crate) is_camera_ray: bool,
    /// How far from the start of the ray there are objects on its line, for a Raycast node.
    pub(crate) objects: &'a [f64],
    /// The groups of the tree, and for the tree of a group the values of its inputs.
    pub(crate) library: Option<&'a Library>,
    pub(crate) group_inputs: Vec<[f64; 3]>,
    /// Each number is rounded to 32 bits, as in Blender. The random numbers of a cell need it.
    pub(crate) in_32_bits: bool,
    /// The outputs that were worked out: a step of a sum is read many times.
    pub(crate) known: RefCell<HashMap<SocketRef, [f64; 3]>>,
}

impl<'a> Reader<'a> {
    pub(crate) fn of_body(tree: &'a NodeTree, point: [f64; 3], pictures: &'a [(&'a str, &'a Picture)]) -> Self {
        Self {
            tree, point, in_shell: [f64::NAN; 3], sun: [f64::NAN; 3], empties: &[], incoming: [f64::NAN; 3], is_back: false, is_shadow_ray: false, in_body: [f64::NAN; 3], near_color: [f64::NAN; 4], close_colors: [[f64::NAN; 3]; 2], height: f64::NAN, pictures,
            view_distance: f64::NAN, ray_length: f64::NAN, view_depth: f64::NAN, window: [f64::NAN; 2], instance: &[], is_camera_ray: true, objects: &[], library: None, group_inputs: Vec::new(), in_32_bits: false, known: RefCell::default(),
        }
    }

    pub(crate) fn node(&self, label: &str) -> usize {
        self.tree.nodes().iter().position(|node| node.label == label).unwrap_or_else(|| panic!("no node {label}"))
    }

    pub(crate) fn input(&self, node: usize, index: usize) -> [f64; 3] {
        match (self.tree.source((node, index)), self.tree.node_ref(node).inputs().nth(index).unwrap().value) {
            (Some(from), _) => self.output(from),
            (None, SocketValue::Float(value)) => [value.into(); 3],
            (None, SocketValue::Vector(value)) => value.map(f64::from),
            (None, value) => panic!("{value:?}"),
        }
    }

    pub(crate) fn output(&self, socket: SocketRef) -> [f64; 3] {
        let known = self.known.borrow().get(&socket).copied();
        known.unwrap_or_else(|| {
            let value = self.work_out(socket);
            let value = if self.in_32_bits { value.map(|number| f64::from(number as f32)) } else { value };
            self.known.borrow_mut().insert(socket, value);
            value
        })
    }

    /// All outputs of a group node.
    fn work_out_group(&self, node: usize) -> Vec<[f64; 3]> {
        let data = self.tree.node_ref(node);
        let group = self.library.expect("the library of the group").groups.iter().find(|group| group.ptr() == data.id_ptr).unwrap();
        let group_inputs = (0..data.inputs().len()).map(|index| self.input(node, index)).collect();
        let inner = Reader { tree: &group.tree, group_inputs, known: RefCell::default(), ..*self };
        let end = group.tree.nodes().iter().position(|node| node.idname() == "NodeGroupOutput").unwrap();
        (0..data.outputs().len()).map(|index| inner.input(end, index)).collect()
    }

    fn work_out(&self, (node, output): SocketRef) -> [f64; 3] {
        let data = self.tree.node_ref(node);
        let is = |operation: &str| has_setting(data, "operation", operation);
        let [a, b, c] = [0, 1, 2].map(|index| move || self.input(node, index));
        match data.idname() {
            "ShaderNodeTexCoord" if data.outputs().nth(output).unwrap().name == "Window" => [self.window[0], self.window[1], 0.0],
            "ShaderNodeTexCoord" => {
                assert_eq!(data.outputs().nth(output).unwrap().name, "Object");
                if let Some((_, place)) = self.empties.iter().find(|(empty, _)| *empty == data.id_ptr) {
                    return each(self.in_shell, *place, |here, empty| here - empty);
                }
                match (data.id_ptr, AIR.sun_axes.iter().position(|axis| *axis == data.id_ptr)) {
                    (0, _) => self.point,
                    (SHELL, _) => self.in_shell,
                    (BODY, _) => self.in_body,
                    // The empty is turned as the shell. Only its third coordinate is read.
                    (_, Some(axis)) => [f64::NAN, f64::NAN, self.in_shell[2] - self.sun[axis]],
                    (object, None) => panic!("object {object:#x}"),
                }
            }
            "ShaderNodeVertexColor" => {
                let [red, green, blue, alpha] = self.near_color;
                match (text_setting(data, "layer_name"), &*data.outputs().nth(output).unwrap().name) {
                    (Some(GROUND_COLOR), "Alpha") => [alpha; 3],
                    (Some(GROUND_COLOR), "Color") => [red, green, blue],
                    (Some(GROUND_COLOR_CLOSE), "Color") => self.close_colors[0],
                    (Some(GROUND_COLOR_MIDDLE), "Color") => self.close_colors[1],
                    // The alpha of another layer has a name of its own here.
                    (Some(layer), "Alpha") => self.instance.iter().find(|(name, _)| name.strip_suffix(" Alpha") == Some(layer)).unwrap_or_else(|| panic!("{layer} Alpha")).1,
                    (layer, _) => self.instance.iter().find(|(name, _)| Some(*name) == layer).unwrap_or_else(|| panic!("{layer:?}")).1,
                }
            }
            "ShaderNodeAttribute" if has_setting(data, "attribute_type", "INSTANCER") => {
                let there = self.instance.iter().find(|(name, _)| Some(*name) == text_setting(data, "attribute_name"));
                match &*data.outputs().nth(output).unwrap().name {
                    "Vector" | "Factor" => there.map_or([0.0; 3], |(_, value)| *value),
                    "Alpha" => [f64::from(there.is_some()); 3],
                    name => panic!("{name}"),
                }
            }
            "ShaderNodeValue" => self.instance.iter().find(|(label, _)| *label == data.label).unwrap_or_else(|| panic!("no value for {}", data.label)).1,
            "ShaderNodeAttribute" if let Some((_, value)) = self.instance.iter().find(|(name, _)| Some(*name) == text_setting(data, "attribute_name")) => *value,
            "ShaderNodeAttribute" => {
                assert_eq!((text_setting(data, "attribute_name"), &*data.outputs().nth(output).unwrap().name), (Some(GROUND_HEIGHT), "Factor"));
                [self.height; 3]
            }
            "ShaderNodeNewGeometry" => {
                match &*data.outputs().nth(output).unwrap().name {
                    "Incoming" => self.incoming,
                    "Position" => self.point,
                    "Normal" | "True Normal" => MESH_AXES[2],
                    "Backfacing" => [f64::from(self.is_back); 3],
                    name => panic!("{name}"),
                }
            }
            "ShaderNodeLightPath" => {
                match &*data.outputs().nth(output).unwrap().name {
                    "Is Shadow Ray" => [f64::from(self.is_shadow_ray); 3],
                    "Is Camera Ray" => [f64::from(self.is_camera_ray); 3],
                    "Ray Length" => [self.ray_length; 3],
                    flag @ ("Is Diffuse Ray" | "Is Transmission Ray" | "Diffuse Depth" | "Glossy Depth") => self.instance.iter().find(|(name, _)| *name == flag).map_or([0.0; 3], |(_, value)| *value),
                    name => panic!("{name}"),
                }
            }
            "ShaderNodeCameraData" => {
                match &*data.outputs().nth(output).unwrap().name {
                    "View Distance" => [self.view_distance; 3],
                    "View Z Depth" => [self.view_depth; 3],
                    name => panic!("{name}"),
                }
            }
            "ShaderNodeTexWhiteNoise" => match self.instance.iter().find(|(name, _)| *name == data.label) {
                Some((_, value)) => *value,
                // The value of this node is the first channel of its colour.
                None if data.outputs().nth(output).unwrap().name == "Value" => [white_noise(a(), b()[0])[0]; 3],
                None => white_noise(a(), b()[0]),
            },
            "ShaderNodeObjectInfo" => {
                let name = &*data.outputs().nth(output).unwrap().name;
                self.instance.iter().find(|(given, _)| *given == name).unwrap_or_else(|| panic!("no {name}")).1
            }
            "ShaderNodeRaycast" => {
                assert_eq!(a(), self.point, "from the point on the mesh");
                let (direction, reach) = (b(), c()[0]);
                let is_back = direction == self.incoming;
                assert!(is_back || direction == self.incoming.map(|axis| -axis), "along the ray");
                let ways = self.objects.iter().map(|object| if is_back { self.ray_length - object } else { object - self.ray_length });
                let way = ways.filter(|way| *way > 0.0 && *way <= reach).fold(f64::INFINITY, f64::min);
                match &*data.outputs().nth(output).unwrap().name {
                    "Is Hit" => [f64::from(way.is_finite()); 3],
                    "Hit Distance" => [if way.is_finite() { way } else { 0.0 }; 3],
                    name => panic!("{name}"),
                }
            }
            "ShaderNodeTangent" => MESH_AXES[0],
            "ShaderNodeNormalMap" => MESH_AXES[1],
            "NodeGroupInput" => self.group_inputs[output],
            "ShaderNodeGroup" => {
                let values = self.work_out_group(node);
                values.iter().enumerate().for_each(|(index, value)| _ = self.known.borrow_mut().insert((node, index), *value));
                values[output]
            }
            "ShaderNodeVectorTransform" => {
                // The object has the axes and the place of the scene, so a point stays as a direction does.
                assert!(has_setting(data, "vector_type", "VECTOR") || has_setting(data, "vector_type", "POINT"));
                assert!([("WORLD", "OBJECT"), ("OBJECT", "WORLD")].iter().any(|(from, to)| has_setting(data, "convert_from", from) && has_setting(data, "convert_to", to)));
                a()
            }
            "ShaderNodeVectorMath" if is("NORMALIZE") => {
                let a = a();
                let length = a.iter().map(|v| v * v).sum::<f64>().sqrt();
                a.map(|v| v / length)
            }
            "ShaderNodeVectorMath" if is("ADD") => each(a(), b(), |a, b| a + b),
            "ShaderNodeVectorMath" if is("SUBTRACT") => each(a(), b(), |a, b| a - b),
            "ShaderNodeVectorMath" if is("MULTIPLY") => each(a(), b(), |a, b| a * b),
            "ShaderNodeVectorMath" if is("DIVIDE") => each(a(), b(), |a, b| if b == 0.0 { 0.0 } else { a / b }),
            "ShaderNodeVectorMath" if is("MINIMUM") => each(a(), b(), f64::min),
            "ShaderNodeVectorMath" if is("MAXIMUM") => each(a(), b(), f64::max),
            "ShaderNodeVectorMath" if is("FLOOR") => a().map(f64::floor),
            "ShaderNodeVectorMath" if is("FRACTION") => a().map(|a| a - a.floor()),
            "ShaderNodeVectorMath" if is("POWER") => each(a(), b(), f64::powf),
            "ShaderNodeVectorMath" if is("MULTIPLY_ADD") => each(each(a(), b(), |a, b| a * b), c(), |a, b| a + b),
            "ShaderNodeVectorMath" if is("DOT_PRODUCT") || is("LENGTH") => {
                assert_eq!(output, 1);
                let a = a();
                let b = if is("LENGTH") { a } else { b() };
                let dot = a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
                [if is("LENGTH") { dot.sqrt() } else { dot }; 3]
            }
            "ShaderNodeVectorMath" if is("SCALE") => {
                let factor = self.input(node, 3)[0];
                a().map(|v| v * factor)
            }
            "ShaderNodeMath" => {
                // One operand: the second socket is there, and Blender does not read it.
                let (a, b) = (a()[0], b()[0]);
                let result = match () {
                    () if is("MULTIPLY") => a * b,
                    () if is("SUBTRACT") => a - b,
                    () if is("MULTIPLY_ADD") => a * b + c()[0],
                    () if is("ARCTAN2") => a.atan2(b),
                    () if is("ARCSINE") => a.asin(),
                    () if is("ADD") => a + b,
                    () if is("DIVIDE") => if b == 0.0 { 0.0 } else { a / b },
                    () if is("SQRT") => a.max(0.0).sqrt(),
                    () if is("POWER") => a.powf(b),
                    // Blender's logarithm of 0 is 0.
                    () if is("LOGARITHM") => if a > 0.0 { a.log(b) } else { 0.0 },
                    () if is("EXPONENT") => a.exp(),
                    () if is("FLOOR") => a.floor(),
                    () if is("FRACT") => a - a.floor(),
                    () if is("ROUND") => (a + 0.5).floor(),
                    () if is("ABSOLUTE") => a.abs(),
                    () if is("SIGN") => if a == 0.0 { 0.0 } else { a.signum() },
                    () if is("MINIMUM") => a.min(b),
                    () if is("MAXIMUM") => a.max(b),
                    () if is("LESS_THAN") => f64::from(a < b),
                    () if is("MODULO") => if b == 0.0 { 0.0 } else { a % b },
                    () if is("GREATER_THAN") => f64::from(a > b),
                    () if is("COMPARE") => f64::from((a - b).abs() <= c()[0]),
                    () if is("COSINE") => a.cos(),
                    () if is("SINE") => a.sin(),
                    () => panic!("node {}", data.name()),
                };
                // `use_clamp`.
                [if data.custom2 == 0 { result } else { result.clamp(0.0, 1.0) }; 3]
            }
            "ShaderNodeSeparateColor" if has_setting(data, "mode", "HSL") => [to_hsl(a())[output]; 3],
            "ShaderNodeCombineColor" => {
                assert!(has_setting(data, "mode", "HSL"));
                // A vector on a number is its mean.
                from_hsl([a, b, c].map(|value| value().iter().sum::<f64>() / 3.0))
            }
            "ShaderNodeSeparateXYZ" | "ShaderNodeSeparateColor" => [a()[output]; 3],
            "ShaderNodeCombineXYZ" => [a()[0], b()[0], c()[0]],
            "ShaderNodeTexImage" => {
                assert!(has_setting(data, "projection", "FLAT"));
                let filters = has_setting(data, "interpolation", "Linear");
                assert!(filters || has_setting(data, "interpolation", "Closest"));
                let repeats = has_setting(data, "extension", "REPEAT");
                assert!(repeats || has_setting(data, "extension", "EXTEND"));
                let name = if data.outputs().nth(output).unwrap().name == "Alpha" { format!("{} Alpha", data.label) } else { data.label.to_string() };
                let (_, picture) = self.pictures.iter().find(|(label, _)| *label == name).unwrap_or_else(|| panic!("no picture for {name}"));
                let [u, v, _] = a();
                if filters { picture.sample([u, v], repeats) } else { picture.texel([u, v]) }
            }
            "CompositorNodeMapUV" => {
                let (_, picture) = self.pictures.iter().find(|(label, _)| *label == data.label).unwrap();
                let [u, v, _] = b();
                picture.sample([u, v], false)
            }
            // A number that comes from the whole picture: the test works it out. Its outputs are the three values.
            "CompositorNodeLevels" => [self.known_number(&data.label)[output]; 3],
            "CompositorNodeNormalize" | "CompositorNodeBlur" => self.known_number(&data.label),
            idname => panic!("{idname}"),
        }
    }

    fn known_number(&self, label: &str) -> [f64; 3] {
        self.instance.iter().find(|(name, _)| *name == label).unwrap_or_else(|| panic!("no value for {label}")).1
    }
}

/// `rgb_to_hsl` and `hsl_to_rgb` of Cycles.
pub(crate) fn to_hsl(color: [f64; 3]) -> [f64; 3] {
    let [red, green, blue] = color;
    let (high, low) = (red.max(green).max(blue), red.min(green).min(blue));
    let (range, light) = (high - low, (high + low) / 2.0);
    if range == 0.0 {
        return [0.0, 0.0, light];
    }
    let saturation = if light > 0.5 { range / (2.0 - high - low) } else { range / (high + low) };
    let hue = if high == red {
        (green - blue) / range + if green < blue { 6.0 } else { 0.0 }
    } else if high == green {
        (blue - red) / range + 2.0
    } else {
        (red - green) / range + 4.0
    };
    [hue / 6.0, saturation, light]
}

pub(crate) fn from_hsl([hue, saturation, light]: [f64; 3]) -> [f64; 3] {
    let pure = [(hue * 6.0 - 3.0).abs() - 1.0, 2.0 - (hue * 6.0 - 2.0).abs(), 2.0 - (hue * 6.0 - 4.0).abs()];
    let chroma = (1.0 - (2.0 * light - 1.0).abs()) * saturation;
    pure.map(|part| (part.clamp(0.0, 1.0) - 0.5) * chroma + light)
}

/// The tangent, Blender's bitangent and the normal of the mesh at the point.
const MESH_AXES: [[f64; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// Three numbers from 0 to 1 that look random, the same ones for the same place.
fn white_noise(at: [f64; 3], w: f64) -> [f64; 3] {
    use std::hash::{DefaultHasher, Hash, Hasher};
    std::array::from_fn(|channel| {
        let mut hasher = DefaultHasher::new();
        (at.map(f64::to_bits), w.to_bits(), channel).hash(&mut hasher);
        hasher.finish() as f64 / u64::MAX as f64
    })
}

fn each(a: [f64; 3], b: [f64; 3], value: impl Fn(f64, f64) -> f64) -> [f64; 3] {
    std::array::from_fn(|axis| value(a[axis], b[axis]))
}

/// The addresses of the shell of the air, and of the body that an area belongs to.
const SHELL: u64 = 0xA1;
const BODY: u64 = 0xC1;
pub(crate) const AIR: GroundAir = GroundAir { light: "//light.exr", shell: SHELL, sun: [PI, 2.0 * PI, 3.0 * PI], sun_axes: [0xB1, 0xB2, 0xB3], inside: None, clouds: None };

fn body() -> (Library, NodeTree) {
    let mut library = Library::default();
    let ground = Ground::Rock { climate: "//c.exr", colors: ["//m0.exr", "//m1.exr"] };
    let tree = library.planet_tree(&mut PtrAlloc::new(0x1000), &PlanetSurface { ground, sea: None, reflectance: [0.03, 0.04, 0.05], air: AIR });
    (library, tree)
}

fn gas_giant() -> (Library, NodeTree) {
    let mut library = Library::default();
    let ground = Ground::Gas { clouds: "//clouds.exr", tint: "//tint.exr" };
    let tree = library.planet_tree(&mut PtrAlloc::new(0x1000), &PlanetSurface { ground, sea: None, reflectance: [0.03, 0.04, 0.05], air: AIR });
    (library, tree)
}

/// The place on the climate map in the game's own numbers: `v` goes down from the north pole.
fn game_uv(point: [f64; 3]) -> [f64; 2] {
    let (_, tree) = body();
    let reader = Reader::of_body(&tree, point, &[]);
    let [u, v, _] = reader.input(reader.node("Climate Map"), 0);
    [u, 1.0 - v]
}

/// The colour of the ground where the climate is `climate` everywhere.
fn color(climate: [f64; 2], first: &Picture, second: &Picture) -> [f64; 3] {
    let (_, tree) = body();
    let climate = Picture::one([climate[0], climate[1], 0.0]);
    let pictures = [("Climate Map", &climate), ("Colour Table Mip 0", first), ("Colour Table Mip 1", second)];
    let reader = Reader::of_body(&tree, [0.0, -1.0, 0.0], &pictures);
    reader.output((reader.node("Mip 0.5"), 0))
}

pub(crate) fn assert_near<const N: usize>(got: [f64; N], wanted: [f64; N]) {
    assert!(got.iter().zip(&wanted).all(|(a, b)| (a - b).abs() < 1e-6), "{got:?}, not {wanted:?}");
}

#[test]
fn each_axis_has_its_place_on_the_map() {
    assert_near(game_uv([-1.0, 0.0, 0.0]), [0.5, 0.5]);
    assert_near(game_uv([0.0, -1.0, 0.0]), [0.75, 0.5]);
    assert_near(game_uv([0.0, 1.0, 0.0]), [0.25, 0.5]);
    // 45 degrees east of -X and 30 degrees north, on a body of any radius.
    let (sin, cos) = (45f64.to_radians().sin(), 30f64.to_radians().cos());
    assert_near(game_uv([-295.0 * cos * sin, -295.0 * cos * sin, 295.0 * 0.5]), [0.625, 1.0 / 3.0]);
}

#[test]
fn the_poles_are_the_first_and_the_last_row() {
    for (z, row) in [(1.0, 0.0), (-1.0, 1.0)] {
        let [u, v] = game_uv([0.0, 0.0, z]);
        assert!(u.is_finite() && (v - row).abs() < 1e-6, "{u} {v}");
    }
}

#[test]
fn the_map_has_no_step_at_the_seam() {
    let [[west, _], [east, _]] = [1e-4, -1e-4].map(|y| game_uv([1.0, y, 0.0]));
    assert!((0.0..1e-4).contains(&west) && (1.0 - 1e-4..=1.0).contains(&east), "{west} {east}");
    // The last and the first column have other values. Both sides of the seam are half-way between.
    let climate = Picture { size: [4, 1], texels: vec![[0.2, 0.0, 0.0], [0.5; 3], [0.5; 3], [0.8, 0.0, 0.0]] };
    let (_, tree) = body();
    for y in [1e-6, -1e-6] {
        let pictures = [("Climate Map", &climate)];
        let reader = Reader::of_body(&tree, [1.0, y, 0.0], &pictures);
        assert!((reader.output((reader.node("Climate Map"), 0))[0] - 0.5).abs() < 1e-5);
    }
}

/// Mip 0: the column is in red, the row in green. Mip 1 is blue.
fn tables() -> [Picture; 2] {
    let first = (0..16).map(|i| [f64::from(i % 4), f64::from(i / 4), 0.0]).collect();
    let second = (0..4).map(|i| [0.0, 0.0, f64::from(i)]).collect();
    [Picture { size: [4, 4], texels: first }, Picture { size: [2, 2], texels: second }]
}

#[test]
fn the_colour_is_the_mean_of_two_filtered_mips() {
    let [first, second] = tables();
    // The centre of column 2, row 1 of mip 0: (2.5 / 4, 1.5 / 4). In mip 1 that is column 0.75,
    // row 0.25, and its texels are column + 2 * row.
    assert_near(color([0.625, 0.375], &first, &second), [1.0, 0.5, (0.75 + 0.5) / 2.0]);
    // Half-way between the columns 0 and 1, on row 3. In mip 1: column 0, row 1.
    assert_near(color([0.25, 0.875], &first, &second), [0.25, 1.5, 1.0]);
}

#[test]
fn the_edges_of_the_table_are_held() {
    let [first, second] = tables();
    assert_near(color([0.0, 0.0], &first, &second), [0.0, 0.0, 0.0]);
    assert_near(color([1.0, 0.0], &first, &second), [1.5, 0.0, 0.5]);
    assert_near(color([0.0, 1.0], &first, &second), [0.0, 1.5, 1.0]);
    assert_near(color([1.0, 1.0], &first, &second), [1.5, 1.5, 1.5]);
}

#[test]
fn the_images_have_linear_values() {
    let images = |library: Library| library.images().map(|image| (image.path.to_string(), image.color_space)).collect::<Vec<_>>();
    let wanted = |images: &[(&str, &'static str)]| images.iter().map(|(path, space)| (path.to_string(), *space)).collect::<Vec<_>>();
    assert_eq!(images(body().0), wanted(&[("//c.exr", "Non-Color"), ("//m0.exr", LINEAR), ("//m1.exr", LINEAR), ("//light.exr", LINEAR)]));
    assert_eq!(images(gas_giant().0), wanted(&[("//clouds.exr", "Non-Color"), ("//tint.exr", LINEAR), ("//light.exr", LINEAR)]));
}

#[test]
fn a_gas_giant_has_the_tint_at_the_green_of_its_clouds() {
    // The first row has the columns 0 to 3 in red. The rows below it do not count.
    let tint = Picture { size: [4, 2], texels: (0..8).map(|i| [f64::from(i % 4), 0.5, f64::from(i / 4)]).collect() };
    let (_, tree) = gas_giant();
    let color = |green: f64, point: [f64; 3]| {
        // The west half of the map has the value, the east half has 0.
        let clouds = Picture { size: [4, 1], texels: vec![[0.9, green, 0.7], [0.9, green, 0.7], [0.0; 3], [0.0; 3]] };
        let pictures = [("Cloud Map", &clouds), ("Tint Gradient", &tint)];
        let reader = Reader::of_body(&tree, point, &pictures);
        reader.input(reader.node("Sunlit Albedo"), 0)
    };
    let west = [0.0, 1.0, 0.0];
    // Column 1.5 and column 0.5 of the texel centres; both ends are held.
    for (green, red) in [(0.5, 1.5), (0.25, 0.5), (0.0, 0.0), (1.0, 3.0)] {
        assert_near(color(green, west), [red, 0.5, 0.0]);
    }
    assert_near(color(1.0, [0.0, -1.0, 0.0]), [0.0, 0.5, 0.0]);
}

#[test]
fn no_smoothness_is_full_roughness() {
    let (library, tree) = body();
    let lighting = tree.nodes().iter().position(|node| node.idname() == "ShaderNodeGroup").unwrap();
    let value = |name: &str| tree.node_ref(lighting).inputs().find(|socket| socket.name == name).unwrap().value;
    assert_eq!([value("Smoothness"), value("Alpha")], [SocketValue::Float(0.0), SocketValue::Float(1.0)]);
    assert_eq!(value("Reflectance"), SocketValue::Vector([0.03, 0.04, 0.05]));

    // In the group: `Roughness = 1 - Smoothness`.
    let group = &library.groups[library.group(SURFACE_GROUP).unwrap()].tree;
    let principled = group.nodes().iter().position(|node| node.name() == "Principled BSDF").unwrap();
    let (subtract, _) = group.source(group.input(principled, "Roughness").unwrap()).unwrap();
    assert!(has_setting(group.node_ref(subtract), "operation", "SUBTRACT"));
    assert_eq!(group.node_ref(subtract).inputs().next().unwrap().value, SocketValue::Float(1.0));
    let (node, output) = group.source((subtract, 1)).unwrap();
    assert_eq!(group.node_ref(node).outputs().nth(output).unwrap().name, "Smoothness");
}

/// The light on the ground comes from the bands 1 (sun) and 2 (sky) of the light image, by the height
/// of the sun: the third coordinate in the space of the shell, on a body of any size.
#[test]
fn the_ground_has_the_sun_through_the_air_and_the_sky() {
    let (_, tree) = body();
    let [width, lines] = AirLayout::LIGHT_SIZE;
    let light = |column: usize| 0.25 + 0.5 * AirLayout::sun_height(column);
    let texels = (0..width * lines).map(|texel| match texel / width / AirLayout::LIGHT_BAND {
        0 => [9.0; 3],
        1 => [light(texel % width), 0.5, 0.25],
        _ => [0.0, 0.1, light(texel % width)],
    });
    let light = Picture { size: [width, lines], texels: texels.collect() };
    let (climate, table) = (Picture::one([0.5, 0.5, 0.0]), Picture::one([0.2, 0.4, 0.8]));
    let pictures = [("Climate Map", &climate), ("Colour Table Mip 0", &table), ("Colour Table Mip 1", &table), ("Sun Through Air", &light), ("Sky Light", &light)];
    for column in [0, 40, 64, 100, width - 1] {
        let height = AirLayout::sun_height(column);
        let in_shell = [0.0, -(1.0 - height * height).sqrt(), height].map(|axis| 295.0 * axis);
        let reader = Reader { in_shell, ..Reader::of_body(&tree, [0.0, -295.0, 0.0], &pictures) };
        let value = 0.25 + 0.5 * height;
        assert_near(reader.output((reader.node("Sunlit Albedo"), 0)), [0.2 * value, 0.2, 0.2]);
        // Times the sun and over pi: 1, 2 and 3.
        assert_near(reader.output((reader.node("Sky On Ground"), 0)), [0.0, 0.08, 2.4 * value]);
    }
    let lighting = tree.nodes().iter().position(|node| node.idname() == "ShaderNodeGroup").unwrap();
    for (name, label) in [("Albedo", "Sunlit Albedo"), ("Emission", "Sky On Ground")] {
        let input = tree.node_ref(lighting).inputs().position(|socket| socket.name == name).unwrap();
        assert_eq!(tree.node_ref(tree.source((lighting, input)).unwrap().0).label, label);
    }
}

const COLORS: AreaColors = AreaColors { fades: GroundFades { middle: [0.5, 0.75], far: [0.5, 3.0] }, textures: None, cells: None };

#[test]
fn an_area_has_its_colours_by_the_distance_from_the_camera() {
    let surface = PlanetSurface { ground: Ground::Rock { climate: "//c.exr", colors: ["//m0.exr", "//m1.exr"] }, sea: None, reflectance: [0.03; 3], air: AIR };
    let mut library = Library::default();
    let tree = library.area_tree(&mut PtrAlloc::new(0x1000), &surface, &COLORS, BODY);
    // Close is red, middle is green and far is blue. Half-way to the middle one, a tenth or a twentieth of the way to the far one is done.
    for (view_distance, wanted) in [(0.0, [1.0, 0.0, 0.0]), (0.5, [1.0, 0.0, 0.0]), (0.625, [0.475, 0.475, 0.05]), (0.75, [0.0, 0.9, 0.1]), (1.75, [0.0, 0.5, 0.5]), (9.0, [0.0, 0.0, 1.0])] {
        let reader = Reader { near_color: [0.0, 0.0, 1.0, 1.0], close_colors: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]], view_distance, ..Reader::of_body(&tree, [f64::NAN; 3], &[]) };
        assert_near(reader.output((reader.node("Colour At Distance"), 0)), wanted);
    }
}

/// The mesh of an area is not around the centre of the body: its own coordinates do not count.
#[test]
fn an_area_goes_over_from_its_own_colour_to_that_of_the_body() {
    let sea = crate::Sea {
        height: "//height.exr", height_size: [4, 2], level: 0.25,
        look: SeaLook::Water(crate::Water { shore: [0.1; 3], deep: [0.2; 3], full_depth: 0.1 }),
    };
    let surface = PlanetSurface {
        ground: Ground::Rock { climate: "//c.exr", colors: ["//m0.exr", "//m1.exr"] }, sea: Some(sea), reflectance: [0.03; 3], air: AIR,
    };
    let mut library = Library::default();
    let tree = library.area_tree(&mut PtrAlloc::new(0x1000), &surface, &COLORS, BODY);
    assert!(library.images().all(|image| image.path != "//height.exr"), "the mesh has the height");
    let (climate, table) = (Picture::one([0.5, 0.5, 0.0]), Picture::one([0.2, 0.4, 0.8]));
    let pictures = [("Climate Map", &climate), ("Colour Table Mip 0", &table), ("Colour Table Mip 1", &table)];
    let at = |alpha: f64, height: f64| Reader {
        in_body: [-295.0, 0.0, 0.0], near_color: [1.0, 0.8, 0.0, alpha], close_colors: [[0.0; 3]; 2], view_distance: 9.0, height, ..Reader::of_body(&tree, [f64::NAN; 3], &pictures)
    };
    for (alpha, wanted) in [(1.0, [1.0, 0.8, 0.0]), (0.0, [0.2, 0.4, 0.8]), (0.25, [0.4, 0.5, 0.6])] {
        let reader = at(alpha, 0.5);
        assert_near(reader.input(reader.node("Sunlit Albedo"), 0), wanted);
        let [u, v, _] = reader.input(reader.node("Climate Map"), 0);
        assert_near([u, v], [0.5, 0.5]);
    }
    for (height, is_sea, depth) in [(0.26, 0.0, -0.1), (0.24, 1.0, 0.1), (0.1, 1.0, 1.0)] {
        let reader = at(1.0, height);
        assert_near([reader.output((reader.node("Is Sea"), 0))[0], reader.output((reader.node("Depth Share"), 0))[0]], [is_sea, depth]);
    }
}
