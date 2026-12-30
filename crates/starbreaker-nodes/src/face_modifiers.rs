//! The node groups of the modifiers that change faces. Two work by the slot of the face: [`nodraw_faces_group`]
//! deletes the faces that the game does not draw, and [`glass_panes_group`] moves the panes of a window
//! apart. They are the ports of `_delete_group` in the add-on's `importer/nodraw_faces.py` and of
//! `_offset_group` in `importer/glass_panes.py`, which have the reasons (WOR-3495, WOR-3667).
//!
//! The exporter finds the slots (`starbreaker-3d`, `blend_assembly/face_modifiers.rs`). Objects with the same slots
//! share one group: the add-on looks for it by its name.
//!
//! [`zones_group`] works by the zone of the face: it deletes the faces that other worn items cover. It is the port of
//! `_zone_group` in the add-on's `character/armour_scene.py`; `starbreaker-3d` has the zones (`worn_outfit.rs`).

use starbreaker_blend::node_tree::{NodeGroup, SocketRef, SocketValue, TreeKind};
use starbreaker_blend::projected_decals::GLASS_PANE_OFFSET;
use starbreaker_blend::PtrAlloc;

use crate::builder::{Builder, Setting};

/// The names of the modifiers, and the starts of the names of their groups.
pub const NODRAW_FACES_MODIFIER: &str = "StarBreaker NoDraw Faces";
pub const GLASS_PANES_MODIFIER: &str = "StarBreaker Glass Panes";
pub const ZONES_MODIFIER: &str = "StarBreaker Zones";
/// The face attribute with the zone of each face (`face_zones.rs` in `starbreaker-3d`).
const ZONE_ATTRIBUTE: &str = "starbreaker_zone";

/// The group with the name of the modifier and the slots.
fn new_group(ptrs: &mut PtrAlloc, modifier: &str, slots: &[u32]) -> NodeGroup {
    let slots: Vec<_> = slots.iter().map(u32::to_string).collect();
    let geometry = [("Geometry", SocketValue::Geometry)];
    let mut group = NodeGroup::new(ptrs, &format!("{modifier} {}", slots.join(",")), &geometry, &geometry);
    group.kind = TreeKind::Geometry;
    group
}

/// A node that compares a number of a face with `value`.
fn is_equal(builder: &mut Builder, number: SocketRef, value: i32, location: [f32; 2]) -> SocketRef {
    let compare = builder.add("FunctionNodeCompare");
    builder.set(compare, "data_type", Setting::Text("INT"));
    builder.set(compare, "operation", Setting::Text("EQUAL"));
    let [a, b] = ["A_INT", "B_INT"].map(|name| builder.input(compare, name));
    builder.use_sockets(compare, &[a.1, b.1], &[0]);
    builder.tree.set_input(b, SocketValue::Int(value)).expect("node_catalogue.json has the types of the sockets");
    builder.tree.node_mut(compare).location = location;
    builder.link(number, a);
    (compare, 0)
}

/// The group that deletes the faces of `slots`.
pub fn nodraw_faces_group(ptrs: &mut PtrAlloc, slots: &[u32]) -> NodeGroup {
    let mut group = new_group(ptrs, NODRAW_FACES_MODIFIER, slots);
    let input = group.input_node(ptrs, [0.0; 2]);
    let mut builder = Builder { ptrs, tree: &mut group.tree };
    let material_index = (builder.add("GeometryNodeInputMaterialIndex"), 0);
    let mut geometry = (input, 0);
    for (row, &slot) in (1u16..).zip(slots) {
        let x = 200.0 * f32::from(row);
        let is_removed = is_equal(&mut builder, material_index, slot as i32, [x, -200.0]);
        let delete = builder.add("GeometryNodeDeleteGeometry");
        builder.set(delete, "domain", Setting::Text("FACE"));
        builder.tree.node_mut(delete).location = [x, 0.0];
        builder.link(geometry, builder.input(delete, "Geometry"));
        builder.link(is_removed, builder.input(delete, "Selection"));
        geometry = builder.output(delete, "Geometry");
    }
    let output = group.output_node(ptrs, [200.0 * (slots.len() + 1) as f32, 0.0]);
    group.tree.link(ptrs, geometry, (output, 0));
    group
}

