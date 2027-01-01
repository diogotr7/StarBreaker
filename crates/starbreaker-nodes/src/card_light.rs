//! The light of the sun on the cards of a far tree: [`Library::light_cards_by_normal`].
//!
//! Such a card is a flat picture of a whole tree, and the game lights each leaf of it by its normal in the texture: `max(0, N.L)`, also when the
//! sun stands behind the flat card. Cycles gives a shader only the light from the side of the face to which its normal leans. The two shaders of
//! grass (`Builder::light_from_both_sides`) get that light, but too much of it: the one on the other side has its normal in the face, so it also
//! lights leaves that look away from the sun (WOR-5040). No sum of such shaders is narrow enough, so the nodes need the direction of the sun. A
//! placed object has it as an attribute of the instance.
//!
//! When the sun and the normal `N` are on two sides of the face, the shader on the side of the sun, with the normal `M`, gets the share
//! `max(0, N.L) / M.L` of the colour. It is never more than 1. The sun does not reach the shader on the side of `N`, so that one gives the rest of
//! the light of an even sky. When both are on one side, the shares of grass are right. They also stay when there is no sun: a model that no planet
//! has placed has no attribute, which is then 0.

use starbreaker_blend::node_tree::{NodeTree, SocketRef};
use starbreaker_blend::PtrAlloc;

use crate::builder::{Builder, Setting};
use crate::layout::arrange;
use crate::library::Library;
use crate::object_air::TO_SUN;

/// The two shaders of a surface that gets light on both sides of its face.
pub(crate) struct Sides {
    /// The normal of the surface, the one of its face, which looks to the viewer, and the cosine between them.
    pub(crate) normal: SocketRef,
    pub(crate) face: SocketRef,
    pub(crate) lean: SocketRef,
    /// The normal of the shader on the side of the viewer and, turned round, that of the one on the other side.
    pub(crate) normals: [SocketRef; 2],
    /// The share of the colour that each of them has under an even sky.
    pub(crate) shares: [SocketRef; 2],
}

impl Library {
    /// Light the surface of the finished `tree` by its normal alone, with the sun on any side of the face. The material needs
    /// `use_bump_map_correction` of Cycles off.
    pub fn light_cards_by_normal(&mut self, ptrs: &mut PtrAlloc, tree: &mut NodeTree) {
        for (surface, _) in self.surfaces(tree) {
            let mut builder = Builder { ptrs: &mut *ptrs, tree: &mut *tree };
            let lit = builder.light_from_both_sides((surface, 0), surface, true);
            // With no link the normal is that of the mesh, and there is no light to add.
            if lit != (surface, 0) {
                // The sum reads the surface, and all others read the sum.
                builder.tree.redirect((surface, 0), lit);
                builder.tree.relink(builder.ptrs, (surface, 0), (lit.0, 0));
            }
        }
        arrange(tree);
        self.mark_used(tree);
    }
}

