//! The materials of a probe box and of lit fog give the light of the ones that the old add-on made, and
//! they give it at each place of the ship (WOR-4289).
//!
//! `blender_addon/tests/test_probe_materials_blender.py` at the tag `last-material-builder` wrote
//! `fixtures/probe_materials.json` with Blender 5.1. Its probe has the same values as this file. Those
//! materials hold places in the world, so they are right only at the place [`Frame`] of the export. The nodes
//! are not the same: [`Graph::value`] runs both graphs, by the operations of Blender.

use std::collections::HashMap;

use serde_json::Value;
use starbreaker_blend::node_tree::{NodeTree, SocketValue};
use starbreaker_blend::PtrAlloc;
use starbreaker_nodes::{fog_tree, has_setting, probe_tree, AmbientLight, BoxProbe, FogLight, FogMedium, FogProbe, FogShape, ProbeFrame};

type V3 = [f64; 3];

const IMAGES: [&str; 4] = ["near small", "near large", "far small", "far large"];
const OPERATIONS: [&str; 14] = [
    "ADD", "SUBTRACT", "MULTIPLY", "DIVIDE", "MULTIPLY_ADD", "MAXIMUM", "LESS_THAN", "GREATER_THAN", "ABSOLUTE", "DOT_PRODUCT", "LENGTH",
    "NORMALIZE", "SCALE", "MINIMUM",
];

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn zip(a: V3, b: V3, f: impl Fn(f64, f64) -> f64) -> V3 {
    [0, 1, 2].map(|axis| f(a[axis], b[axis]))
}

fn turn(rows: [V3; 3], v: V3) -> V3 {
    rows.map(|row| dot(row, v))
}

/// The rows of `Rz * Ry * Rx`.
fn euler([x, y, z]: V3) -> [V3; 3] {
    let ((sx, cx), (sy, cy), (sz, cz)) = (x.sin_cos(), y.sin_cos(), z.sin_cos());
    [
        [cz * cy, cz * sy * sx - sz * cx, cz * sy * cx + sz * sx],
        [sz * cy, sz * sy * sx + cz * cx, sz * sy * cx - cz * sx],
        [-sy, cy * sx, cy * cx],
    ]
}

/// Where an object is.
#[derive(Clone, Copy)]
struct Frame {
    turn: [V3; 3],
    place: V3,
    size: V3,
}

impl Frame {
    fn new(angles: V3, place: V3, size: V3) -> Self {
        Self { turn: euler(angles), place, size }
    }

    fn point(&self, v: V3) -> V3 {
        zip(turn(self.turn, zip(v, self.size, |a, b| a * b)), self.place, |a, b| a + b)
    }

    fn vector_back(&self, v: V3) -> V3 {
        zip([0, 1, 2].map(|axis| dot([0, 1, 2].map(|row| self.turn[row][axis]), v)), self.size, |a, b| a / b)
    }

    fn point_back(&self, v: V3) -> V3 {
        self.vector_back(zip(v, self.place, |a, b| a - b))
    }

    /// This frame below `parent`, which has one size for all axes.
    fn below(&self, parent: &Self) -> Self {
        let columns = [0, 1, 2].map(|axis| turn(parent.turn, [0, 1, 2].map(|row| self.turn[row][axis])));
        Self {
            turn: [0, 1, 2].map(|row| columns.map(|column| column[row])),
            place: parent.point(self.place),
            size: zip(self.size, parent.size, |a, b| a * b),
        }
    }

    fn rows(&self) -> [[f32; 4]; 3] {
        [0, 1, 2].map(|row| {
            let [x, y, z] = [0, 1, 2].map(|axis| (self.turn[row][axis] * self.size[axis]) as f32);
            [x, y, z, self.place[row] as f32]
        })
    }
}

/// Where the user puts the ship. The last one also makes it larger.
fn moves() -> [Frame; 4] {
    [
        Frame::new([0.0; 3], [0.0; 3], [1.0; 3]),
        Frame::new([0.0; 3], [30.0, -4.0, 2.0], [1.0; 3]),
        Frame::new([0.4, -1.1, 2.0], [-7.0, 90.0, 3.0], [1.0; 3]),
        Frame::new([0.4, -1.1, 2.0], [-7.0, 90.0, 3.0], [2.0; 3]),
    ]
}

/// What the renderer knows at a point: `object` has the material, a ray of `length` came along `ray` to `position`.
struct Shading {
    object: Frame,
    position: V3,
    ray: V3,
    length: f64,
    glossy: f64,
}

struct Row {
    kind: String,
    settings: HashMap<String, String>,
    image: Option<String>,
    inputs: HashMap<String, V3>,
}

