//! How a decal draws on the surface below it. The add-on's side has the reasons:
//! `importer/relief_pom_overlay.py`, `importer/relief_pom_host_material.py` and
//! `_add_cycles_edge_output` in `importer/decals.py`.
//!
//! - [`Library::relief_overlay`]: a relief decal is a multiply of what is below it.
//! - [`Library::relief_host_tree`]: a relief decal in a copy of the material of its host.
//! - [`relief_clear_tree`]: a relief decal over a light draws nothing.
//! - [`Library::painted_decal`]: a decal with its own surface. In Cycles each of the three stops
//!   at the edge of the hull.

use rustc_hash::FxHashMap;
use starbreaker_blend::node_tree::{NodeTree, SocketRef, SocketValue, NODE_DO_OUTPUT};
use starbreaker_blend::PtrAlloc;

use crate::builder::{default_name, group_node_name, Builder, Setting};
use crate::group_copy::{named_input, Fed, GroupCopy};
use crate::layout::arrange;
use crate::library::Library;

const SURFACE_GROUP_PREFIX: &str = "SB To Principled ";
const OUTPUT: &str = "ShaderNodeOutputMaterial";
const EDGE_GROUP: &str = "StarBreaker Runtime Decal Card Edge";
const EDGE_LABEL: &str = "StarBreaker Decal Card Edge";
const WHITE: [f32; 3] = [1.0; 3];
const CLEAR: SocketValue = SocketValue::Color([1.0; 4]);
/// The sockets of a Mix node for vectors.
const MIX_FACTOR: usize = 0;
const MIX_A: usize = 4;
const MIX_B: usize = 5;
const MIX_RESULT: usize = 1;

/// How a decal draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecalSurface {
    /// Its own surface (`_is_painted_decal`).
    Painted,
    /// A relief that multiplies the surface below it (`_relief_pom_multiplies_host`).
    Relief { is_illum: bool },
}

impl Builder<'_> {
    /// `1 - discard`, then `alpha` times it: the opacity of the decal.
    fn coverage(&mut self, alpha: Fed, discard: Fed, keep_label: &str) -> SocketRef {
        let keep = self.math("SUBTRACT", 2, keep_label);
        self.value((keep, 0), SocketValue::Float(1.0));
        self.feed(discard, (keep, 1));
        let coverage = self.math("MULTIPLY", 2, "Decal coverage");
        self.feed(alpha, (coverage, 0));
        self.link((keep, 0), (coverage, 1));
        (coverage, 0)
    }

    /// A Mix node from `a` to `b` by `coverage`.
    fn covered(&mut self, coverage: SocketRef, a: Fed, b: Fed, label: &str) -> SocketRef {
        let mix = self.labelled("ShaderNodeMix", label);
        self.set(mix, "data_type", Setting::Text("VECTOR"));
        self.use_sockets(mix, &[MIX_FACTOR, MIX_A, MIX_B], &[MIX_RESULT]);
        self.link(coverage, (mix, MIX_FACTOR));
        self.feed(a, (mix, MIX_A));
        self.feed(b, (mix, MIX_B));
        (mix, MIX_RESULT)
    }

    fn vector_math(&mut self, operation: &str, operands: usize, label: &str) -> usize {
        let node = self.labelled("ShaderNodeVectorMath", label);
        self.set(node, "operation", Setting::Text(operation));
        self.use_sockets(node, &[0, 1][..operands], &[0]);
        node
    }

    fn clear(&mut self, label: &str) -> usize {
        let clear = self.labelled("ShaderNodeBsdfTransparent", label);
        self.value((clear, 0), CLEAR);
        clear
    }

    fn camera_ray(&mut self) -> SocketRef {
        let path = self.add("ShaderNodeLightPath");
        self.output(path, "Is Camera Ray")
    }

    /// `clear` where `drawn` is 0, `shader` where it is 1.
    fn drawn(&mut self, drawn: SocketRef, clear: SocketRef, shader: SocketRef, label: &str) -> SocketRef {
        let mix = self.labelled("ShaderNodeMixShader", label);
        for (index, from) in [drawn, clear, shader].into_iter().enumerate() {
            self.link(from, (mix, index));
        }
        (mix, 0)
    }

    fn feed(&mut self, from: Fed, to: SocketRef) {
        from.into_input(self.ptrs, self.tree, to);
    }

    fn value(&mut self, to: SocketRef, value: SocketValue) {
        self.feed(Fed::Value(value), to);
    }
}

fn is_active_output(tree: &NodeTree, node: usize) -> bool {
    tree.node_ref(node).idname() == OUTPUT && tree.node_ref(node).flag & NODE_DO_OUTPUT != 0
}

fn active_output(tree: &NodeTree) -> Option<usize> {
    (0..tree.nodes().len()).find(|node| is_active_output(tree, *node))
}

