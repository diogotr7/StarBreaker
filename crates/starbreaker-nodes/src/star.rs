//! The surface of a star: [`Library::star_tree`].
//!
//! The game draws the disc of a star as one mesh that only gives light, with the same light in each
//! direction: no darker edge, no glow around it (the glow in the game's picture is an effect of its
//! camera). The light is a colour, times an image when the material has one.
//!
//! The star mesh of the game goes round its image two times: `u = 0.5 + atan2(y, x) / pi` and
//! `v = 0.5 - asin(z) / pi`, with `v` from the top row.

use std::f64::consts::PI;

use starbreaker_blend::node_tree::{NodeTree, SocketRef, SocketValue};
use starbreaker_blend::PtrAlloc;

use crate::builder::{Builder, Constant};
use crate::layout::arrange;
use crate::library::Library;
use crate::planet::LINEAR;
use crate::surface::TextureFile;

/// What the material of a star shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StarSurface<'a> {
    /// Linear RGB.
    pub color: [f64; 3],
    /// The factor on the colour.
    pub strength: f64,
    pub image: Option<StarImage<'a>>,
}

/// An image that is a factor on the light. It repeats at its edges.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StarImage<'a> {
    /// The path relative to the `.blend` file (`//...`), with linear texels.
    pub path: &'a str,
    /// The place on the image is `u * matrix[0] + v * matrix[1] + matrix[2]`, with `v` from the top row.
    pub matrix: [[f64; 2]; 3],
}

impl Library {
    /// The tree of a star. The mesh is a sphere around the origin of its object, with the north of the star at +Z.
    pub fn star_tree(&mut self, ptrs: &mut PtrAlloc, surface: &StarSurface) -> NodeTree {
        let mut tree = NodeTree::default();
        let mut builder = Builder { ptrs: &mut *ptrs, tree: &mut tree };
        let emission = builder.add("ShaderNodeEmission");
        match surface.image {
            Some(image) => {
                let uv = builder.star_uv(image.matrix);
                let file = TextureFile { path: image.path.to_string(), color_space: LINEAR };
                let pattern = self.planet_image(&mut builder, &file, uv, "Star Image", "REPEAT");
                let color = builder.vector("MULTIPLY", &[pattern.into(), surface.color.into()], "Star Colour");
                builder.link(color, (emission, 0));
            }
            None => {
                let [red, green, blue] = surface.color.map(|channel| channel as f32);
                builder.tree.set_input((emission, 0), SocketValue::Color([red, green, blue, 1.0])).expect("the colour of a shader");
            }
        }
        builder.set_input((emission, 1), Constant::Float(surface.strength));
        self.surface_output(ptrs, &mut tree, (emission, 0), false, false);
        arrange(&mut tree);
        self.mark_used(&tree);
        tree
    }
}

