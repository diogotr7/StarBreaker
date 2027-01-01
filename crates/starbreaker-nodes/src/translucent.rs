//! The light through a thin sheet, such as a leaf or a tarpaulin (the output `translucency`):
//! `Builder::light_through_sheet` adds a Translucent BSDF to the lighting group of the surface.
//!
//! The deferred pass of the game adds the light from behind to the diffuse light of the front, times
//! `translucency`, and multiplies the sum by `albedo * (1 - luma(reflectance))`. For the environment that
//! is `irradiance(-N)`: what a Translucent BSDF gives. For a lamp or the sun the game lets the light
//! wrap 0.2 round the edge of the leaf; that needs the direction of the light, so it is left out.
//!
//! No light goes through a blade of grass (the output `grass`), but the game lights it by its normal alone.
//! That normal points up along the blade, and the flat face stands upright. Cycles gives a shader only the light
//! from the side of the face to which its normal leans. So `Builder::light_from_both_sides` makes one shader for
//! each side: the surface for the side of the viewer, and a Translucent BSDF for the other. Cycles also dims the
//! light by the angle between the normal and the face, and only a setting of the material stops that
//! ([`lit_by_normal_alone`]). The box of a model that is a grid of pictures ([`is_picture_box`]) is the same: its
//! faces are not those of the object in the picture. A leaf keeps the setting: its normal is near that of its face. The
//! cards of a far tree, which have a picture of many leaves, also need the direction of the sun (`card_light.rs`).

use starbreaker_blend::node_tree::SocketRef;

use starbreaker_shadergraph::ShaderGraph;

use crate::builder::Builder;
use crate::card_light::Sides;
use crate::group_copy::{named_input, Fed};

