//! How the clouds of a planet follow the active camera, with Geometry Nodes and no add-on: [`cloud_dome_group`] is a small ball around it,
//! and [`cloud_camera_group`] puts its place and the size of that ball on a shell, where the material reads it ([`crate::planet_clouds_way`]).
//!
//! Both work for a camera with keyframes and for a change of the camera by markers (WOR-5000).

use starbreaker_blend::node_tree::{NodeGroup, SocketRef, SocketValue, TreeKind};
use starbreaker_blend::PtrAlloc;

use crate::builder::{Builder, Setting};

/// The modifier of the dome, and that of a shell which knows the camera.
pub const CLOUD_DOME_MODIFIER: &str = "StarBreaker Cloud Dome";
pub const CLOUD_CAMERA_MODIFIER: &str = "StarBreaker Cloud Camera";
/// The place of the active camera in the world, as an attribute of the one instance of the shell.
pub(crate) const CLOUD_CAMERA: &str = "starbreaker_cloud_camera";
/// The radius of the dome, as another one.
pub(crate) const CLOUD_DOME: &str = "starbreaker_cloud_dome";

/// The smallest radius of the dome, in units of the scene, which are kilometres. Chosen, not game data: an object nearer than that has no cloud in front of it, and 20 m of
/// cloud are almost clear (WOR-5000).
pub(crate) const DOME_RADIUS: f64 = 0.02;
/// The dome is at least this many times as far away as the clip start of the camera, which Cycles measures along the axis of the camera: a ray starts
/// there and must still be in the dome. 2 is enough for a ray that is 60 degrees from the axis.
const CLIP_STARTS: f64 = 2.0;
/// All faces are then at more than 0.99 of the radius.
const DOME_SUBDIVISIONS: i32 = 4;

const GEOMETRY: (&str, SocketValue) = ("Geometry", SocketValue::Geometry);

/// A ball around the active camera with the `material`, for an object with an empty mesh.
pub fn cloud_dome_group(ptrs: &mut PtrAlloc, material: u64) -> NodeGroup {
    let mut group = NodeGroup::new(ptrs, CLOUD_DOME_MODIFIER, &[], &[GEOMETRY]);
    group.kind = TreeKind::Geometry;
    let output = group.output_node(ptrs, [800.0, 0.0]);
    let mut builder = Builder { ptrs, tree: &mut group.tree };
    let ball = builder.add("GeometryNodeMeshIcoSphere");
    builder.tree.node_mut(ball).location = [200.0, 150.0];
    set(&mut builder, ball, "Subdivisions", SocketValue::Int(DOME_SUBDIVISIONS));
    let [camera, radius] = camera_place(&mut builder, "RELATIVE");
    builder.link(radius, builder.input(ball, "Radius"));
    let moved = builder.add("GeometryNodeSetPosition");
    builder.tree.node_mut(moved).location = [400.0, 0.0];
    builder.link(builder.output(ball, "Mesh"), builder.input(moved, "Geometry"));
    builder.link(camera, builder.input(moved, "Offset"));
    let painted = builder.add("GeometryNodeSetMaterial");
    builder.tree.node_mut(painted).location = [600.0, 0.0];
    set(&mut builder, painted, "Material", SocketValue::Material(material));
    builder.link(builder.output(moved, "Geometry"), builder.input(painted, "Geometry"));
    builder.link(builder.output(painted, "Geometry"), (output, 0));
    group
}

