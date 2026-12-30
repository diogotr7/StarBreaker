//! The skin of one skeleton as one random-walk medium: the port of `importer/skin_medium.py`,
//! which has the reasons (WOR-2292). [`Library::scatters`] is the rule for a material,
//! [`type_scatters`] for a graph with no material here, and [`skin_medium_group`] makes the
//! node group of the modifier. The exporter finds the meshes (`starbreaker-3d`, `skin_media.rs`).

use starbreaker_blend::node_tree::{DriverVariable, NodeGroup, NodeTree, SocketRef, SocketValue, TreeKind};
use starbreaker_blend::PtrAlloc;
use starbreaker_shadergraph::LightingType;

use crate::builder::{Builder, Setting};
use crate::data::catalogue;
use crate::fixed;
use crate::library::Library;
use crate::material::lighting_group_name;

/// The name of the modifier on the host, and the start of the name of its node group.
pub const SKIN_MEDIUM_MODIFIER: &str = "StarBreaker Skin Medium";
/// The slot of a face, for the length of the chain that sets the materials.
const SLOT_ATTRIBUTE: &str = "starbreaker_skin_medium_slot";
const PRINCIPLED: &str = "ShaderNodeBsdfPrincipled";
/// Blender cuts a longer node name.
const NODE_NAME_BYTES: usize = 63;

/// A mesh that the host renders.
#[derive(Debug, Clone)]
pub struct SkinSource<'a> {
    pub name: &'a str,
    /// The address of the object.
    pub object: u64,
    /// The object is hidden in renders, so the host leaves it out.
    pub hidden: bool,
    /// The addresses of the materials, in slot order.
    pub materials: &'a [u64],
}

impl Library {
    /// The material scatters light by random walk below its surface. `tree` is of this library.
    pub fn scatters(&self, tree: &NodeTree) -> bool {
        self.tree_scatters(tree, &mut Vec::new())
    }

    fn tree_scatters(&self, tree: &NodeTree, seen: &mut Vec<u64>) -> bool {
        tree.nodes().iter().enumerate().any(|(index, node)| {
            if node.idname() == PRINCIPLED {
                // Blender keeps the method in `custom2`.
                return is_random_walk(node.custom2)
                    && node.inputs().enumerate().any(|(input, socket)| {
                        socket.name == "Subsurface Weight"
                            && (matches!(socket.value, SocketValue::Float(weight) if weight > 0.0)
                                || tree.links().any(|(_, to)| to == (index, input)))
                    });
            }
            let group = self.groups.iter().find(|group| group.ptr() == node.id_ptr);
            group.is_some_and(|group| {
                let is_new = !seen.contains(&group.ptr());
                seen.push(group.ptr());
                is_new && self.tree_scatters(&group.tree, seen)
            })
        })
    }
}

/// The light of a graph of this type scatters by random walk.
pub fn type_scatters(lighting: LightingType) -> bool {
    let group = fixed::build(&mut PtrAlloc::new(1), &lighting_group_name(lighting, false));
    Library::default().scatters(&group.tree)
}

fn is_random_walk(method: i16) -> bool {
    let methods = &catalogue().nodes[PRINCIPLED].settings["subsurface_method"].values;
    methods.iter().any(|(name, number)| name.starts_with("RANDOM_WALK") && *number == i32::from(method))
}

/// The node group that joins the evaluated mesh of each source to the host's own geometry.
pub fn skin_medium_group(ptrs: &mut PtrAlloc, host: &str, sources: &[SkinSource]) -> NodeGroup {
    let geometry = [("Geometry", SocketValue::Geometry)];
    let mut group = NodeGroup::new(ptrs, &format!("{SKIN_MEDIUM_MODIFIER} {host}"), &geometry, &geometry);
    group.kind = TreeKind::Geometry;
    let input = group.input_node(ptrs, [0.0; 2]);
    let output = group.output_node(ptrs, [900.0, 0.0]);
    let mut builder = Builder { ptrs, tree: &mut group.tree };
    let join = builder.add("GeometryNodeJoinGeometry");
    builder.tree.node_mut(join).location = [700.0, 0.0];
    let joined = builder.input(join, "Geometry");
    // Blender lists the links of this input newest first. The host is the last one, so its faces
    // come first and keep their material numbers, which its own slots override.
    for (row, source) in sources.iter().enumerate() {
        let shown = source_branch(&mut builder, source, -300.0 * (row + 1) as f32);
        builder.link(shown, joined);
    }
    builder.link((input, 0), joined);
    builder.link((join, 0), (output, 0));
    group
}

