//! Many placed objects as the points of one mesh: [`write_points`] writes the points with the [`PointValue`]s that the
//! materials of the models read, and
//! [`placed_objects_group`] is the node group of the modifier that puts a model on each point.
//!
//! A point has the position, the rotation, the size and the number of its model. The nodes choose only how detailed the model
//! is, by the distance from the camera (`model_levels.rs`), and [`SIMPLER_FAR_AWAY`] turns that off. A model is a
//! child of one collection. `Collection Info` sorts the children by name, with a number in the name as a number, so the
//! caller starts the names with the number of the model.
//!
//! On a planet with air, each instance also gets where the centre of the planet and the sun are. The haze in its material needs
//! them (`object_air.rs`). They come from an object of the scene, so the haze follows when the sun turns.
//!
//! The viewport shows a box for each object, the render shows the model: a view of a million trees is slow (WOR-4696).

use starbreaker_blend::node_tree::{NodeGroup, SocketValue, TreeKind};
use starbreaker_blend::{NodesModifier, PtrAlloc, ATTR_DOMAIN_POINT, ATTR_TYPE_FLOAT, ATTR_TYPE_FLOAT3, ATTR_TYPE_INT, ATTR_TYPE_QUATERNION};

use crate::builder::{Builder, Setting};
use crate::emit::object_value_attribute;
use crate::mesh_data::{write_attributes, Attribute};
use crate::mesh_object::new_mesh;
use crate::model_levels::{shown_model, PointFields};
use crate::object_air::{AIR_CENTER, TO_SUN};

/// The name of the modifier and of its node group.
pub const PLACED_OBJECTS_MODIFIER: &str = "StarBreaker Placed Objects";
/// The input of the modifier that lets far objects show simpler models, and its identifier.
const SIMPLER_FAR_AWAY: &str = "Simpler Models Far Away";
const SIMPLER_FAR_AWAY_ID: &str = "Socket_1";
/// The point attributes: the rotation (w, x, y, z), the size as a factor, and the number of the model.
const ROTATION: &str = "starbreaker_rotation";
const SIZE: &str = "starbreaker_size";
const MODEL: &str = "starbreaker_model";

/// One placed object.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub position: [f32; 3],
    /// A unit quaternion: w, x, y, z.
    pub rotation: [f32; 4],
    pub size: f32,
    pub model: i32,
}