/// The nodes by name, and where each linked input gets its value.
struct Graph {
    nodes: HashMap<String, Row>,
    links: HashMap<(String, String), (String, String)>,
}

fn vector(value: &Value) -> V3 {
    let number = |value: &Value| value.as_f64().unwrap_or(0.0);
    value.as_array().map_or([number(value); 3], |parts| [0, 1, 2].map(|axis| number(&parts[axis])))
}

impl Graph {
    fn recorded(name: &str) -> Self {
        let golden: Value = serde_json::from_str(include_str!("fixtures/probe_materials.json")).unwrap();
        let text = |value: &Value| value.as_str().map_or_else(|| value.to_string(), str::to_string);
        let row = |row: &Value| {
            let settings = row["settings"].as_object().unwrap().iter().map(|(name, value)| (name.clone(), text(value))).collect();
            let inputs = row["inputs"].as_array().unwrap().iter().map(|input| (text(&input[0]), vector(&input[2]))).collect();
            (text(&row["name"]), Row { kind: text(&row["type"]), settings, image: row["image"].as_str().map(str::to_string), inputs })
        };
        let links = golden[name]["links"].as_array().unwrap().iter().map(|link| ((text(&link[2]), text(&link[3])), (text(&link[0]), text(&link[1]))));
        Self { nodes: golden[name]["nodes"].as_array().unwrap().iter().map(row).collect(), links: links.collect() }
    }

    fn made(tree: &NodeTree) -> Self {
        assert_eq!(tree.write_embedded(&mut Vec::new(), 0x10, 0x20), Ok(()));
        let nodes = tree.nodes().iter().map(|node| {
            let choices: &[(&str, &[&str])] = match node.idname() {
                "ShaderNodeMath" | "ShaderNodeVectorMath" => &[("operation", &OPERATIONS)],
                "ShaderNodeVectorTransform" => &[("vector_type", &["POINT", "VECTOR"]), ("convert_from", &["WORLD"]), ("convert_to", &["OBJECT"])],
                "ShaderNodeMapping" => &[("vector_type", &["POINT", "VECTOR"])],
                "ShaderNodeTexEnvironment" => &[("interpolation", &["Linear"]), ("projection", &["EQUIRECTANGULAR"])],
                "ShaderNodeMapRange" => &[("interpolation_type", &["SMOOTHSTEP"])],
                _ => &[],
            };
            let mut settings: HashMap<_, _> = choices
                .iter()
                .map(|(setting, values)| {
                    let value = values.iter().find(|value| has_setting(node, setting, value));
                    (setting.to_string(), value.unwrap_or_else(|| panic!("{}: {setting}", node.name())).to_string())
                })
                .collect();
            settings.insert("use_clamp".into(), (node.idname() == "ShaderNodeMath" && node.custom2 != 0).to_string());
            let value = |value: SocketValue| match value {
                SocketValue::Float(v) => [v.into(); 3],
                SocketValue::Vector(v) => v.map(f64::from),
                SocketValue::Color([r, g, b, _]) => [r, g, b].map(f64::from),
                _ => [0.0; 3],
            };
            let row = Row {
                kind: node.idname().to_string(),
                settings,
                image: (node.id_ptr != 0).then(|| IMAGES[node.id_ptr as usize - 1].to_string()),
                inputs: node.inputs().map(|socket| (socket.identifier.to_string(), value(socket.value))).collect(),
            };
            (node.name().to_string(), row)
        });
        let links = tree.links().map(|((from, output), (to, input))| {
            let (from, to) = (tree.node_ref(from), tree.node_ref(to));
            let ends = [from.outputs().nth(output).unwrap().identifier.to_string(), to.inputs().nth(input).unwrap().identifier.to_string()];
            let [output, input] = ends;
            ((to.name().to_string(), input), (from.name().to_string(), output))
        });
        Self { nodes: nodes.collect(), links: links.collect() }
    }

    fn input(&self, node: &str, input: &str, at: &Shading) -> V3 {
        match self.links.get(&(node.to_string(), input.to_string())) {
            Some((from, output)) => self.value(from, output, at),
            None => self.nodes[node].inputs[input],
        }
    }

    /// The value of an input of the only node of this type.
    fn end(&self, kind: &str, input: &str, at: &Shading) -> V3 {
        let (name, _) = self.nodes.iter().find(|(_, row)| row.kind == kind).unwrap();
        self.input(name, input, at)
    }