/// The source in the space of the host with its slot materials; empty when it is hidden.
fn source_branch(builder: &mut Builder, source: &SkinSource, y: f32) -> SocketRef {
    let slot_attribute = SocketValue::Text(SLOT_ATTRIBUTE);
    let set = |builder: &mut Builder, node: usize, name: &str, value: SocketValue| {
        let socket = builder.input(node, name);
        builder.tree.set_input(socket, value).expect("node_catalogue.json has the types of the sockets");
    };

    let info = builder.add("GeometryNodeObjectInfo");
    builder.set(info, "transform_space", Setting::Text("RELATIVE"));
    set(builder, info, "Object", SocketValue::Object(source.object));
    builder.tree.node_mut(info).location = [-1200.0, y];

    // Each Set Material changes the material number, so the faces keep the one they came with.
    let store = builder.add("GeometryNodeStoreNamedAttribute");
    builder.set(store, "data_type", Setting::Text("INT"));
    builder.set(store, "domain", Setting::Text("FACE"));
    set(builder, store, "Name", slot_attribute);
    let stored = builder.input(store, "Value");
    builder.tree.node_mut(store).retype_input(stored.1, SocketValue::Int(0));
    builder.link(builder.output(info, "Geometry"), builder.input(store, "Geometry"));
    let index = builder.add("GeometryNodeInputMaterialIndex");
    builder.link((index, 0), stored);

    let mut geometry = builder.output(store, "Geometry");
    for (slot, material) in source.materials.iter().enumerate() {
        let read = builder.add("GeometryNodeInputNamedAttribute");
        builder.set(read, "data_type", Setting::Text("INT"));
        set(builder, read, "Name", slot_attribute);
        let number = builder.output(read, "Attribute");
        builder.tree.node_mut(read).retype_output(number.1, SocketValue::Int(0));

        let compare = builder.add("FunctionNodeCompare");
        builder.set(compare, "data_type", Setting::Text("INT"));
        builder.set(compare, "operation", Setting::Text("EQUAL"));
        let [a, b] = ["A_INT", "B_INT"].map(|name| builder.input(compare, name));
        builder.use_sockets(compare, &[a.1, b.1], &[0]);
        builder.link(number, a);
        set(builder, compare, "B_INT", SocketValue::Int(slot as i32));

        let painted = builder.add("GeometryNodeSetMaterial");
        set(builder, painted, "Material", SocketValue::Material(*material));
        builder.link(geometry, builder.input(painted, "Geometry"));
        builder.link((compare, 0), builder.input(painted, "Selection"));
        geometry = builder.output(painted, "Geometry");
    }

    let remove = builder.add("GeometryNodeRemoveAttribute");
    set(builder, remove, "Name", slot_attribute);
    builder.link(geometry, builder.input(remove, "Geometry"));

    let switch = builder.add("GeometryNodeSwitch");
    builder.set(switch, "input_type", Setting::Text("GEOMETRY"));
    let name = format!("Show {}", source.name);
    builder.tree.rename(switch, &name[..name.floor_char_boundary(NODE_NAME_BYTES)]);
    let [show, off, on] = ["Switch", "False", "True"].map(|name| builder.input(switch, name));
    let node = builder.tree.node_mut(switch);
    node.location = [400.0, y];
    node.retype_input(off.1, SocketValue::Geometry);
    node.retype_input(on.1, SocketValue::Geometry);
    node.retype_output(0, SocketValue::Geometry);
    set(builder, switch, "Switch", SocketValue::Bool(!source.hidden));
    builder.link(builder.output(remove, "Geometry"), on);
    let hidden = DriverVariable { name: "hidden".into(), object: Some(source.object), data_path: "hide_render".into(), fallback: None };
    builder.tree.drive_input(builder.ptrs, show, "1 - hidden", vec![hidden]);
    (switch, 0)
}