/// A value of the object of the shader graph contract ([`object_value_attribute`]), with one entry for each point.
#[derive(Debug, Clone, PartialEq)]
pub struct PointValue {
    pub name: &'static str,
    pub values: PointValues,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PointValues {
    Numbers(Vec<f32>),
    Vectors(Vec<[f32; 3]>),
}

/// Write a mesh of points, with no edge and no face, at `ptr`.
pub fn write_points(ptrs: &mut PtrAlloc, out: &mut Vec<u8>, ptr: u64, name: &str, points: &[Point], values: &[PointValue]) {
    fn column<const N: usize>(points: &[Point], of: impl Fn(&Point) -> [[u8; 4]; N]) -> Vec<u8> {
        points.iter().flat_map(|point| of(point).into_iter().flatten()).collect()
    }
    let attribute = |name, data_type, data| Attribute { name, data_type, domain: ATTR_DOMAIN_POINT, count: points.len(), data };
    let names: Vec<String> = values.iter().map(|value| object_value_attribute(value.name)).collect();
    let mut attributes = vec![
        attribute("position", ATTR_TYPE_FLOAT3, column(points, |point| point.position.map(f32::to_le_bytes))),
        attribute(ROTATION, ATTR_TYPE_QUATERNION, column(points, |point| point.rotation.map(f32::to_le_bytes))),
        attribute(SIZE, ATTR_TYPE_FLOAT, column(points, |point| [point.size.to_le_bytes()])),
        attribute(MODEL, ATTR_TYPE_INT, column(points, |point| [point.model.to_le_bytes()])),
    ];
    for (name, value) in names.iter().zip(values) {
        let (data_type, count, data) = match &value.values {
            PointValues::Numbers(numbers) => (ATTR_TYPE_FLOAT, numbers.len(), numbers.iter().flat_map(|number| number.to_le_bytes()).collect()),
            PointValues::Vectors(vectors) => (ATTR_TYPE_FLOAT3, vectors.len(), vectors.iter().flatten().flat_map(|number| number.to_le_bytes()).collect()),
        };
        assert_eq!(count, points.len(), "{name} has a value for each point");
        attributes.push(attribute(name.as_str(), data_type, data));
    }
    write_point_mesh(ptrs, out, ptr, name, &attributes);
}

/// Write a mesh of points with these attributes, which have one value for each point.
pub(crate) fn write_point_mesh(ptrs: &mut PtrAlloc, out: &mut Vec<u8>, ptr: u64, name: &str, attributes: &[Attribute]) {
    let attributes_ptr = ptrs.alloc();
    new_mesh()
        .text("id.name", &format!("ME{name}"))
        .i32("totvert", i32::try_from(attributes[0].count).expect("Blender counts the points of a mesh in 32 bits"))
        .ptr("attribute_storage.dna_attributes", attributes_ptr)
        .i32("attribute_storage.dna_attributes_num", attributes.len() as i32)
        .write(out, b"ME\0\0", ptr);
    write_attributes(ptrs, out, attributes_ptr, attributes, Vec::new());
}

/// A modifier with the `group` of [`placed_objects_group`], and with simpler models for far objects.
pub fn placed_objects_modifier(ptrs: &mut PtrAlloc, group: &NodeGroup) -> NodesModifier {
    NodesModifier::with_switch(ptrs, group.ptr(), SIMPLER_FAR_AWAY_ID, true)
}

/// The group that puts a child of the collection at the address `models` on each point. `levels` is the address of the object
/// that shows the mesh of [`crate::write_model_levels`]. `air_shell` is the address of the shell
/// around the air of the planet: its origin is the centre, and its +Z points to the sun. `None`: the objects have no haze.
pub fn placed_objects_group(ptrs: &mut PtrAlloc, models: u64, levels: u64, air_shell: Option<u64>) -> NodeGroup {
    let geometry = ("Geometry", SocketValue::Geometry);
    let mut group = NodeGroup::new(ptrs, PLACED_OBJECTS_MODIFIER, &[geometry, (SIMPLER_FAR_AWAY, SocketValue::Bool(true))], &[geometry]);
    group.kind = TreeKind::Geometry;
    let input = group.input_node(ptrs, [600.0, 200.0]);
    let output = group.output_node(ptrs, [1400.0, 0.0]);
    let mut builder = Builder { ptrs, tree: &mut group.tree };
    let set = |builder: &mut Builder, node: usize, name: &str, value: SocketValue| {
        let socket = builder.input(node, name);
        builder.tree.set_input(socket, value).expect("node_catalogue.json has the types of the sockets");
    };

    // The children keep their own transforms: a model can have more than one object.
    let children = builder.add("GeometryNodeCollectionInfo");
    set(&mut builder, children, "Collection", SocketValue::Collection(models));
    set(&mut builder, children, "Separate Children", SocketValue::Bool(true));
    let model = builder.output(children, "Instances");
    let boxes = builder.add("GeometryNodeBoundBox");
    builder.tree.node_mut(boxes).location = [200.0, -150.0];
    builder.link(model, builder.input(boxes, "Geometry"));
    let in_view = builder.add("GeometryNodeIsViewport");
    builder.tree.node_mut(in_view).location = [200.0, 100.0];
    let shown = builder.add("GeometryNodeSwitch");
    builder.set(shown, "input_type", Setting::Text("GEOMETRY"));
    let [choice, off, on] = ["Switch", "False", "True"].map(|name| builder.input(shown, name));
    let node = builder.tree.node_mut(shown);
    node.location = [400.0, 0.0];
    node.retype_input(off.1, SocketValue::Geometry);
    node.retype_input(on.1, SocketValue::Geometry);
    node.retype_output(0, SocketValue::Geometry);
    builder.link((in_view, 0), choice);
    builder.link(model, off);
    builder.link(builder.output(boxes, "Bounding Box"), on);

    let instances = builder.add("GeometryNodeInstanceOnPoints");
    builder.tree.node_mut(instances).location = [800.0, 0.0];
    set(&mut builder, instances, "Pick Instance", SocketValue::Bool(true));
    builder.link((input, 0), builder.input(instances, "Points"));
    builder.link((shown, 0), builder.input(instances, "Instance"));
    let attributes = [
        (MODEL, "INT", SocketValue::Int(0), "Instance Index"),
        (ROTATION, "QUATERNION", SocketValue::Rotation([0.0; 3]), "Rotation"),
        (SIZE, "FLOAT", SocketValue::Float(0.0), "Scale"),
    ];
    let [model, rotation, size] = std::array::from_fn(|row| {
        let (name, data_type, value, _) = attributes[row];
        let read = builder.add("GeometryNodeInputNamedAttribute");
        builder.set(read, "data_type", Setting::Text(data_type));
        set(&mut builder, read, "Name", SocketValue::Text(name));
        let number = builder.output(read, "Attribute");
        let node = builder.tree.node_mut(read);
        node.location = [600.0, -150.0 * (row + 1) as f32];
        node.retype_output(number.1, value);
        number
    });
    let shown = shown_model(&mut builder, levels, (input, 1), PointFields { model, rotation, size });
    for (value, (.., socket)) in [shown, rotation, size].into_iter().zip(attributes) {
        builder.link(value, builder.input(instances, socket));
    }
    let mut placed = (instances, 0);
    if let Some(shell) = air_shell {
        let object = builder.add("GeometryNodeObjectInfo");
        builder.tree.node_mut(object).location = [800.0, -300.0];
        set(&mut builder, object, "Object", SocketValue::Object(shell));
        let turned = builder.labelled("FunctionNodeRotateVector", "To Sun");
        builder.tree.node_mut(turned).location = [1000.0, -400.0];
        set(&mut builder, turned, "Vector", SocketValue::Vector([0.0, 0.0, 1.0]));
        builder.link(builder.output(object, "Rotation"), builder.input(turned, "Rotation"));
        let values = [(AIR_CENTER, builder.output(object, "Location")), (TO_SUN, builder.output(turned, "Vector"))];
        for (column, (name, value)) in (1u8..).zip(values) {
            let store = builder.labelled("GeometryNodeStoreNamedAttribute", name);
            builder.set(store, "data_type", Setting::Text("FLOAT_VECTOR"));
            builder.set(store, "domain", Setting::Text("INSTANCE"));
            set(&mut builder, store, "Name", SocketValue::Text(name));
            let input = builder.input(store, "Value");
            let node = builder.tree.node_mut(store);
            node.location = [800.0 + 200.0 * f32::from(column), 0.0];
            node.retype_input(input.1, SocketValue::Vector([0.0; 3]));
            builder.link(value, input);
            builder.link(placed, builder.input(store, "Geometry"));
            placed = (store, 0);
        }
    }
    builder.link(placed, (output, 0));
    group
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::has_setting;
    use crate::mesh_object::{SceneObject, Shows};
    use starbreaker_blend::dna::layout;
    use starbreaker_blend::reader::{cstr, f32_at, i16_at, i32_at, ptr_at, BlendFile};
    use starbreaker_blend::BLEND_MAGIC;

    #[test]
    fn a_point_has_its_position_rotation_size_and_model() {
        let points = [
            Point { position: [1.0, 2.0, 3.0], rotation: [1.0, 0.0, 0.0, 0.0], size: 0.5, model: 0 },
            Point { position: [-4.0, 5.0, 6.0], rotation: [0.5, 0.5, -0.5, 0.5], size: 1.25, model: 7 },
        ];
        let mut out = BLEND_MAGIC.to_vec();
        let values = [
            PointValue { name: "cover_falloff", values: PointValues::Numbers(vec![0.25, 0.5]) },
            PointValue { name: "ground_color", values: PointValues::Vectors(vec![[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]]) },
        ];
        write_points(&mut PtrAlloc::new(0x1000), &mut out, 0x99, "things", &points, &values);
        let file = BlendFile::parse(&out).unwrap();
        let mesh = file.ids(b"ME").next().unwrap();
        let count = |field: &str| i32_at(mesh.data, layout("Mesh").offset(field));
        assert_eq!(["totvert", "totedge", "totpoly", "totloop"].map(count), [2, 0, 0, 0]);
        assert_eq!(ptr_at(mesh.data, layout("Mesh").offset("poly_offset_indices")), 0, "a mesh with no face has no list of them");

        let heads = file.block(ptr_at(mesh.data, layout("Mesh").offset("attribute_storage.dna_attributes"))).unwrap();
        let data = |ptr: u64| file.block(ptr).unwrap().data;
        let read: Vec<_> = heads.data.chunks(layout("Attribute").size).map(|head| {
            let (name, array) = (data(ptr_at(head, 0)), data(ptr_at(head, 16)));
            assert_eq!((head[10], ptr_at(array, 16)), (ATTR_DOMAIN_POINT, 2));
            (cstr(name, 0, name.len()), i16_at(head, 8), data(ptr_at(array, 0)))
        }).collect();
        let floats = |data: &[u8]| (0..data.len() / 4).map(|index| f32_at(data, 4 * index)).collect::<Vec<_>>();
        assert_eq!(read.iter().map(|(name, kind, _)| (*name, *kind)).collect::<Vec<_>>(), [
            ("position", 7), (ROTATION, 11), (SIZE, 5), (MODEL, 3), ("starbreaker_cover_falloff", 5), ("starbreaker_ground_color", 7),
        ]);
        assert_eq!(floats(read[0].2), [1.0, 2.0, 3.0, -4.0, 5.0, 6.0]);
        assert_eq!(floats(read[1].2), [1.0, 0.0, 0.0, 0.0, 0.5, 0.5, -0.5, 0.5]);
        assert_eq!(floats(read[2].2), [0.5, 1.25]);
        assert_eq!([0, 4].map(|at| i32_at(read[3].2, at)), [0, 7]);
        assert_eq!([floats(read[4].2), floats(read[5].2)], [vec![0.25, 0.5], vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0]]);
    }