    fn value(&self, name: &str, output: &str, at: &Shading) -> V3 {
        let row = &self.nodes[name];
        let setting = |setting: &str| row.settings[setting].as_str();
        let input = |input: &str| self.input(name, input, at);
        match row.kind.as_str() {
            "ShaderNodeNewGeometry" if output == "Position" => at.position,
            "ShaderNodeNewGeometry" if output == "Incoming" => at.ray.map(|part| -part),
            "ShaderNodeLightPath" if output == "Ray Length" => [at.length; 3],
            "ShaderNodeLightPath" if output == "Is Glossy Ray" => [at.glossy; 3],
            "ShaderNodeTexCoord" if output == "Object" => at.object.point_back(at.position),
            "ShaderNodeVectorTransform" => {
                assert_eq!((setting("convert_from"), setting("convert_to")), ("WORLD", "OBJECT"));
                if setting("vector_type") == "POINT" { at.object.point_back(input("Vector")) } else { at.object.vector_back(input("Vector")) }
            }
            "ShaderNodeMapping" => {
                let turned = turn(euler(input("Rotation")), zip(input("Vector"), input("Scale"), |a, b| a * b));
                if setting("vector_type") == "POINT" { zip(turned, input("Location"), |a, b| a + b) } else { turned }
            }
            "ShaderNodeSeparateXYZ" => [input("Vector")[["X", "Y", "Z"].iter().position(|axis| *axis == output).unwrap()]; 3],
            "ShaderNodeCombineXYZ" => ["X", "Y", "Z"].map(|axis| input(axis)[0]),
            // No picture: another colour for each direction, whose length does not count, and each image.
            "ShaderNodeTexEnvironment" => {
                let direction = input("Vector");
                let length = dot(direction, direction).sqrt();
                let image = IMAGES.iter().position(|image| Some(*image) == row.image.as_deref()).unwrap() as f64;
                direction.map(|part| 2.0 + image + part / length)
            }
            "ShaderNodeMapRange" => input("Value").map(|t| t * t * (3.0 - 2.0 * t)),
            "ShaderNodeMath" => {
                let [a, b, c] = ["Value", "Value_001", "Value_002"].map(|name| input(name)[0]);
                let result = match setting("operation") {
                    "ADD" => a + b,
                    "SUBTRACT" => a - b,
                    "MULTIPLY" => a * b,
                    "DIVIDE" => a / b,
                    "MULTIPLY_ADD" => a * b + c,
                    "MAXIMUM" => a.max(b),
                    "LESS_THAN" => f64::from(a < b),
                    "GREATER_THAN" => f64::from(a > b),
                    other => panic!("{other}"),
                };
                [if setting("use_clamp") == "true" { result.clamp(0.0, 1.0) } else { result }; 3]
            }
            "ShaderNodeVectorMath" => {
                let [a, b, c] = ["Vector", "Vector_001", "Vector_002"].map(input);
                match setting("operation") {
                    "ADD" => zip(a, b, |a, b| a + b),
                    "SUBTRACT" => zip(a, b, |a, b| a - b),
                    "MULTIPLY" => zip(a, b, |a, b| a * b),
                    "MULTIPLY_ADD" => zip(zip(a, b, |a, b| a * b), c, |a, b| a + b),
                    "ABSOLUTE" => a.map(f64::abs),
                    "SCALE" => a.map(|part| part * input("Scale")[0]),
                    "NORMALIZE" => a.map(|part| part / dot(a, a).sqrt()),
                    "DOT_PRODUCT" => [dot(a, b); 3],
                    "LENGTH" => [dot(a, a).sqrt(); 3],
                    other => panic!("{other}"),
                }
            }
            other => panic!("{other}: {output}"),
        }
    }
}

/// At each place of the ship the `ends` of `made` have the value of the recorded material at the place of the export.
/// `points` are in the space of the export, `home` is the object in it.
fn check(name: &str, made: &NodeTree, home: Frame, points: &[V3], ends: &[(&str, &str)]) {
    let (recorded, made) = (Graph::recorded(name), Graph::made(made));
    let mut seen = Vec::new();
    for (number, ship) in moves().iter().enumerate() {
        for (point, glossy) in points.iter().zip([0.0, 1.0].into_iter().cycle()) {
            let ray = [2.0 / 3.0, -1.0 / 3.0, 2.0 / 3.0];
            let at = |ship: &Frame| Shading {
                object: home.below(ship), position: ship.point(*point), ray: turn(ship.turn, ray), length: 0.75 * ship.size[0], glossy,
            };
            for (kind, input) in ends {
                let (made, wanted) = (made.end(kind, input, &at(ship)), recorded.end(kind, input, &at(&moves()[0])));
                let is_near = made.iter().zip(wanted).all(|(made, wanted)| (made - wanted).abs() < 1e-4);
                assert!(is_near, "{name}, place {number}, {point:?}, {input}: {made:?} is not {wanted:?}");
                seen.push(wanted);
            }
        }
    }
    assert!(seen.iter().any(|value| value[0] > 0.01), "{name} has light");
}