/// The node of the light through a sheet.
pub(crate) const THROUGH_SHEET: &str = "ShaderNodeBsdfTranslucent";
/// The weights of the luma in the deferred pass (`TiledDeferredShadingCS`).
const LUMA: [f64; 3] = [0.2126, 0.7152, 0.0722];
/// The normal of each of the two shaders of [`Builder::light_from_both_sides`] leans at least this much to its own side of
/// the face, as a sine. At 0 Cycles gives it the light from both sides, so there would be two times the light.
const LEAN: f64 = 0.001;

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

        let share = self.diffuse_share(lighting, reflectance);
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

    /// `shader` of the group node `lighting`, for a surface that the game lights by its normal alone.
    ///
    /// The surface takes the light on the side of the viewer, a Translucent BSDF the light on the other side. On the side to
    /// which the normal leans, the shader keeps the normal and all the colour. On the other side the nearest normal that gets
    /// light there lies in the face. It has the share `1 - |lean|`, where `lean` is the cosine between the normal and that of
    /// the face: then the two sides together get all the light of an even sky, `(1 + |lean|) / 2` and `(1 - |lean|) / 2`.
    /// `knows_sun`: the direction of the sun changes these shares (`card_light.rs`).
    pub(crate) fn light_from_both_sides(&mut self, shader: SocketRef, lighting: usize, knows_sun: bool) -> SocketRef {
        let [albedo, normal, reflectance] = ["Albedo", "Normal", "Reflectance"].map(|name| self.fed(lighting, name));
        // With no link the normal is that of the mesh: no light comes from behind it.
        let Fed::Link(normal) = normal else { return shader };
        let geometry = self.add("ShaderNodeNewGeometry");
        let face = self.output(geometry, "Normal");
        let lean = self.measure("DOT_PRODUCT", &[normal.into(), face.into()], "Lean To The Viewer");

        let missing = self.number("SUBTRACT", &[LEAN.into(), lean.into()], "");
        let push = self.number("MAXIMUM", &[missing.into(), 0.0.into()], "Push To The Viewer");
        let push = self.scaled(face.into(), push.into(), "");
        let near = self.vector("ADD", &[normal.into(), push.into()], "");
        let near = self.vector("NORMALIZE", &[near.into()], "Normal, Side Of The Viewer");
        let share = self.number("ADD", &[1.0.into(), lean.into()], "");
        let near_share = self.number("MINIMUM", &[share.into(), 1.0.into()], "Share, Side Of The Viewer");

        // A Translucent BSDF takes the light from behind its normal.
        let excess = self.number("ADD", &[lean.into(), LEAN.into()], "");
        let push = self.number("MAXIMUM", &[excess.into(), 0.0.into()], "Push From The Viewer");
        let push = self.scaled(face.into(), push.into(), "");
        let far = self.vector("SUBTRACT", &[push.into(), normal.into()], "");
        let far = self.vector("NORMALIZE", &[far.into()], "Normal, Other Side, Turned");
        let share = self.number("SUBTRACT", &[1.0.into(), lean.into()], "");
        let far_share = self.number("MINIMUM", &[share.into(), 1.0.into()], "Share, Other Side");

        let sides = Sides { normal, face, lean, normals: [near, far], shares: [near_share, far_share] };
        let [near_share, far_share] = if knows_sun { self.shares_by_sun(&sides) } else { sides.shares };

        let colour = self.vector_math("MULTIPLY", 2, "Albedo, Side Of The Viewer");
        self.feed(albedo, (colour, 0));
        self.link(near_share, (colour, 1));
        for (name, from) in [("Albedo", (colour, 0)), ("Normal", near)] {
            let input = named_input(self.tree, lighting, name).expect("each lighting group has the inputs of a surface");
            self.tree.relink(self.ptrs, from, input);
        }

        let diffuse = self.diffuse_share(lighting, reflectance);
        let share = self.number("MULTIPLY", &[far_share.into(), diffuse.into()], "");
        let colour = self.vector_math("MULTIPLY", 2, "Albedo, Other Side");
        self.feed(albedo, (colour, 0));
        self.link(share, (colour, 1));
        let through = self.labelled(THROUGH_SHEET, "Light On The Other Side");
        for (name, from) in [("Color", (colour, 0)), ("Normal", far)] {
            let input = self.input(through, name);
            self.link(from, input);
        }
        self.add_shaders(shader, through)
    }

    /// What the surface does not mirror, on the pixels that it draws.
    fn diffuse_share(&mut self, lighting: usize, reflectance: Fed) -> SocketRef {
        let luma = self.measure("DOT_PRODUCT", &[[0.0; 3].into(), LUMA.into()], "Mirrored Share");
        self.feed(reflectance, (luma.0, 0));
        let rest = self.number("SUBTRACT", &[1.0.into(), luma.into()], "");
        let drawn = self.drawn_share(lighting);
        self.number("MULTIPLY", &[rest.into(), drawn.into()], "")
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
pub(crate) mod tests {
    use rustc_hash::FxHashMap;
    use serde_json::{json, Map, Value};
    use starbreaker_blend::node_tree::NodeTree;
    use starbreaker_blend::PtrAlloc;
    use starbreaker_shadergraph::parse_graph;

    use crate::planet::tests::{assert_near, Reader};
    use crate::{Library, MaterialInputs};

    fn tree(changes: Value) -> NodeTree {
        made(changes).1
    }

    /// The material of a graph with these outputs, and the groups that it uses.
    pub(crate) fn made(changes: Value) -> (Library, NodeTree) {
        let mut graph = json!({
            "contract_version": starbreaker_shadergraph::CONTRACT_VERSION,
            "source": {"spirv_hash": "synthetic-0000", "translator_version": "synthetic"},
            "family": "Test", "variant_key": "0123456789",
            "inputs": [
                {"name": "normal", "class": "mesh_attribute", "type": "vector", "attribute": "normal"},
                {"name": "position", "class": "mesh_attribute", "type": "vector", "attribute": "position"},
            ],
            "regions": [], "ops": [],
            "outputs": {"lighting_type": "standard", "albedo": [0.5, 0.25, 1.0], "smoothness": 0.5, "normal": {"input": "normal"}, "reflectance": [0.5, 0.0, 0.0]},
        });
        graph["outputs"].as_object_mut().unwrap().extend(changes.as_object().unwrap().clone());
        let graph = parse_graph(&graph.to_string()).unwrap();
        assert_eq!(crate::refusal(&graph), None);
        let mut library = Library::default();
        let tree = library.material_tree(&mut PtrAlloc::new(0x1000), &graph, MaterialInputs {
            values: &Map::new(), textures: &FxHashMap::default(), instance_wear: 0.0, casts_no_shadow: false, shrinks_textures: false, cull_back: false,
            decal: None, palette: None, slots: &FxHashMap::default(), face: None,
        });
        (library, tree)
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

    /// The light of an even sky on a shader that gets only the side to which its normal leans, for the cosine of that lean.
    fn even_sky(lean: f64) -> f64 {
        0.5 * (1.0 + lean)
    }

    /// Cycles gives a shader only the light from the side of the face to which its normal leans (WOR-4993).
    #[test]
    fn grass_has_a_shader_for_the_light_on_each_side_of_its_face() {
        const ALBEDO: [f64; 3] = [0.5, 0.25, 1.0];
        // What the surface does not mirror: 1 - 0.2126 * 0.5.
        const REST: f64 = 0.8937;
        for discard in [0.0, 1.0] {
            let (library, tree) = made(json!({"grass": 1.0, "discard": discard, "normal": {"input": "position"}}));
            let lighting = tree.nodes().iter().position(|node| node.inputs().any(|socket| socket.name == "Reflectance")).unwrap();
            let through = find(&tree, "ShaderNodeBsdfTranslucent").expect("the other side");
            let input = |reader: &Reader, node: usize, name: &str| reader.input(node, tree.node_ref(node).inputs().position(|socket| socket.name == name).unwrap());
            // The face of the reader looks along z. The graph takes the way from the camera as its normal.
            for lean in [-1.0, -0.6, -0.1, 0.0, 0.1, 0.6, 1.0_f64] {
                let along = (1.0 - lean * lean).sqrt();
                let reader = Reader { library: Some(&library), incoming: [-along, 0.0, -lean], view_distance: 1.0, ..Reader::of_body(&tree, [0.0; 3], &[]) };
                let near = input(&reader, lighting, "Normal");
                let far = input(&reader, through, "Normal").map(|axis| -axis);
                assert!(near[2] > 0.0 && far[2] < 0.0, "lean {lean}: each normal is on its own side: {near:?} {far:?}");
                let keeps = if lean > 0.0 { near } else { far };
                if lean != 0.0 {
                    assert_near(keeps, [along, 0.0, lean]);
                }
                let share = |color: [f64; 3], rest: f64| [0, 1, 2].map(|channel| color[channel] / ALBEDO[channel] / rest);
                let near_share = share(input(&reader, lighting, "Albedo"), 1.0);
                assert_near(near_share, [f64::min(1.0 + lean, 1.0); 3]);
                let far_color = input(&reader, through, "Color");
                if discard == 1.0 {
                    assert_near(far_color, [0.0; 3]);
                    continue;
                }
                let sky = near_share[0] * even_sky(near[2]) + share(far_color, REST)[0] * even_sky(-far[2]);
                assert!((sky - 1.0).abs() < 2e-3, "lean {lean}: light of an even sky {sky}");
            }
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