/// The mesh of the object as one instance with the attributes [`CLOUD_CAMERA`] and [`CLOUD_DOME`]. Blender does not make the mesh again when the camera moves.
pub fn cloud_camera_group(ptrs: &mut PtrAlloc) -> NodeGroup {
    let mut group = NodeGroup::new(ptrs, CLOUD_CAMERA_MODIFIER, &[GEOMETRY], &[GEOMETRY]);
    group.kind = TreeKind::Geometry;
    let input = group.input_node(ptrs, [0.0, 150.0]);
    let output = group.output_node(ptrs, [800.0, 0.0]);
    let mut builder = Builder { ptrs, tree: &mut group.tree };
    let instance = builder.add("GeometryNodeGeometryToInstance");
    builder.tree.node_mut(instance).location = [200.0, 150.0];
    builder.link((input, 0), builder.input(instance, "Geometry"));
    let [camera, radius] = camera_place(&mut builder, "ORIGINAL");
    let mut geometry = builder.output(instance, "Instances");
    let values = [(CLOUD_CAMERA, "FLOAT_VECTOR", SocketValue::Vector([0.0; 3]), camera), (CLOUD_DOME, "FLOAT", SocketValue::Float(0.0), radius)];
    for (column, (name, data_type, kind, value)) in (2u8..).zip(values) {
        let store = builder.labelled("GeometryNodeStoreNamedAttribute", name);
        builder.set(store, "data_type", Setting::Text(data_type));
        builder.set(store, "domain", Setting::Text("INSTANCE"));
        set(&mut builder, store, "Name", SocketValue::Text(name));
        let input = builder.input(store, "Value");
        let node = builder.tree.node_mut(store);
        node.location = [200.0 * f32::from(column), 0.0];
        node.retype_input(input.1, kind);
        builder.link(geometry, builder.input(store, "Geometry"));
        builder.link(value, input);
        geometry = builder.output(store, "Geometry");
    }
    builder.link(geometry, (output, 0));
    group
}

fn set(builder: &mut Builder, node: usize, name: &str, value: SocketValue) {
    let socket = builder.input(node, name);
    builder.tree.set_input(socket, value).expect("node_catalogue.json has the types of the sockets");
}