    #[test]
    fn the_modifier_puts_the_picked_model_on_each_point_and_a_box_in_the_view() {
        let mut ptrs = PtrAlloc::new(0x1000);
        let group = placed_objects_group(&mut ptrs, 0x77, 0x88, None);
        let tree = &group.tree;
        let node = |idname: &str| tree.nodes().iter().position(|node| node.idname() == idname).unwrap();
        let (instances, shown) = (node("GeometryNodeInstanceOnPoints"), node("GeometryNodeSwitch"));
        let source = |to: usize, socket: &str| tree.source(tree.input(to, socket).unwrap()).unwrap().0;
        let children = node("GeometryNodeCollectionInfo");
        let value = |node: usize, socket: &str| tree.node_ref(node).inputs().nth(tree.input(node, socket).unwrap().1).unwrap().value;
        assert_eq!(value(children, "Collection"), SocketValue::Collection(0x77));
        assert_eq!(["Separate Children", "Reset Children"].map(|socket| value(children, socket)), [SocketValue::Bool(true), SocketValue::Bool(false)]);
        assert_eq!(value(instances, "Pick Instance"), SocketValue::Bool(true));
        assert_eq!([source(instances, "Instance"), source(shown, "Switch")], [shown, node("GeometryNodeIsViewport")]);
        assert_eq!([source(shown, "False"), source(shown, "True")], [children, node("GeometryNodeBoundBox")]);
        let picked = source(instances, "Instance Index");
        for (to, socket, name) in [(picked, "False", MODEL), (instances, "Rotation", ROTATION), (instances, "Scale", SIZE)] {
            assert_eq!(value(source(to, socket), "Name"), SocketValue::Text(name));
        }
        let table = tree.nodes().iter().position(|node| node.label == "Model Levels").unwrap();
        assert_eq!(value(table, "Object"), SocketValue::Object(0x88));
        let switch = group.inputs().nth(1).unwrap();
        assert_eq!((&*switch.identifier, &*switch.name, switch.value), (SIMPLER_FAR_AWAY_ID, SIMPLER_FAR_AWAY, SocketValue::Bool(true)));
        assert!(tree.nodes().iter().all(|node| !node.idname().contains("Random") && !node.idname().contains("Distribute")));
        assert!(tree.nodes().iter().all(|node| node.idname() != "GeometryNodeStoreNamedAttribute"), "no air");

        let modifier = placed_objects_modifier(&mut ptrs, &group);
        let object = SceneObject {
            name: "things", shows: Shows::Modified { ptr: 0x99, name: PLACED_OBJECTS_MODIFIER, modifier }, parent: 0, location: [0.0; 3],
            rotation: [0.0; 3], scale: [1.0; 3], turns_with: 0, hidden_from: 0, index: 0, wire: false, properties: Vec::new(), followers: Vec::new(),
        };
        let mut out = BLEND_MAGIC.to_vec();
        object.write(&mut ptrs, &mut out);
        group.write(&mut out).unwrap();
        let file = BlendFile::parse(&out).unwrap();
        let object = file.ids(b"OB").next().unwrap();
        assert_eq!(ptr_at(object.data, layout("Object").offset("data")), 0x99);
        let [stored] = file.list(object.data, layout("Object").offset("modifiers"))[..] else { panic!("one modifier") };
        assert_eq!(ptr_at(stored.data, layout("NodesModifierData").offset("node_group")), file.ids(b"NT").next().unwrap().old_ptr);
        // The value of the switch is a property of the modifier with the identifier of the input.
        let root = file.block(ptr_at(stored.data, layout("NodesModifierData").offset("settings.properties"))).unwrap();
        let [property] = file.list(root.data, layout("IDProperty").offset("data.group"))[..] else { panic!("one property") };
        let name = layout("IDProperty").offset("name");
        assert_eq!((cstr(property.data, name, 64), i32_at(property.data, layout("IDProperty").offset("data.val"))), (SIMPLER_FAR_AWAY_ID, 1));
    }

