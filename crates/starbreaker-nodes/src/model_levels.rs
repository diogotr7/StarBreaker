//! The simpler models that the game shows for an object far from the camera: [`write_model_levels`] writes the table of
//! [`ModelLevels`] as the points of a mesh, one for each model, and [`shown_model`] adds the nodes that pick a model for each
//! placed object.
//!
//! The nodes read the active camera of the scene, so the models follow when it moves, turns its lens or has an animation.
//! No distance from the camera is stored. All lengths are in the units of the points object: `Object Info` gives the place of
//! the camera in its axes.
//!
//! The rule is that of the game (WOR-4923): a level starts at a distance that grows with the size of the object and with the
//! zoom of the camera, 1 / tan(half of the vertical angle of view). That is the number in column 2, row 2 of the projection matrix.
//! A camera with no perspective, or none at all, has a 1 in column 4, row 4: all objects then show the full model.

use starbreaker_blend::node_tree::{SocketRef, SocketValue};
use starbreaker_blend::{PtrAlloc, ATTR_DOMAIN_POINT, ATTR_TYPE_FLOAT, ATTR_TYPE_FLOAT3, ATTR_TYPE_INT};

use crate::builder::{Builder, Constant, Operand, Setting};
use crate::mesh_data::Attribute;
use crate::placed_objects::write_point_mesh;

/// The most simpler levels of a model. No model of a planet has more (727 files, WOR-4924).
pub const MOST_LEVELS: usize = 5;
/// The attributes of the table. The first is the number of level 1 in the list of the models; the next levels follow it.
const FIRST: &str = "starbreaker_first_level";
const FROM: [&str; MOST_LEVELS] =
    ["starbreaker_level_1_from", "starbreaker_level_2_from", "starbreaker_level_3_from", "starbreaker_level_4_from", "starbreaker_level_5_from"];
const CENTER: &str = "starbreaker_box_center";
const HALF: &str = "starbreaker_box_half";
const RADIUS: &str = "starbreaker_radius";

/// The simpler levels of one model. [`Self::default`] has none.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelLevels {
    /// The number of level 1 in the list of the models. The next levels follow it.
    pub first: i32,
    /// Where each level starts: the distance from the camera for an object of size 1 and a zoom of 1. At most [`MOST_LEVELS`].
    pub from: Vec<f32>,
    /// The distance counts from this box in the axes of the model, turned and scaled with the object: from the box around it
    /// in the axes of the points. With a `half` of 0 it is a point.
    pub center: [f32; 3],
    pub half: [f32; 3],
    /// The distance is less by this much, times the size of the object.
    pub radius: f32,
}

/// Write the table at `ptr`: a mesh with a point for each model.
pub fn write_model_levels(ptrs: &mut PtrAlloc, out: &mut Vec<u8>, ptr: u64, name: &str, models: &[ModelLevels]) {
    let attribute = |name, data_type, data| Attribute { name, data_type, domain: ATTR_DOMAIN_POINT, count: models.len(), data };
    let numbers = |of: &dyn Fn(&ModelLevels) -> f32| models.iter().flat_map(|model| of(model).to_le_bytes()).collect::<Vec<u8>>();
    let vectors = |of: &dyn Fn(&ModelLevels) -> [f32; 3]| models.iter().flat_map(of).flat_map(f32::to_le_bytes).collect::<Vec<u8>>();
    let mut attributes = vec![
        attribute("position", ATTR_TYPE_FLOAT3, vectors(&|_| [0.0; 3])),
        attribute(FIRST, ATTR_TYPE_INT, models.iter().flat_map(|model| model.first.to_le_bytes()).collect()),
        attribute(CENTER, ATTR_TYPE_FLOAT3, vectors(&|model| model.center)),
        attribute(HALF, ATTR_TYPE_FLOAT3, vectors(&|model| model.half)),
        attribute(RADIUS, ATTR_TYPE_FLOAT, numbers(&|model| model.radius)),
    ];
    for (level, name) in FROM.into_iter().enumerate() {
        // No distance is as far as infinity: a level that is not there never starts.
        attributes.push(attribute(name, ATTR_TYPE_FLOAT, numbers(&|model| model.from.get(level).copied().unwrap_or(f32::INFINITY))));
    }
    assert!(models.iter().all(|model| model.from.len() <= MOST_LEVELS), "the caller checks the number of levels");
    write_point_mesh(ptrs, out, ptr, name, &attributes);
}

/// What the nodes read of each point.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PointFields {
    pub model: SocketRef,
    pub rotation: SocketRef,
    pub size: SocketRef,
}

