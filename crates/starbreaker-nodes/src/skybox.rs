//! The node tree of a skybox world: [`skybox_tree`], the port of `apply_skybox_world` in the
//! add-on's `skybox_world.py`.

use starbreaker_blend::node_tree::{NodeTree, SocketValue, NODE_DO_OUTPUT};
use starbreaker_blend::PtrAlloc;

use crate::builder::{Builder, Constant, Setting};

/// The colour of a new world of Blender, which its Background node has too.
pub const NEW_WORLD_COLOR: f32 = 0.05;

/// `Texture Coordinate -> Mapping -> Environment Texture -> Background -> World Output`.
/// `image`: the address of the equirectangular image. `turn`: the XYZ Euler angles, in radians, from the axes of the
/// scene to those of the image.
pub fn skybox_tree(ptrs: &mut PtrAlloc, image: u64, strength: f64, turn: [f64; 3]) -> NodeTree {
    let mut tree = NodeTree::default();
    let mut builder = Builder { ptrs, tree: &mut tree };
    // The first two are the nodes of a new world, where Blender puts them.
    let background = builder.add("ShaderNodeBackground");
    let output = builder.add("ShaderNodeOutputWorld");
    let coordinates = builder.add("ShaderNodeTexCoord");
    let rotation = builder.add_as("ShaderNodeMapping", "StarBreaker Skybox Rotation");
    let texture = builder.add_as("ShaderNodeTexEnvironment", "StarBreaker Skybox Environment");
    for (node, location) in
        [(background, [-200.0, 100.0]), (output, [200.0, 100.0]), (coordinates, [-660.0, 0.0]), (rotation, [-460.0, 0.0]), (texture, [-240.0, 0.0])]
    {
        builder.tree.node_mut(node).location = location;
    }
    builder.tree.node_mut(output).flag |= NODE_DO_OUTPUT;
    builder.tree.node_mut(texture).id_ptr = image;
    builder.set(rotation, "vector_type", Setting::Text("VECTOR"));
    let angles = builder.input(rotation, "Rotation");
    builder.set_input(angles, Constant::Vector(turn));
    builder.set(texture, "projection", Setting::Text("EQUIRECTANGULAR"));
    let (color, strength_input) = (builder.input(background, "Color"), builder.input(background, "Strength"));
    let grey = [NEW_WORLD_COLOR, NEW_WORLD_COLOR, NEW_WORLD_COLOR, 1.0];
    builder.tree.set_input(color, SocketValue::Color(grey)).expect("the colour of a background");
    builder.set_input(strength_input, Constant::Float(strength));
    for ((from, output_name), (to, input_name)) in [
        ((background, "Background"), (output, "Surface")),
        ((coordinates, "Generated"), (rotation, "Vector")),
        ((rotation, "Vector"), (texture, "Vector")),
        ((texture, "Color"), (background, "Color")),
    ] {
        let (from, to) = (builder.output(from, output_name), builder.input(to, input_name));
        builder.link(from, to);
    }
    tree
}
