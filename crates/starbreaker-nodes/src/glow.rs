//! The textures that give the colour of a glow: [`Glows::of`], the port of `_has_gate` and
//! `_glow_textures` in the add-on's `importer/emission_gate.py`.

use rustc_hash::{FxHashMap, FxHashSet};
use starbreaker_blend::node_tree::{NodeTree, SocketRef};

use crate::library::{Image, Library};

/// The label of the node that turns a glow off for some rays (`GATE_LABEL`).
pub(crate) const GATE_LABEL: &str = "Emission Gate";
/// The label of the node that multiplies the colour of a glow by the gate (`GATED_LABEL`).
pub(crate) const GATED_LABEL: &str = "Emission Gated";

/// A texture that a glow reads. `image`: `None` for a texture node with no image.
#[derive(Clone, Copy)]
pub struct GlowTexture<'l> {
    pub image: Option<&'l Image>,
    /// The glow reads its alpha, not its colour.
    pub alpha: bool,
}

/// A group node with the tree that it is in and the place of that tree. 0 is the material itself.
type Place<'l> = (usize, &'l NodeTree, usize);
type Links = FxHashMap<SocketRef, Vec<SocketRef>>;

/// Finds the glow of each finished material of a [`Library`].
pub struct Glows<'l> {
    groups: FxHashMap<u64, &'l NodeTree>,
    images: FxHashMap<u64, &'l Image>,
    /// Tree -> it has a gate, also in a group in it.
    gated: FxHashMap<*const NodeTree, bool>,
    /// Tree of a group -> its links by input.
    links: FxHashMap<*const NodeTree, Links>,
}

impl<'l> Glows<'l> {
    pub fn new(library: &'l Library) -> Self {
        Self {
            groups: library.groups.iter().map(|group| (group.ptr(), &group.tree)).collect(),
            images: library.images.iter().map(|image| (image.ptr, image)).collect(),
            gated: FxHashMap::default(),
            links: FxHashMap::default(),
        }
    }

    /// The textures of the glow of the material with this tree. `None`: it has no gated glow.
    pub fn of(&mut self, tree: &'l NodeTree) -> Option<Vec<GlowTexture<'l>>> {
        if !self.has_gate(tree) {
            return None;
        }
        let mut walk = Walk { places: vec![(0, tree, 0)], ids: FxHashMap::default(), found: FxHashSet::default() };
        self.glows(&mut walk, tree, 0, &mut Vec::new());
        let mut found: Vec<_> = walk.found.into_iter().collect();
        found.sort_unstable();
        Some(found.into_iter().map(|(image, alpha)| GlowTexture { image: self.images.get(&image).copied(), alpha }).collect())
    }

    fn has_gate(&mut self, tree: &'l NodeTree) -> bool {
        if let Some(&known) = self.gated.get(&std::ptr::from_ref(tree)) {
            return known;
        }
        self.gated.insert(tree, false); // a group that holds itself
        let found = tree.nodes().iter().any(|node| {
            node.label == GATE_LABEL || self.groups.get(&node.id_ptr).copied().is_some_and(|group| self.has_gate(group))
        });
        self.gated.insert(tree, found);
        found
    }

    /// The textures of each gated glow in `tree`, which is at `place`, and in the groups in it.
    fn glows(&mut self, walk: &mut Walk<'l>, tree: &'l NodeTree, place: usize, open: &mut Vec<u64>) {
        for (index, node) in tree.nodes().iter().enumerate() {
            if node.label == GATED_LABEL {
                self.textures(walk, tree, place, (index, 0));
            }
            if let Some(&group) = self.groups.get(&node.id_ptr)
                && !open.contains(&node.id_ptr)
            {
                open.push(node.id_ptr);
                let inner = walk.place((place, tree, index));
                self.glows(walk, group, inner, open);
                open.pop();
            }
        }
    }

    /// The textures that feed `input`: a Group Input leads to the input of the group node with that
    /// name, a group node to its Group Output.
    fn textures(&mut self, walk: &mut Walk<'l>, tree: &'l NodeTree, place: usize, input: SocketRef) {
        let (mut todo, mut seen) = (vec![(tree, place, input)], FxHashSet::default());
        while let Some((tree, place, input)) = todo.pop() {
            for (from, output) in self.links_to(tree, input) {
                if !seen.insert((place, from, output)) {
                    continue;
                }
                let node = tree.node_ref(from);
                let name = &node.outputs().nth(output).expect("a link starts at a socket").name;
                let named = |tree: &NodeTree, node: usize| tree.node_ref(node).inputs().position(|socket| socket.name == *name);
                match node.idname() {
                    "ShaderNodeTexImage" => _ = walk.found.insert((node.id_ptr, name == "Alpha")),
                    // The tree of the material has no Group Input.
                    "NodeGroupInput" if place != 0 => {
                        let (outer, outer_tree, group_node) = walk.places[place];
                        todo.extend(named(outer_tree, group_node).map(|socket| (outer_tree, outer, (group_node, socket))));
                    }
                    "ShaderNodeGroup" => {
                        let Some(&group) = self.groups.get(&node.id_ptr) else { continue };
                        let inner = walk.place((place, tree, from));
                        let outputs = (0..group.nodes().len()).filter(|&node| group.node_ref(node).idname() == "NodeGroupOutput");
                        todo.extend(outputs.filter_map(|node| Some((group, inner, (node, named(group, node)?)))));
                    }
                    _ => todo.extend((0..node.inputs().len()).map(|socket| (tree, place, (from, socket)))),
                }
            }
        }
    }

    fn links_to(&mut self, tree: &'l NodeTree, input: SocketRef) -> Vec<SocketRef> {
        let links = self.links.entry(tree).or_insert_with(|| {
            let mut links = Links::default();
            tree.links().for_each(|(from, to)| links.entry(to).or_default().push(from));
            links
        });
        links.get(&input).cloned().unwrap_or_default()
    }
}

/// What one search has found.
struct Walk<'l> {
    /// A number stands for a group node with all the group nodes around it.
    places: Vec<Place<'l>>,
    ids: FxHashMap<(usize, *const NodeTree, usize), usize>,
    /// The address of an image, and whether its alpha is read.
    found: FxHashSet<(u64, bool)>,
}

