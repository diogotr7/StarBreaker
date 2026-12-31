//! The light through a thin sheet, such as a leaf or a tarpaulin (the output `translucency`):
//! `Builder::light_through_sheet` adds a Translucent BSDF to the lighting group of the surface.
//!
//! The deferred pass of the game adds the light from behind to the diffuse light of the front, times
//! `translucency`, and multiplies the sum by `albedo * (1 - luma(reflectance))`. For the environment that
//! is `irradiance(-N)`: what a Translucent BSDF gives. For a lamp or the sun the game lets the light
//! wrap 0.2 round the edge of the leaf; that needs the direction of the light, so it is left out.
//!
//! No light goes through a blade of grass (the output `grass`), but the game lights it by its normal alone.
//! That normal points up along the blade, and the flat face stands upright. Cycles gives a face no light from
//! behind it, unless the material has a shader that lets light through: `Builder::light_from_both_sides` adds one
//! that is too weak to see. Cycles also dims the light by the angle between the normal and the face, and only a
//! setting of the material stops that ([`lit_by_normal_alone`]). The box of a model that is a grid of pictures
//! ([`is_picture_box`]) is the same: its faces are not those of the object in the picture. A leaf keeps the setting: its normal is near that of its face.

use starbreaker_blend::node_tree::SocketRef;

use starbreaker_shadergraph::ShaderGraph;

use crate::builder::Builder;
use crate::group_copy::{named_input, Fed};

/// The node of the light through a sheet.
pub(crate) const THROUGH_SHEET: &str = "ShaderNodeBsdfTranslucent";
/// The weights of the luma in the deferred pass (`TiledDeferredShadingCS`).
const LUMA: [f64; 3] = [0.2126, 0.7152, 0.0722];
/// The light that a blade of grass lets through, so that Cycles does not leave out the light from behind its face. Cycles
/// drops a shader with a weight below 1e-5.
const TRACE: f64 = 0.001;

/// The game does not look at the flat face of this surface: the material needs `use_bump_map_correction` of Cycles off.
pub fn lit_by_normal_alone(graph: &ShaderGraph) -> bool {
    graph.outputs.grass.is_some() || is_picture_box(graph)
}

/// The graph draws pictures of an object on the box of the object. The game has one face that turns to the viewer, so a ray
/// sees only the side of the box where it comes in.
pub(crate) fn is_picture_box(graph: &ShaderGraph) -> bool {
    graph.inputs.iter().any(|input| input.attribute.is_some_and(|attribute| attribute.is_box()))
}

impl Builder<'_> {
    /// The shader of the group node `lighting`, which has all its inputs, and the light through the
    /// sheet. `colour`: a Vector Math node that multiplies; its second input has the translucency.
    pub(crate) fn light_through_sheet(&mut self, lighting: usize, colour: usize) -> SocketRef {
        let [albedo, normal, reflectance] = ["Albedo", "Normal", "Reflectance"].map(|name| self.fed(lighting, name));
        self.feed(albedo, (colour, 0));

        // What the surface does not mirror, on the pixels that it draws.
        let luma = self.measure("DOT_PRODUCT", &[[0.0; 3].into(), LUMA.into()], "Mirrored Share");
        self.feed(reflectance, (luma.0, 0));
        let rest = self.number("SUBTRACT", &[1.0.into(), luma.into()], "");
        let drawn = self.drawn_share(lighting);
        let share = self.number("MULTIPLY", &[rest.into(), drawn.into()], "");
        let light = self.scaled((colour, 0).into(), share.into(), "Light Through The Sheet");

        let through = self.labelled(THROUGH_SHEET, "Light Through The Sheet");
        let input = self.input(through, "Color");
        self.link(light, input);
        // With no link the node has the normal of the mesh.
        if let Fed::Link(normal) = normal {
            let input = self.input(through, "Normal");
            self.link(normal, input);
        }
        self.add_shaders((lighting, 0), through)
    }

    /// `shader` of the group node `lighting`, for a surface that gets light on both sides of its face. `trace`: a Math node
    /// that multiplies; its second input has the share of the grass lighting.
    pub(crate) fn light_from_both_sides(&mut self, shader: SocketRef, lighting: usize, trace: usize) -> SocketRef {
        self.connect(TRACE.into(), (trace, 0));
        let drawn = self.drawn_share(lighting);
        let light = self.number("MULTIPLY", &[(trace, 0).into(), drawn.into()], "");
        let through = self.labelled(THROUGH_SHEET, "Lets Cycles Light Both Sides");
        let input = self.input(through, "Color");
        self.link(light, input);
        self.add_shaders(shader, through)
    }

    fn fed(&self, lighting: usize, input: &str) -> Fed {
        Fed::of(self.tree, named_input(self.tree, lighting, input).expect("each lighting group has the inputs of a surface"))
    }

    /// 1 on the pixels that the surface draws.
    fn drawn_share(&mut self, lighting: usize) -> SocketRef {
        let [alpha, discard] = ["Alpha", "Discard"].map(|name| self.fed(lighting, name));
        let drawn = self.coverage(alpha, discard, "1 - discard");
        self.tree.node_mut(drawn.0).label = "Drawn".into();
        drawn
    }

    fn add_shaders(&mut self, shader: SocketRef, through: usize) -> SocketRef {
        let sum = self.labelled("ShaderNodeAddShader", "Surface And Light Through It");
        self.link(shader, (sum, 0));
        self.link((through, 0), (sum, 1));
        (sum, 0)
    }
}