    /// The two are attributes of the instances, after the points have become instances: a point would need them a second time.
    #[test]
    fn each_instance_gets_where_the_planet_and_the_sun_are() {
        let group = placed_objects_group(&mut PtrAlloc::new(0x1000), 0x77, 0x88, Some(0x55));
        let tree = &group.tree;
        let source = |to: usize, socket: &str| tree.source(tree.input(to, socket).unwrap()).unwrap();
        let value = |node: usize, socket: &str| tree.node_ref(node).inputs().nth(tree.input(node, socket).unwrap().1).unwrap().value;
        let end = tree.nodes().iter().position(|node| node.idname() == "NodeGroupOutput").unwrap();
        let sun = tree.source((end, 0)).unwrap().0;
        let center = source(sun, "Geometry").0;
        assert_eq!(tree.node_ref(source(center, "Geometry").0).idname(), "GeometryNodeInstanceOnPoints");
        assert_eq!([center, sun].map(|node| value(node, "Name")), [AIR_CENTER, TO_SUN].map(SocketValue::Text));
        for node in [center, sun] {
            assert!(has_setting(tree.node_ref(node), "data_type", "FLOAT_VECTOR") && has_setting(tree.node_ref(node), "domain", "INSTANCE"));
        }
        // The sun is on +Z of the shell, and the planet at its origin, both in the axes of the scene.
        let (shell, location) = source(center, "Value");
        assert_eq!((value(shell, "Object"), &*tree.node_ref(shell).outputs().nth(location).unwrap().name), (SocketValue::Object(0x55), "Location"));
        assert!(has_setting(tree.node_ref(shell), "transform_space", "ORIGINAL"));
        let (turned, _) = source(sun, "Value");
        assert_eq!((value(turned, "Vector"), source(turned, "Rotation")), (SocketValue::Vector([0.0, 0.0, 1.0]), tree.output(shell, "Rotation").unwrap()));
    }
}