/// The nodes that feed `sources`, each once, a source before its users.
fn upstream(tree: &NodeTree, sources: impl Iterator<Item = SocketRef>) -> Vec<usize> {
    fn visit(tree: &NodeTree, node: usize, seen: &mut Vec<bool>, order: &mut Vec<usize>) {
        if std::mem::replace(&mut seen[node], true) {
            return;
        }
        for input in 0..tree.node_ref(node).inputs().len() {
            if let Some((from, _)) = tree.source((node, input)) {
                visit(tree, from, seen, order);
            }
        }
        order.push(node);
    }
    let (mut seen, mut order) = (vec![false; tree.nodes().len()], Vec::new());
    sources.for_each(|(node, _)| visit(tree, node, &mut seen, &mut order));
    order
}

/// The tree of a relief decal for its faces over a light (`ensure_relief_pom_clear_variant` in
/// `importer/relief_pom_host_binding.py`).
pub fn relief_clear_tree(ptrs: &mut PtrAlloc) -> NodeTree {
    let mut tree = NodeTree::default();
    let mut builder = Builder { ptrs, tree: &mut tree };
    let clear = builder.clear("Relief over a light is clear (WOR-3689)");
    let output = builder.add(OUTPUT);
    builder.link((clear, 0), (output, 0));
    tree.node_mut(output).flag |= NODE_DO_OUTPUT;
    tree
}

impl Library {
    /// The node that lights the surface.
    fn surface_node(&self, tree: &NodeTree) -> Option<usize> {
        let is_surface = |ptr: u64| ptr != 0 && self.with_ptr(ptr).is_some_and(|group| self.groups[group].name().starts_with(SURFACE_GROUP_PREFIX));
        tree.nodes().iter().position(|node| is_surface(node.id_ptr))
    }

    /// Hide in Cycles the part of a decal with no surface behind it.
    pub(crate) fn painted_decal(&mut self, ptrs: &mut PtrAlloc, tree: &mut NodeTree) {
        let output = active_output(tree).expect("a material tree has an active output");
        let shader = tree.source((output, 0)).expect("the output has a surface");
        self.edge_output(ptrs, tree, shader, None);
        arrange(tree);
    }

    /// An output for Cycles only that draws `shader` where a surface is behind it.
    /// `camera_mix`: the Mix Shader that draws it only for a camera ray.
    fn edge_output(&mut self, ptrs: &mut PtrAlloc, tree: &mut NodeTree, shader: SocketRef, camera_mix: Option<usize>) {
        let group = self.fixed(ptrs, EDGE_GROUP);
        let edge = tree.group_node(ptrs, group_node_name(), &self.groups[group], [0.0; 2]);
        tree.node_mut(edge).label = EDGE_LABEL.into();
        let mut builder = Builder { ptrs, tree };
        builder.link(shader, (edge, 0));
        let mut drawn = (edge, 0);
        if let Some(mix) = camera_mix {
            let source = |input| builder.tree.source((mix, input)).expect("the mix of a relief decal has all its links");
            let (is_drawn, clear, label) = (source(0), source(1), builder.tree.node_ref(mix).label.clone());
            drawn = builder.drawn(is_drawn, clear, drawn, &label);
        }
        let output = builder.add(OUTPUT);
        builder.set(output, "target", Setting::Text("CYCLES"));
        builder.link(drawn, (output, 0));
    }

    /// [`Library::edge_output`] of a relief decal, whose active output draws a Mix Shader.
    fn relief_edge(&mut self, ptrs: &mut PtrAlloc, tree: &mut NodeTree, mix: usize) {
        let shader = tree.source((mix, 2)).expect("the mix of a relief decal draws a shader");
        self.edge_output(ptrs, tree, shader, Some(mix));
        arrange(tree);
    }

    /// Draw a relief decal as a multiply of the surface below it. Its own surface stays on an
    /// inactive output, for [`Library::relief_host_tree`].
    pub(crate) fn relief_overlay(&mut self, ptrs: &mut PtrAlloc, tree: &mut NodeTree, is_illum: bool) {
        let surface = self.surface_node(tree).expect("a graph has a lighting group");
        let old_output = active_output(tree).expect("a material tree has an active output");
        if is_illum {
            let nodes = 0..tree.nodes().len();
            self.change_reads(ptrs, tree, nodes, GroupCopy::WhiteVertexColour);
        }
        let [albedo, alpha, discard] = ["Albedo", "Alpha", "Discard"]
            .map(|name| Fed::of(tree, named_input(tree, surface, name).expect("each lighting group has the inputs of a surface")));
        let mut builder = Builder { ptrs, tree };
        let coverage = builder.coverage(alpha, discard, "1 - discard");
        let tint = builder.covered(coverage, Fed::Value(SocketValue::Vector(WHITE)), albedo, "Decal diffuse over the host");
        let multiply = builder.labelled("ShaderNodeBsdfTransparent", "Multiply the surface below");
        builder.link(tint, (multiply, 0));
        let clear = builder.clear("Clear for other rays");
        let is_camera = builder.camera_ray();
        let mix = builder.drawn(is_camera, (clear, 0), (multiply, 0), "Relief POM multiply (WOR-1378)");
        let output = builder.add(OUTPUT);
        builder.link(mix, (output, 0));
        tree.node_mut(output).flag |= NODE_DO_OUTPUT;
        let old_output = tree.node_mut(old_output);
        old_output.label = "Decal surface (for host clones)".into();
        old_output.flag &= !NODE_DO_OUTPUT;
        self.relief_edge(ptrs, tree, mix.0);
    }