/// An Ambient light at a place of the export.
fn light(position: V3) -> AmbientLight {
    AmbientLight { position, radius: 5.0, color: [1.5, 0.5, 1.0] }
}

const LIGHT: V3 = [1.0, 2.0, 3.0];

#[test]
fn a_probe_box_has_its_light_at_each_place() {
    let own = BoxProbe {
        frame: None, half: [1.0, 2.0, 4.0], falloff_max: 0.25, color: [1.0, 0.5, 0.25], intensity: 2.0, specular_multiplier: 0.5,
        diffuse_image: 1, specular_image: 2,
    };
    let frame = Some(ProbeFrame { location: [1.0, -2.0, 0.5], rotation: [0.1, 0.2, 0.3] });
    let other = BoxProbe { frame, falloff_max: 0.0, intensity: 3.0, diffuse_image: 3, specular_image: 4, ..own.clone() };
    let home = Frame::new([0.3, 0.2, -0.7], [0.5, 1.0, 1.5], [1.0; 3]);
    // In the box and out of it, with a ray of `check` that starts there.
    let points = [[0.2, 0.3, 0.4], [-0.3, 1.0, -1.0], [0.1, 1.5, 0.5], [5.0, 0.0, 0.0]].map(|point| {
        zip(home.point(point), [0.5, -0.25, 0.5], |origin, step| origin + step)
    });
    let tree = probe_tree(&mut PtrAlloc::new(0x1000), &[other, own], &[light(home.point_back(LIGHT))]);
    check("box", &tree, home, &points, &[("ShaderNodeMixShader", "Fac"), ("ShaderNodeEmission", "Color")]);
}

#[test]
fn lit_fog_has_its_light_at_each_place() {
    let probe = |image| FogProbe {
        to_box: [[1.0, 0.0, 0.0, 0.5], [0.0, 0.0, 2.0, -1.0], [0.0, -4.0, 0.0, 0.25]],
        to_cube: [[1.0, 0.0, 0.0], [0.0, 0.0, 2.0], [0.0, -4.0, 0.0]],
        image, color: [1.0, 0.5, 0.25], intensity: 2.0,
    };
    let soft = FogMedium { density: 0.1, offset: 0.25, inv_soft_edge: Some(1.6), noise_offset: 0.5 };
    let hard = FogMedium { inv_soft_edge: None, ..soft };
    let color = [0.25, 0.5, 1.0];
    let ptrs = &mut PtrAlloc::new(0x1000);
    let home = Frame::new([0.3, 0.2, -0.7], [-0.4, 0.1, 0.5], [0.5, 1.0, 2.0]);
    let points = [[-0.3, 0.05, 0.6], [-0.6, 0.1, 0.4], [-0.45, 0.0, 0.5], [3.0, 0.0, 0.0]];
    let ends = ["Density", "Emission Color", "Emission Strength"].map(|input| ("ShaderNodeVolumePrincipled", input));
    let (both, one) = ([probe(1), probe(3)], [probe(1)]);
    let tree = fog_tree(ptrs, FogShape::Ellipsoid, color, &soft, Some(FogLight { place: home.rows(), probes: &both, ambient: &[light(LIGHT)] }));
    check("fog", &tree, home, &points, &ends);
    let tree = fog_tree(ptrs, FogShape::Box, color, &hard, Some(FogLight { place: home.rows(), probes: &one, ambient: &[] }));
    check("hard fog", &tree, home, &points, &ends);
}

/// Of the recorded materials the light stays where the ship was: the fault of WOR-4289, which the check must see.
#[test]
fn the_recorded_light_does_not_go_with_the_ship() {
    let recorded = Graph::recorded("hard fog");
    let home = Frame::new([0.0; 3], [0.0; 3], [1.0; 3]);
    let [_, moved, ..] = moves();
    let at = |ship: &Frame| Shading { object: home.below(ship), position: ship.point([-0.3, 0.05, 0.6]), ray: [0.0, 0.0, 1.0], length: 1.0, glossy: 0.0 };
    let [here, there] = [home, moved].map(|ship| recorded.end("ShaderNodeVolumePrincipled", "Emission Color", &at(&ship)));
    assert!(here[0] > 0.01 && there == [0.0; 3], "{here:?} {there:?}");
}