#[cfg(test)]
mod tests {
    use rustc_hash::FxHashMap;
    use serde_json::{json, Map, Value};
    use starbreaker_blend::node_tree::NodeTree;
    use starbreaker_blend::PtrAlloc;
    use starbreaker_shadergraph::parse_graph;

    use crate::planet::tests::{assert_near, Reader};
    use crate::{Library, MaterialInputs};

    fn tree(changes: Value) -> NodeTree {
        let mut graph = json!({
            "contract_version": starbreaker_shadergraph::CONTRACT_VERSION,
            "source": {"spirv_hash": "synthetic-0000", "translator_version": "synthetic"},
            "family": "Test", "variant_key": "0123456789",
            "inputs": [{"name": "normal", "class": "mesh_attribute", "type": "vector", "attribute": "normal"}],
            "regions": [], "ops": [],
            "outputs": {"lighting_type": "standard", "albedo": [0.5, 0.25, 1.0], "smoothness": 0.5, "normal": {"input": "normal"}, "reflectance": [0.5, 0.0, 0.0]},
        });
        graph["outputs"].as_object_mut().unwrap().extend(changes.as_object().unwrap().clone());
        let graph = parse_graph(&graph.to_string()).unwrap();
        assert_eq!(crate::refusal(&graph), None);
        Library::default().material_tree(&mut PtrAlloc::new(0x1000), &graph, MaterialInputs {
            values: &Map::new(), textures: &FxHashMap::default(), instance_wear: 0.0, casts_no_shadow: false, shrinks_textures: false, cull_back: false,
            decal: None, palette: None, slots: &FxHashMap::default(), face: None,
        })
    }

    fn find(tree: &NodeTree, idname: &str) -> Option<usize> {
        tree.nodes().iter().position(|node| node.idname() == idname)
    }

    #[test]
    fn a_sheet_adds_the_light_from_behind_to_its_surface() {
        // The share is 1 - 0.2126 * 0.5 = 0.8937.
        for (discard, want) in [(0.0, [0.223_425, 0.178_74, 0.223_425]), (1.0, [0.0; 3])] {
            let tree = tree(json!({"translucency": [0.5, 0.8, 0.25], "discard": discard}));
            let through = find(&tree, "ShaderNodeBsdfTranslucent").expect("the light from behind");
            assert_near(Reader::of_body(&tree, [0.0; 3], &[]).input(through, 0), want);
            let lighting = tree.nodes().iter().position(|node| node.inputs().any(|socket| socket.name == "Reflectance")).unwrap();
            let input = |node: usize, name: &str| tree.source((node, tree.node_ref(node).inputs().position(|socket| socket.name == name).unwrap()));
            assert!(input(through, "Normal").is_some());
            assert_eq!(input(through, "Normal"), input(lighting, "Normal"));
            let sum = find(&tree, "ShaderNodeAddShader").unwrap();
            assert_eq!([0, 1].map(|index| tree.source((sum, index))), [Some((lighting, 0)), Some((through, 0))]);
            assert_eq!(tree.source((find(&tree, "ShaderNodeOutputMaterial").unwrap(), 0)), Some((sum, 0)));
        }
    }

    /// Cycles drops the light from behind a face with no shader of this kind (WOR-4912).
    #[test]
    fn grass_lets_a_trace_through_so_that_cycles_lights_both_sides() {
        for (discard, want) in [(0.0, 0.001), (1.0, 0.0)] {
            let tree = tree(json!({"grass": 1.0, "discard": discard}));
            let through = find(&tree, "ShaderNodeBsdfTranslucent").expect("the trace");
            assert_near(Reader::of_body(&tree, [0.0; 3], &[]).input(through, 0), [want; 3]);
            let lighting = tree.nodes().iter().position(|node| node.inputs().any(|socket| socket.name == "Reflectance")).unwrap();
            let sum = find(&tree, "ShaderNodeAddShader").unwrap();
            assert_eq!([0, 1].map(|index| tree.source((sum, index))), [Some((lighting, 0)), Some((through, 0))]);
            assert_eq!(tree.source((find(&tree, "ShaderNodeOutputMaterial").unwrap(), 0)), Some((sum, 0)));
        }
    }

    #[test]
    fn a_surface_that_lets_no_light_through_has_no_more_nodes() {
        let tree = tree(json!({}));
        assert_eq!(["ShaderNodeBsdfTranslucent", "ShaderNodeAddShader"].map(|idname| find(&tree, idname)), [None; 2]);
    }
}
