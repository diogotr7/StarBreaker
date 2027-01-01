//! The gap between a surface and the shadow that it gives in the game: [`Library::add_shadow_gap`].
//!
//! The game compares the depth of a point with the one in the shadow map, and moves that depth away from the sun by a bias, so that a
//! surface gives no shadow on itself. So a surface nearer to the point than the bias gives no shadow. Shadows in Cycles are exact. On a far
//! tree, which is some cards that stand across each other, the exact shadow of one card hides the light on the next (WOR-5040).
//!
//! The gap along the ray to the sun is `texel * (tan(MAX_ANGLE) + SLOPE * tan(angle))`. `angle` is the one between the normal of the surface
//! that gives the shadow and the sun. `texel` is the width of a texel of the shadow map: some pixels of the picture at that distance, by a
//! setting in the game data. The code that puts the three numbers together was not found: the formula comes from their names and help texts.
//! On 28 far spruces in frames of two places it explains the light as well as the best fit of both factors (WOR-5057). Left out are the
//! upper limit of the bias, its random part, and that a texel has one size in each part of the shadow map.

use starbreaker_blend::node_tree::NodeTree;
use starbreaker_blend::PtrAlloc;

use crate::builder::Builder;
use crate::emit::pixel_angle;
use crate::layout::arrange;
use crate::library::Library;
use crate::relief::active_output;

/// `r_ShadowBiasSunSlopeMultiplier`. This and [`MAX_ANGLE`] are start values in the program (5.0.205.33738). They are not in the game data: none
/// of its 65 `.cfg` and `.ini` files sets a shadow bias.
const SLOPE: f64 = 1.5;
/// `r_ShadowBiasSunConstMaxAngle`, in degrees. Its factor `r_ShadowBiasSunConstLinearMultiplier` is 1.
const MAX_ANGLE: f64 = 18.0;

impl Library {
    /// Let a shadow ray through the surface of the finished `tree` when it is shorter than the gap of the game. `texel`: the width of a texel
    /// of the shadow map in pixels of the picture. A tree that draws nothing stays as it is.
    pub fn add_shadow_gap(&mut self, ptrs: &mut PtrAlloc, tree: &mut NodeTree, texel: f64) {
        let Some((output, surface)) = active_output(tree).and_then(|output| Some((output, tree.source((output, 0))?))) else { return };
        let mut builder = Builder { ptrs: &mut *ptrs, tree: &mut *tree };
        let camera = builder.add("ShaderNodeCameraData");
        let distance = builder.output(camera, "View Distance");
        let [perspective, orthographic] = pixel_angle(&mut builder, 0);
        let pixel = builder.number("MULTIPLY_ADD", &[distance.into(), perspective.into(), orthographic.into()], "Pixel Size");
        let texel = builder.number("MULTIPLY", &[pixel.into(), texel.into()], "Texel Of The Shadow Map");

        // All lengths are times the cosine, which is 0 for a card that the ray only touches: so there is no division.
        let geometry = builder.add("ShaderNodeNewGeometry");
        let [face, along] = ["True Normal", "Incoming"].map(|name| builder.output(geometry, name));
        let cosine = builder.measure("DOT_PRODUCT", &[face.into(), along.into()], "");
        let cosine = builder.number("ABSOLUTE", &[cosine.into()], "Cosine To The Sun");
        let square = builder.number("MULTIPLY", &[cosine.into(), cosine.into()], "");
        let sine = builder.number("SUBTRACT", &[1.0.into(), square.into()], "");
        let sine = builder.number("SQRT", &[sine.into()], "Sine To The Sun");
        let slope = builder.number("MULTIPLY", &[sine.into(), SLOPE.into()], "Bias By The Slope");
        let bias = builder.number("MULTIPLY_ADD", &[cosine.into(), MAX_ANGLE.to_radians().tan().into(), slope.into()], "Bias In Texels");
        let gap = builder.number("MULTIPLY", &[texel.into(), bias.into()], "Shadow Gap x Cosine");

        let path = builder.add("ShaderNodeLightPath");
        let [length, is_shadow] = ["Ray Length", "Is Shadow Ray"].map(|name| builder.output(path, name));
        let depth = builder.number("MULTIPLY", &[length.into(), cosine.into()], "Ray Length x Cosine");
        let is_near = builder.number("LESS_THAN", &[depth.into(), gap.into()], "");
        let is_let_through = builder.number("MULTIPLY", &[is_near.into(), is_shadow.into()], "In The Shadow Gap");
        let clear = (builder.clear(""), 0);
        let surface = builder.mix_shader(is_let_through, surface, clear, "Shadow Gap");
        builder.tree.relink(builder.ptrs, surface, (output, 0));
        arrange(tree);
        self.mark_used(tree);
    }
}

#[cfg(test)]
mod tests {
    use starbreaker_blend::node_tree::NodeTree;
    use starbreaker_blend::PtrAlloc;

    use crate::planet::tests::Reader;
    use crate::{HandMadeSurface, Library};

    fn find(tree: &NodeTree, label: &str) -> usize {
        tree.nodes().iter().position(|node| node.label == label).unwrap_or_else(|| panic!("no node {label}"))
    }

    fn output(tree: &NodeTree) -> usize {
        tree.nodes().iter().position(|node| node.idname() == "ShaderNodeOutputMaterial").unwrap()
    }

    #[test]
    fn a_short_shadow_ray_goes_through_and_all_others_see_the_surface() {
        let (mut library, mut ptrs) = (Library::default(), PtrAlloc::new(0x1000));
        let mut tree = library.surface_tree(&mut ptrs, &HandMadeSurface::default());
        let surface = tree.source((output(&tree), 0)).unwrap();
        library.add_shadow_gap(&mut ptrs, &mut tree, 3.0);

        let mix = find(&tree, "Shadow Gap");
        assert_eq!(tree.source((output(&tree), 0)), Some((mix, 0)));
        assert_eq!(tree.source((mix, 1)), Some(surface));
        assert_eq!(tree.node_ref(tree.source((mix, 2)).unwrap().0).idname(), "ShaderNodeBsdfTransparent");

        // A pixel is 0.001 of the distance.
        let camera = [("Pixel Size (persp, X)", [0.001; 3]), ("Pixel Size (ortho, X)", [0.0; 3])];
        let no_camera = [("Pixel Size (persp, X)", [0.0; 3]), ("Pixel Size (ortho, X)", [0.0; 3])];
        let passes = |camera: &[(&str, [f64; 3])], angle: f64, view_distance: f64, ray_length: f64, is_shadow_ray: bool| {
            let (sine, cosine) = angle.to_radians().sin_cos();
            let reader = Reader { instance: camera, incoming: [sine, 0.0, cosine], view_distance, ray_length, is_shadow_ray, ..Reader::of_body(&tree, [0.0; 3], &[]) };
            reader.input(mix, 0)[0]
        };
        // texel * (tan 18 + 1.5 * tan angle), for the sides of the card and for two distances.
        for (angle, distance, gap) in [(0.0, 400.0, 0.3899), (45.0, 400.0, 2.1899), (135.0, 400.0, 2.1899), (45.0, 100.0, 0.547_475), (80.0, 100.0, 2.6495)] {
            assert_eq!([0.99, 1.01].map(|part| passes(&camera, angle, distance, part * gap, true)), [1.0, 0.0], "{angle} degrees at {distance}");
            assert_eq!(passes(&camera, angle, distance, 0.01 * gap, false), 0.0, "a ray of another kind");
        }
        assert_eq!(passes(&no_camera, 45.0, 400.0, 0.001, true), 0.0, "a picture of no size has no texel");
    }
}