/// The place of the active camera, in the `space` of an Object Info node, and the radius of its dome.
fn camera_place(builder: &mut Builder, space: &str) -> [SocketRef; 2] {
    let camera = builder.add("GeometryNodeInputActiveCamera");
    builder.tree.node_mut(camera).location = [-400.0, -150.0];
    let place = builder.add("GeometryNodeObjectInfo");
    builder.tree.node_mut(place).location = [200.0, -150.0];
    builder.set(place, "transform_space", Setting::Text(space));
    builder.link((camera, 0), builder.input(place, "Object"));
    let lens = builder.add("GeometryNodeCameraInfo");
    builder.tree.node_mut(lens).location = [-200.0, 150.0];
    builder.link((camera, 0), builder.input(lens, "Camera"));
    let clip = builder.output(lens, "Clip Start");
    let clip = builder.number("MULTIPLY", &[clip.into(), CLIP_STARTS.into()], "");
    builder.tree.node_mut(clip.0).location = [0.0, 150.0];
    let radius = builder.number("MAXIMUM", &[clip.into(), DOME_RADIUS.into()], "Radius Of Dome");
    builder.tree.node_mut(radius.0).location = [0.0, 0.0];
    [builder.output(place, "Location"), radius]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::has_setting;

    fn has_link(group: &NodeGroup, from: &str, output: &str, to: &str, input: &str) -> bool {
        let nodes = group.tree.nodes();
        nodes.iter().enumerate().filter(|(_, node)| node.idname() == to).any(|(index, node)| {
            let socket = node.inputs().position(|socket| socket.name == input).unwrap();
            group.tree.source((index, socket)).is_some_and(|(source, socket)| nodes[source].idname() == from && nodes[source].outputs().nth(socket).unwrap().name == output)
        })
    }

    fn value(group: &NodeGroup, idname: &str, input: &str) -> SocketValue {
        let node = group.tree.nodes().iter().find(|node| node.idname() == idname).unwrap();
        node.inputs().find(|socket| socket.name == input).unwrap().value
    }

    fn space<'g>(group: &'g NodeGroup) -> &'g str {
        let node = group.tree.nodes().iter().find(|node| node.idname() == "GeometryNodeObjectInfo").unwrap();
        ["RELATIVE", "ORIGINAL"].into_iter().find(|space| has_setting(node, "transform_space", space)).unwrap()
    }

    /// A ray starts at the clip start: with a fixed dome the 55 m of the camera of an area of 4 km would be outside it. The script has a clip start of 0.1 m.
    fn assert_grows_with_the_clip_start(group: &NodeGroup) {
        assert!(has_link(group, "GeometryNodeInputActiveCamera", "Active Camera", "GeometryNodeCameraInfo", "Camera"));
        let nodes = group.tree.nodes();
        let of = |operation: &str| nodes.iter().position(|node| node.idname() == "ShaderNodeMath" && has_setting(node, "operation", operation)).unwrap();
        let (times, largest) = (of("MULTIPLY"), of("MAXIMUM"));
        let (lens, output) = group.tree.source((times, 0)).unwrap();
        assert_eq!(nodes[lens].outputs().nth(output).unwrap().name, "Clip Start");
        assert_eq!(group.tree.source((largest, 0)), Some((times, 0)));
        assert_eq!([times, largest].map(|node| nodes[node].inputs().nth(1).unwrap().value), [SocketValue::Float(2.0), SocketValue::Float(0.02)]);
    }

    /// The chain of `dome` in the script of WOR-5000.
    #[test]
    fn the_dome_is_a_ball_at_the_active_camera() {
        let group = cloud_dome_group(&mut PtrAlloc::new(0x1000), 0x77);
        for (from, output, to, input) in [
            ("GeometryNodeInputActiveCamera", "Active Camera", "GeometryNodeObjectInfo", "Object"),
            ("ShaderNodeMath", "Value", "GeometryNodeMeshIcoSphere", "Radius"),
            ("GeometryNodeMeshIcoSphere", "Mesh", "GeometryNodeSetPosition", "Geometry"),
            ("GeometryNodeObjectInfo", "Location", "GeometryNodeSetPosition", "Offset"),
            ("GeometryNodeSetPosition", "Geometry", "GeometryNodeSetMaterial", "Geometry"),
            ("GeometryNodeSetMaterial", "Geometry", "NodeGroupOutput", "Geometry"),
        ] {
            assert!(has_link(&group, from, output, to, input), "{from} {output} to {to} {input}");
        }
        assert_eq!(space(&group), "RELATIVE");
        assert_grows_with_the_clip_start(&group);
        assert_eq!(value(&group, "GeometryNodeMeshIcoSphere", "Subdivisions"), SocketValue::Int(4));
        assert_eq!(value(&group, "GeometryNodeSetMaterial", "Material"), SocketValue::Material(0x77));
    }

    /// The chain of `know_camera` in the script of WOR-5000.
    #[test]
    fn the_shell_is_an_instance_that_knows_the_camera() {
        let group = cloud_camera_group(&mut PtrAlloc::new(0x1000));
        for (from, output, to, input) in [
            ("NodeGroupInput", "Geometry", "GeometryNodeGeometryToInstance", "Geometry"),
            ("GeometryNodeGeometryToInstance", "Instances", "GeometryNodeStoreNamedAttribute", "Geometry"),
            ("GeometryNodeInputActiveCamera", "Active Camera", "GeometryNodeObjectInfo", "Object"),
            ("GeometryNodeObjectInfo", "Location", "GeometryNodeStoreNamedAttribute", "Value"),
            ("GeometryNodeStoreNamedAttribute", "Geometry", "GeometryNodeStoreNamedAttribute", "Geometry"),
            ("ShaderNodeMath", "Value", "GeometryNodeStoreNamedAttribute", "Value"),
            ("GeometryNodeStoreNamedAttribute", "Geometry", "NodeGroupOutput", "Geometry"),
        ] {
            assert!(has_link(&group, from, output, to, input), "{from} {output} to {to} {input}");
        }
        assert_eq!(space(&group), "ORIGINAL");
        assert_grows_with_the_clip_start(&group);
        let stored: Vec<_> = group.tree.nodes().iter().filter(|node| node.idname() == "GeometryNodeStoreNamedAttribute").map(|node| {
            assert!(has_setting(node, "domain", "INSTANCE"));
            let name = node.inputs().find(|socket| socket.name == "Name").unwrap().value;
            (name, ["FLOAT_VECTOR", "FLOAT"].into_iter().find(|kind| has_setting(node, "data_type", kind)).unwrap())
        }).collect();
        assert_eq!(stored, [(SocketValue::Text("starbreaker_cloud_camera"), "FLOAT_VECTOR"), (SocketValue::Text("starbreaker_cloud_dome"), "FLOAT")]);
    }
}