/// Add the nodes that give the number of the model that each point shows. `table` is the address of the object with the mesh of
/// [`write_model_levels`]. With `is_on` false each point shows its full model.
pub(crate) fn shown_model(builder: &mut Builder, table: u64, is_on: SocketRef, point: PointFields) -> SocketRef {
    let first_node = builder.tree.nodes().len();
    let set = |builder: &mut Builder, node: usize, name: &str, value: SocketValue| {
        let socket = builder.input(node, name);
        builder.tree.set_input(socket, value).expect("node_catalogue.json has the types of the sockets");
    };

    let camera = builder.add("GeometryNodeInputActiveCamera");
    let place = builder.add("GeometryNodeObjectInfo");
    builder.set(place, "transform_space", Setting::Text("RELATIVE"));
    builder.link((camera, 0), builder.input(place, "Object"));
    let camera_place = builder.output(place, "Location");
    let lens = builder.add("GeometryNodeCameraInfo");
    builder.link((camera, 0), builder.input(lens, "Camera"));
    let matrix = builder.add("FunctionNodeSeparateMatrix");
    builder.link(builder.output(lens, "Projection Matrix"), builder.input(matrix, "Matrix"));
    let zoom = builder.output(matrix, "Column 2 Row 2");
    let is_flat = builder.output(matrix, "Column 4 Row 4");

    let rows = builder.labelled("GeometryNodeObjectInfo", "Model Levels");
    set(builder, rows, "Object", SocketValue::Object(table));
    let rows = builder.output(rows, "Geometry");
    let of_model = |builder: &mut Builder, name: &'static str, data_type: &str, value: SocketValue| {
        let read = builder.labelled("GeometryNodeInputNamedAttribute", name);
        builder.set(read, "data_type", Setting::Text(data_type));
        set(builder, read, "Name", SocketValue::Text(name));
        let read_value = builder.output(read, "Attribute");
        builder.tree.node_mut(read).retype_output(read_value.1, value);
        let sample = builder.labelled("GeometryNodeSampleIndex", name);
        builder.set(sample, "data_type", Setting::Text(data_type));
        let [input, output] = [builder.input(sample, "Value"), builder.output(sample, "Value")];
        let node = builder.tree.node_mut(sample);
        node.retype_input(input.1, value);
        node.retype_output(output.1, value);
        builder.link(rows, builder.input(sample, "Geometry"));
        builder.link(read_value, input);
        builder.link(point.model, builder.input(sample, "Index"));
        output
    };
    let turned = |builder: &mut Builder, vector: SocketRef, text: &str| {
        let node = builder.labelled("FunctionNodeRotateVector", text);
        builder.link(vector, builder.input(node, "Vector"));
        builder.link(point.rotation, builder.input(node, "Rotation"));
        builder.output(node, "Vector")
    };
    let socket = Operand::Socket;
    let zero = SocketValue::Vector([0.0; 3]);

    // From the camera to the box around the turned box.
    let position = builder.add("GeometryNodeInputPosition");
    let center = of_model(builder, CENTER, "FLOAT_VECTOR", zero);
    let center = turned(builder, center, "Center");
    let center = builder.scaled(socket(center), socket(point.size), "Center");
    let center = builder.vector("ADD", &[socket(center), socket((position, 0))], "Center");
    let away = builder.vector("SUBTRACT", &[socket(camera_place), socket(center)], "Camera From Center");
    let away = builder.vector("ABSOLUTE", &[socket(away)], "Camera From Center");
    let half = of_model(builder, HALF, "FLOAT_VECTOR", zero);
    let [x, y, z] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|axis| {
        let side = builder.vector("MULTIPLY", &[socket(half), Operand::Constant(Constant::Vector(axis))], "Half Of A Side");
        let side = turned(builder, side, "Half Of A Side");
        builder.vector("ABSOLUTE", &[socket(side)], "Half Of A Side")
    });
    let reach = builder.vector("ADD", &[socket(x), socket(y)], "Half Of The Box");
    let reach = builder.vector("ADD", &[socket(reach), socket(z)], "Half Of The Box");
    let reach = builder.scaled(socket(reach), socket(point.size), "Half Of The Box");
    let outside = builder.vector("SUBTRACT", &[socket(away), socket(reach)], "Outside The Box");
    let outside = builder.vector("MAXIMUM", &[socket(outside), Operand::Constant(Constant::Float(0.0))], "Outside The Box");
    let distance = builder.labelled("ShaderNodeVectorMath", "Distance");
    builder.set(distance, "operation", Setting::Text("LENGTH"));
    builder.use_sockets(distance, &[0], &[1]);
    builder.link(outside, (distance, 0));

    // As the distance of an object of size 1 with a zoom of 1.
    let distance = builder.number("DIVIDE", &[socket((distance, 1)), socket(point.size)], "Distance At Size 1");
    let radius = of_model(builder, RADIUS, "FLOAT", SocketValue::Float(0.0));
    let distance = builder.number("SUBTRACT", &[socket(distance), socket(radius)], "Distance At Size 1");
    let distance = builder.number("DIVIDE", &[socket(distance), socket(zoom)], "Distance At Zoom 1");

    // The level is how many of them have started.
    let started = FROM.map(|name| {
        let from = of_model(builder, name, "FLOAT", SocketValue::Float(0.0));
        builder.number("GREATER_THAN", &[socket(distance), socket(from)], "Has Started")
    });
    let level = started.into_iter().reduce(|sum, one| builder.number("ADD", &[socket(sum), socket(one)], "Level")).expect("a model can have levels");
    let has_depth = builder.number("LESS_THAN", &[socket(is_flat), Operand::Constant(Constant::Float(0.5))], "Has Perspective");
    let level = builder.number("MULTIPLY", &[socket(level), socket(has_depth)], "Level");
    let level = builder.number("MULTIPLY", &[socket(level), socket(is_on)], "Level");

    let first = of_model(builder, FIRST, "INT", SocketValue::Int(0));
    let simpler = builder.number("ADD", &[socket(first), socket(level)], "Simpler Model");
    let simpler = builder.number("SUBTRACT", &[socket(simpler), Operand::Constant(Constant::Float(1.0))], "Simpler Model");
    let shown = builder.labelled("GeometryNodeSwitch", "Shown Model");
    builder.set(shown, "input_type", Setting::Text("INT"));
    let [choice, full, other] = ["Switch", "False", "True"].map(|name| builder.input(shown, name));
    let node = builder.tree.node_mut(shown);
    node.retype_input(full.1, SocketValue::Int(0));
    node.retype_input(other.1, SocketValue::Int(0));
    node.retype_output(0, SocketValue::Int(0));
    // A number over 0 is true.
    builder.link(level, choice);
    builder.link(point.model, full);
    builder.link(simpler, other);

    // In columns below the other nodes, in the order they were made.
    for (place, node) in (first_node..builder.tree.nodes().len()).enumerate() {
        builder.tree.node_mut(node).location = [-2400.0 + 180.0 * (place / 8) as f32, -700.0 - 200.0 * (place % 8) as f32];
    }
    (shown, 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use starbreaker_blend::dna::layout;
    use starbreaker_blend::reader::{cstr, f32_at, i32_at, ptr_at, BlendFile};
    use starbreaker_blend::BLEND_MAGIC;

    /// What the nodes do with the table is checked in Blender: `starbreaker-3d/tests/data/placed_objects_roundtrip.py`.
    #[test]
    fn a_level_that_a_model_does_not_have_never_starts() {
        let models = [
            ModelLevels { first: 9, from: vec![10.0, 20.0], center: [1.0, 2.0, 3.0], half: [4.0, 5.0, 6.0], radius: 0.5 },
            ModelLevels::default(),
        ];
        let mut out = BLEND_MAGIC.to_vec();
        write_model_levels(&mut PtrAlloc::new(0x1000), &mut out, 0x99, "levels", &models);
        let file = BlendFile::parse(&out).unwrap();
        let mesh = file.ids(b"ME").next().unwrap();
        let heads = file.block(ptr_at(mesh.data, layout("Mesh").offset("attribute_storage.dna_attributes"))).unwrap();
        let data = |ptr: u64| file.block(ptr).unwrap().data;
        let of = |wanted: &str| {
            let head = heads.data.chunks(layout("Attribute").size).find(|head| cstr(data(ptr_at(head, 0)), 0, 64.min(data(ptr_at(head, 0)).len())) == wanted);
            data(ptr_at(data(ptr_at(head.unwrap(), 16)), 0))
        };
        let floats = |name: &str| of(name).chunks(4).map(|value| f32_at(value, 0)).collect::<Vec<_>>();
        let never = f32::INFINITY;
        assert_eq!([0, 4].map(|at| i32_at(of(FIRST), at)), [9, 0]);
        assert_eq!(FROM.map(floats), [[10.0, never], [20.0, never], [never; 2], [never; 2], [never; 2]]);
        assert_eq!([floats(CENTER), floats(HALF)], [[1.0, 2.0, 3.0, 0.0, 0.0, 0.0], [4.0, 5.0, 6.0, 0.0, 0.0, 0.0]]);
        assert_eq!(floats(RADIUS), [0.5, 0.0]);
    }
}