/// The group that moves the faces of `slots` along their normals. `slots` has at least one.
pub fn glass_panes_group(ptrs: &mut PtrAlloc, slots: &[u32]) -> NodeGroup {
    let mut group = new_group(ptrs, GLASS_PANES_MODIFIER, slots);
    let mut builder = Builder { ptrs, tree: &mut group.tree };
    let material_index = (builder.add("GeometryNodeInputMaterialIndex"), 0);
    let mut selected = None;
    for (row, &slot) in (1u16..).zip(slots) {
        let y = -200.0 * f32::from(row);
        let is_pane = is_equal(&mut builder, material_index, slot as i32, [200.0, y]);
        selected = Some(match selected {
            None => is_pane,
            Some(others) => {
                let either = builder.add("FunctionNodeBooleanMath");
                builder.set(either, "operation", Setting::Text("OR"));
                builder.tree.node_mut(either).location = [400.0, y];
                builder.link(others, (either, 0));
                builder.link(is_pane, (either, 1));
                (either, 0)
            }
        });
    }
    let on_faces = builder.add("GeometryNodeFieldOnDomain");
    builder.set(on_faces, "data_type", Setting::Text("BOOLEAN"));
    builder.set(on_faces, "domain", Setting::Text("FACE"));
    let node = builder.tree.node_mut(on_faces);
    node.retype_input(0, SocketValue::Bool(false));
    node.retype_output(0, SocketValue::Bool(false));
    node.location = [600.0, -200.0];
    builder.link(selected.expect("a slot with a pane"), (on_faces, 0));
    let normal = builder.add("GeometryNodeInputNormal");
    builder.tree.node_mut(normal).location = [400.0, 200.0];
    let offset = builder.scaled((normal, 0).into(), f64::from(GLASS_PANE_OFFSET).into(), "");
    builder.tree.node_mut(offset.0).location = [600.0, 200.0];
    let set_position = builder.add("GeometryNodeSetPosition");
    builder.tree.node_mut(set_position).location = [800.0, 0.0];
    let [geometry, selection, by] = ["Geometry", "Selection", "Offset"].map(|name| builder.input(set_position, name));
    let input = group.input_node(ptrs, [0.0; 2]);
    let output = group.output_node(ptrs, [1000.0, 0.0]);
    for (from, to) in [((input, 0), geometry), ((on_faces, 0), selection), (offset, by), ((set_position, 0), (output, 0))] {
        group.tree.link(ptrs, from, to);
    }
    group
}

/// The group that deletes the faces of `zones` from the meshes of `item`. The attribute has the bits of a zone as an `i32`.
/// `zones` has at least one.
pub fn zones_group(ptrs: &mut PtrAlloc, item: &str, zones: &[u32]) -> NodeGroup {
    let geometry = [("Geometry", SocketValue::Geometry)];
    let mut group = NodeGroup::new(ptrs, &format!("{ZONES_MODIFIER} of {item}"), &geometry, &geometry);
    group.kind = TreeKind::Geometry;
    let input = group.input_node(ptrs, [0.0; 2]);
    let output = group.output_node(ptrs, [800.0, 0.0]);
    let mut builder = Builder { ptrs, tree: &mut group.tree };
    let zone = builder.add("GeometryNodeInputNamedAttribute");
    builder.set(zone, "data_type", Setting::Text("INT"));
    let name = builder.input(zone, "Name");
    builder.tree.set_input(name, SocketValue::Text(ZONE_ATTRIBUTE)).expect("node_catalogue.json has the types of the sockets");
    let number = builder.output(zone, "Attribute");
    let node = builder.tree.node_mut(zone);
    node.retype_output(number.1, SocketValue::Int(0));
    node.location = [0.0, -200.0];
    let delete = builder.add("GeometryNodeDeleteGeometry");
    builder.set(delete, "domain", Setting::Text("FACE"));
    builder.tree.node_mut(delete).location = [600.0, 0.0];
    let mut covered = None;
    for (row, &value) in (1u16..).zip(zones) {
        let y = -200.0 * f32::from(row);
        let is_zone = is_equal(&mut builder, number, value as i32, [200.0, y]);
        covered = Some(covered.map_or(is_zone, |others| {
            let either = builder.add("FunctionNodeBooleanMath");
            builder.set(either, "operation", Setting::Text("OR"));
            builder.tree.node_mut(either).location = [400.0, y];
            builder.link(others, (either, 0));
            builder.link(is_zone, (either, 1));
            (either, 0)
        }));
    }
    let [geometry, selection] = ["Geometry", "Selection"].map(|name| builder.input(delete, name));
    let left = builder.output(delete, "Geometry");
    for (from, to) in [((input, 0), geometry), (covered.expect("a covered zone"), selection), (left, (output, 0))] {
        builder.link(from, to);
    }
    group
}