    /// The inputs of the surface of a host that a relief changes, its active output, and what that draws.
    fn host_surface(&self, host: &NodeTree) -> Option<([SocketRef; 3], usize, SocketRef)> {
        let (surface, output) = (self.surface_node(host)?, active_output(host)?);
        let input = |name| named_input(host, surface, name);
        Some(([input("Albedo")?, input("Reflectance")?, input("Normal")?], output, host.source((output, 0))?))
    }

    /// The albedo, alpha, discard and normal of a relief decal.
    fn relief_values(&self, decal: &NodeTree) -> Option<[Fed; 4]> {
        let surface = self.surface_node(decal)?;
        let value = |name| Some(Fed::of(decal, named_input(decal, surface, name)?));
        Some([value("Albedo")?, value("Alpha")?, value("Discard")?, value("Normal")?])
    }

    /// [`Library::relief_host_tree`] can put a relief decal in `tree`.
    pub fn can_host_relief(&self, tree: &NodeTree) -> bool {
        self.host_surface(tree).is_some()
    }

    /// [`Library::relief_host_tree`] can put `tree` in a host.
    pub fn has_relief(&self, tree: &NodeTree) -> bool {
        self.relief_values(tree).is_some()
    }

    /// The tree of `host` with the relief of `decal` in it ([`Library::relief_overlay`] has made
    /// that one). `None`: one of them has no lighting group, so the decal stays a multiply.
    pub fn relief_host_tree(&mut self, ptrs: &mut PtrAlloc, host: &NodeTree, decal: &NodeTree) -> Option<NodeTree> {
        let ([albedo_in, reflectance_in, normal_in], output, shade) = self.host_surface(host)?;
        let decal_values = self.relief_values(decal)?;

        let mut tree = host.copied(ptrs);
        let nodes = 0..tree.nodes().len();
        self.change_reads(ptrs, &mut tree, nodes, GroupCopy::HostLayers);

        // The nodes that make the values of the decal. They read the decal's own layers.
        let first = tree.nodes().len();
        let mut made = FxHashMap::default();
        for node in upstream(decal, decal_values.iter().filter_map(|fed| if let Fed::Link(from) = fed { Some(*from) } else { None })) {
            let source = decal.node_ref(node);
            made.insert(node, tree.add_copy(ptrs, source, default_name(source.idname())));
        }
        for ((from, output), (to, input)) in decal.links() {
            if let (Some(from), Some(to)) = (made.get(&from), made.get(&to)) {
                tree.link(ptrs, (*from, output), (*to, input));
            }
        }
        let decal_nodes = first..tree.nodes().len();
        let [albedo, alpha, discard, decal_normal] =
            decal_values.map(|fed| if let Fed::Link((node, output)) = fed { Fed::Link((made[&node], output)) } else { fed });

        let mut builder = Builder { ptrs: &mut *ptrs, tree: &mut tree };
        let coverage = builder.coverage(alpha, discard, "1 - decal discard");
        let tint = builder.covered(coverage, Fed::Value(SocketValue::Vector(WHITE)), albedo, "Decal diffuse");
        for (input, label) in [(albedo_in, "Host albedo x decal"), (reflectance_in, "Host reflectance x decal")] {
            let product = builder.vector_math("MULTIPLY", 2, label);
            builder.feed(Fed::of(builder.tree, input), (product, 0));
            builder.link(tint, (product, 1));
            builder.tree.relink(builder.ptrs, (product, 0), input);
        }
        let host_normal = builder.tree.source(normal_in).unwrap_or_else(|| {
            let geometry = builder.add("ShaderNodeNewGeometry");
            builder.output(geometry, "Normal")
        });
        let blended = builder.covered(coverage, Fed::Link(host_normal), decal_normal, "Decal normal over host");
        let normal = builder.vector_math("NORMALIZE", 1, "");
        builder.link(blended, (normal, 0));
        builder.tree.relink(builder.ptrs, (normal, 0), normal_in);

        let covered = builder.math("GREATER_THAN", 2, "");
        builder.link(coverage, (covered, 0));
        builder.value((covered, 1), SocketValue::Float(0.0));
        let is_camera = builder.camera_ray();
        let drawn = builder.math("MULTIPLY", 2, "Camera ray, covered");
        builder.link((covered, 0), (drawn, 0));
        builder.link(is_camera, (drawn, 1));
        let clear = builder.clear("");
        let mix = builder.drawn((drawn, 0), (clear, 0), shade, "Relief POM on its host (WOR-1388)");
        builder.tree.relink(builder.ptrs, mix, (output, 0));
        // Before the edge, as in the add-on: both add group nodes. It can remove nodes of the decal.
        self.change_reads(ptrs, &mut tree, decal_nodes, GroupCopy::GameTangent);
        let mix = tree.source((output, 0)).expect("the output has its mix").0;
        self.relief_edge(ptrs, &mut tree, mix);
        self.mark_used(&tree);
        Some(tree)
    }
}