impl<'l> Walk<'l> {
    fn place(&mut self, place: Place<'l>) -> usize {
        *self.ids.entry((place.0, std::ptr::from_ref(place.1), place.2)).or_insert_with(|| {
            self.places.push(place);
            self.places.len() - 1
        })
    }
}

#[cfg(test)]
mod tests {
    use starbreaker_blend::node_tree::SocketValue;
    use starbreaker_blend::PtrAlloc;

    use super::*;
    use crate::builder::Builder;

    const TO_PRINCIPLED: &str = "SB To Principled Standard";

    /// A material with an image texture on the input `socket` of the light group.
    fn textured(library: &mut Library, ptrs: &mut PtrAlloc, socket: &str, output: &str) -> NodeTree {
        let light = library.fixed(ptrs, TO_PRINCIPLED);
        let mut tree = NodeTree::default();
        let group = tree.group_node(ptrs, "Group", &library.groups[light], [0.0; 2]);
        let input = tree.node_ref(group).inputs().position(|input| input.name == socket).expect("an input of the light group");
        let texture = Builder { ptrs, tree: &mut tree }.add("ShaderNodeTexImage");
        tree.node_mut(texture).id_ptr = library.image_file(ptrs, "//lamp.png", "sRGB", crate::library::ImageKind::Color);
        let from = tree.output(texture, output).unwrap();
        tree.link(ptrs, from, (group, input));
        tree
    }

    #[test]
    fn a_texture_is_found_through_the_light_group() {
        let (mut library, mut ptrs) = (Library::default(), PtrAlloc::new(0x1000));
        let glow = textured(&mut library, &mut ptrs, "Emission", "Color");
        let paint = textured(&mut library, &mut ptrs, "Albedo", "Color");
        let mut glows = Glows::new(&library);
        let found = glows.of(&glow).expect("the light group has a gate");
        let names: Vec<_> = found.iter().map(|texture| (&*texture.image.unwrap().name, texture.alpha)).collect();
        assert_eq!(names, [("lamp.png", false)]);
        assert!(glows.of(&paint).expect("a gate, but no texture in the glow").is_empty());
    }

    #[test]
    fn a_material_with_no_gate_has_no_glow() {
        let (mut library, mut ptrs) = (Library::default(), PtrAlloc::new(0x1000));
        let tree = library.nodraw_tree(&mut ptrs);
        assert!(Glows::new(&library).of(&tree).is_none());
        let mut value = NodeTree::default();
        value.node(&mut ptrs, "Value", "ShaderNodeValue", 101, [0.0; 2], vec![], vec![("Value", "Value", SocketValue::Float(1.0))]);
        assert!(Glows::new(&library).of(&value).is_none());
    }
}