impl Builder<'_> {
    /// The place on the image of a star, with `v` from the bottom row as Blender reads it.
    fn star_uv(&mut self, [by_u, by_v, offset]: [[f64; 2]; 3]) -> SocketRef {
        let up = self.up();
        let [x, y, latitude] = self.sphere_place(up);
        let longitude = self.number("ARCTAN2", &[y.into(), x.into()], "Longitude");
        let u = self.number("MULTIPLY_ADD", &[longitude.into(), (1.0 / PI).into(), 0.5.into()], "U");
        let v = self.number("MULTIPLY_ADD", &[latitude.into(), (-1.0 / PI).into(), 0.5.into()], "V From Top");
        let mut place = |[from_u, from_v, offset]: [f64; 3], label| {
            let rest = self.number("MULTIPLY_ADD", &[v.into(), from_v.into(), offset.into()], "");
            self.number("MULTIPLY_ADD", &[u.into(), from_u.into(), rest.into()], label)
        };
        let across = place([by_u[0], by_v[0], offset[0]], "Image U");
        let up = place([-by_u[1], -by_v[1], 1.0 - offset[1]], "1 - Image V");
        self.combine(across, up, "Star UV")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::planet::tests::{assert_near, Picture, Reader};

    const PLAIN: [[f64; 2]; 3] = [[1.0, 0.0], [0.0, 1.0], [0.0, 0.0]];

    fn star(image: Option<StarImage>) -> NodeTree {
        Library::default().star_tree(&mut PtrAlloc::new(0x1000), &StarSurface { color: [1.0, 0.5, 0.25], strength: 18.0, image })
    }

    /// The place on the image in the game's own numbers: `v` goes down from the top row.
    fn game_uv(point: [f64; 3], matrix: [[f64; 2]; 3]) -> [f64; 2] {
        let tree = star(Some(StarImage { path: "//noise.exr", matrix }));
        let reader = Reader::of_body(&tree, point, &[]);
        let [u, v, _] = reader.input(reader.node("Star Image"), 0);
        [u, 1.0 - v]
    }

    #[test]
    fn the_image_goes_round_the_star_two_times() {
        assert_near(game_uv([1.0, 0.0, 0.0], PLAIN), [0.5, 0.5]);
        assert_near(game_uv([0.0, 1.0, 0.0], PLAIN), [1.0, 0.5]);
        assert_near(game_uv([0.0, -1.0, 0.0], PLAIN), [0.0, 0.5]);
        // Behind the star, on the two sides of the seam: a whole number of images apart.
        assert_near(game_uv([-1.0, 1e-9, 0.0], PLAIN), [1.5, 0.5]);
        assert_near(game_uv([-1.0, -1e-9, 0.0], PLAIN), [-0.5, 0.5]);
        // 45 degrees around and 30 degrees north, on a star of any radius.
        let (sin, cos) = (45f64.to_radians().sin(), 30f64.to_radians().cos());
        assert_near(game_uv([700.0 * cos * sin, 700.0 * cos * sin, 350.0], PLAIN), [0.75, 1.0 / 3.0]);
        for (z, row) in [(1.0, 0.0), (-1.0, 1.0)] {
            let [u, v] = game_uv([0.0, 0.0, z], PLAIN);
            assert!(u.is_finite() && (v - row).abs() < 1e-6, "{u} {v}");
        }
    }

    #[test]
    fn the_matrix_of_the_material_moves_the_image() {
        // (0.5, 0.5) and (1.0, 0.5): 6 images across, 4 down, moved.
        let tiled = [[6.0, 0.0], [0.0, 4.0], [0.25, 0.125]];
        assert_near(game_uv([1.0, 0.0, 0.0], tiled), [3.25, 2.125]);
        assert_near(game_uv([0.0, 1.0, 0.0], tiled), [6.25, 2.125]);
        // A quarter turn: u goes down the image, v goes across it to the left.
        assert_near(game_uv([0.0, 1.0, 0.0], [[0.0, 1.0], [-1.0, 0.0], [0.0, 0.0]]), [-0.5, 1.0]);
    }

    #[test]
    fn the_light_is_the_image_times_the_colour() {
        let tree = star(Some(StarImage { path: "//noise.exr", matrix: PLAIN }));
        let noise = Picture::one([0.8, 0.6, 0.4]);
        let pictures = [("Star Image", &noise)];
        let reader = Reader::of_body(&tree, [1.0, 0.0, 0.0], &pictures);
        let emission = |tree: &NodeTree| tree.nodes().iter().position(|node| node.idname() == "ShaderNodeEmission").unwrap();
        assert_near(reader.input(emission(&tree), 0), [0.8, 0.3, 0.1]);
        assert_near(reader.input(emission(&tree), 1), [18.0; 3]);

        let plain = star(None);
        let value = |index| plain.node_ref(emission(&plain)).inputs().nth(index).unwrap().value;
        assert_eq!((value(0), value(1)), (SocketValue::Color([1.0, 0.5, 0.25, 1.0]), SocketValue::Float(18.0)));
        assert_eq!(plain.nodes().len(), 2, "a light and an output");
    }
}