impl Builder<'_> {
    /// The shares of the colour of the two shaders that give `max(0, N.L)` of the sun, and all the light of an even sky.
    pub(crate) fn shares_by_sun(&mut self, sides: &Sides) -> [SocketRef; 2] {
        let Sides { normal, face, lean, normals: [near, far], shares } = *sides;
        let attribute = self.labelled("ShaderNodeAttribute", TO_SUN);
        self.set(attribute, "attribute_type", Setting::Text("INSTANCER"));
        self.set(attribute, "attribute_name", Setting::Text(TO_SUN));
        let to_sun = self.output(attribute, "Vector");
        let sun_side = self.measure("DOT_PRODUCT", &[face.into(), to_sun.into()], "");
        let same_side = self.number("MULTIPLY", &[sun_side.into(), lean.into()], "");
        let is_across = self.number("LESS_THAN", &[same_side.into(), 0.0.into()], "Sun On The Other Side Than The Normal");
        let leans_near = self.number("GREATER_THAN", &[lean.into(), 0.0.into()], "Leans To The Viewer");

        let light = self.measure("DOT_PRODUCT", &[normal.into(), to_sun.into()], "");
        let light = self.number("MAXIMUM", &[light.into(), 0.0.into()], "Sunlight In The Game");
        let toward = self.mixed(near.into(), far.into(), leans_near, "Normal, Side Of The Sun");
        let got = self.measure("DOT_PRODUCT", &[toward.into(), to_sun.into()], "");
        // The normal of the other side is turned round.
        let got = self.number("ABSOLUTE", &[got.into()], "Sunlight Of The Shader");
        let part = self.number("DIVIDE", &[light.into(), got.into()], "Share, Side Of The Sun");

        // An even sky gives (1 + |lean|) / 2 to the shader with the normal, and 1 / 2 to the one with its normal in the face.
        let left = self.number("SUBTRACT", &[2.0.into(), part.into()], "");
        let leans = self.number("ABSOLUTE", &[lean.into()], "");
        let gets = self.number("ADD", &[leans.into(), 1.0.into()], "");
        let rest = self.number("DIVIDE", &[left.into(), gets.into()], "Share, Side Of The Normal");

        let across = [(part, rest), (rest, part)].map(|(from, to)| self.between(from, to, leans_near, ""));
        [0, 1].map(|side| self.between(shares[side], across[side], is_across, "Share By The Sun"))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use starbreaker_blend::node_tree::NodeTree;
    use starbreaker_blend::PtrAlloc;

    use super::TO_SUN;
    use crate::group_copy::named_input;
    use crate::planet::tests::{assert_near, Reader};
    use crate::relief::active_output;
    use crate::translucent::tests::made;
    use crate::Library;

    const ALBEDO: [f64; 3] = [0.5, 0.25, 1.0];
    /// What the surface does not mirror: 1 - 0.2126 * 0.5.
    const REST: f64 = 0.8937;

    /// The graph takes the way from the camera as its normal. The face of the reader looks along z.
    fn card() -> (Library, NodeTree) {
        let (mut library, mut tree) = made(json!({"translucency": [0.5, 0.8, 0.25], "normal": {"input": "position"}}));
        library.light_cards_by_normal(&mut PtrAlloc::new(0x10_0000), &mut tree);
        (library, tree)
    }

    fn surface(library: &Library, tree: &NodeTree) -> usize {
        let [(surface, _)] = library.surfaces(tree)[..] else { panic!("one surface") };
        surface
    }

    fn other_side(tree: &NodeTree) -> usize {
        tree.nodes().iter().position(|node| node.label == "Light On The Other Side").expect("the other side")
    }

    fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
        a.iter().zip(b).map(|(a, b)| a * b).sum()
    }

    fn direction(height: f64, turn: f64) -> [f64; 3] {
        let (along, turn) = ((1.0 - height * height).sqrt(), turn.to_radians());
        [along * turn.cos(), along * turn.sin(), height]
    }

    /// The sunlight and the light of an even sky on a leaf. Cycles gives a shader `max(0, N.L)`, but only from the side of the face to which its
    /// normal leans.
    fn light(library: &Library, tree: &NodeTree, normal: [f64; 3], sun: Option<[f64; 3]>) -> [f64; 2] {
        let instance: Vec<_> = sun.into_iter().map(|sun| (TO_SUN, sun)).collect();
        let reader = Reader { library: Some(library), instance: &instance, incoming: normal.map(|axis| -axis), view_distance: 1.0, ..Reader::of_body(tree, [0.0; 3], &[]) };
        let input = |node: usize, name: &str| reader.input(node, named_input(tree, node, name).unwrap().1);
        let (near, far) = (surface(library, tree), other_side(tree));
        // A Translucent BSDF takes the light from behind its normal.
        let sides = [(input(near, "Albedo"), 1.0, input(near, "Normal"), 1.0), (input(far, "Color"), REST, input(far, "Normal").map(|axis| -axis), -1.0)];
        let mut sum = [0.0; 2];
        for (colour, rest, normal, side) in sides {
            assert!(normal[2] * side > 0.0, "each normal is on its own side: {normal:?}");
            let share = [0, 1, 2].map(|channel| colour[channel] / ALBEDO[channel] / rest);
            assert_near(share, [share[0]; 3]);
            assert!(share[0] >= 0.0, "{share:?}");
            sum[0] += sun.filter(|sun| sun[2] * side > 0.0).map_or(0.0, |sun| share[0] * dot(normal, sun).max(0.0));
            sum[1] += share[0] * 0.5 * (1.0 + normal[2] * side);
        }
        sum
    }

    #[test]
    fn the_sun_lights_a_card_by_its_normal_alone_on_both_sides() {
        let (library, tree) = card();
        let mut lit_from_behind = 0;
        for (number, lean) in [-1.0, -0.9, -0.5, -0.1, 0.0, 0.1, 0.5, 0.9, 1.0].into_iter().enumerate() {
            for height in [-0.95, -0.6, -0.2, -0.03, 0.03, 0.2, 0.6, 0.95] {
                for turn in [0.0, 50.0, 85.0, 95.0, 140.0, 180.0] {
                    let (normal, sun) = (direction(lean, 20.0 * number as f64), direction(height, 20.0 * number as f64 + turn));
                    let [sunlight, sky] = light(&library, &tree, normal, Some(sun));
                    let wanted = dot(normal, sun).max(0.0);
                    assert!((sunlight - wanted).abs() < 2e-3, "normal {normal:?}, sun {sun:?}: {sunlight}, not {wanted}");
                    assert!((sky - 1.0).abs() < 2e-3, "normal {normal:?}, sun {sun:?}: light of an even sky {sky}");
                    lit_from_behind += usize::from(wanted > 0.1 && lean * height < 0.0);
                }
            }
        }
        assert!(lit_from_behind > 20, "{lit_from_behind}");
    }

    /// As in the file of the models: the shares are those of grass.
    #[test]
    fn a_card_that_no_planet_has_placed_has_the_light_of_grass() {
        let (library, tree) = card();
        for lean in [-0.6, 0.1, 0.6] {
            let [_, sky] = light(&library, &tree, direction(lean, 0.0), None);
            assert!((sky - 1.0).abs() < 2e-3, "{sky}");
            let normal = direction(lean, 0.0);
            let reader = Reader { library: Some(&library), incoming: normal.map(|axis| -axis), view_distance: 1.0, ..Reader::of_body(&tree, [0.0; 3], &[]) };
            let near = reader.input(surface(&library, &tree), named_input(&tree, surface(&library, &tree), "Albedo").unwrap().1);
            assert_near(near, ALBEDO.map(|channel| channel * f64::min(1.0 + lean, 1.0)));
        }
    }

    /// The light through the leaf stays, and everything that read the surface reads the sum.
    #[test]
    fn the_light_of_the_other_side_is_added_to_all_that_the_card_had() {
        let (library, tree) = card();
        let surface = surface(&library, &tree);
        let readers = |from: usize| -> Vec<usize> {
            let inputs = (0..tree.nodes().len()).flat_map(|node| (0..tree.node_ref(node).inputs().len()).map(move |index| (node, index)));
            inputs.filter(|input| tree.source(*input) == Some((from, 0))).map(|(node, _)| node).collect()
        };
        let [both] = readers(surface)[..] else { panic!("one reader of the surface") };
        assert_eq!(tree.source((both, 1)), Some((other_side(&tree), 0)));
        let [all] = readers(both)[..] else { panic!("one reader of the sum") };
        let through = tree.source((all, 1)).unwrap().0;
        assert_eq!(tree.node_ref(through).label, "Light Through The Sheet");
        assert_eq!(tree.source((active_output(&tree).unwrap(), 0)), Some((all, 0)));
    }
}
