//! A sea of water seen from space: [`Builder::water_on_ground`].
//!
//! The rule is that of the shader `PlanetOcean` (`WaterOptics`) from far, checked against a GPU frame of
//! Hurston (WOR-4697). The water is flat, and only the sun lights it: the ground under it is too deep to show,
//! and the light of the sky does not come into it. The light depends on the line of sight:
//!
//! * from the water: `colour * phase / extinction * (1 - F)`, a diffuse surface. The colour goes from that of the
//!   shore to that of the deep water with the depth.
//! * from its surface, the glint: a GGX lobe times F. The lobe has the Fresnel of the half vector in it, so
//!   the game counts the Fresnel two times. The shared surface group has it one time, and it weakens the
//!   diffuse light by its own rule: that is why the water has its own two nodes.
//!
//! The phase needs the angle between the sight and the sun. A node gives a place in the space of another
//! object but not a direction, so three empties ([`GroundAir::sun_axes`]) turn with the sun lamp, one on each axis
//! of the body. The height of a point over each of them, along the way to the sun, gives that way.

use std::f64::consts::PI;

use starbreaker_blend::node_tree::SocketRef;

use crate::builder::{Builder, Constant, Setting};
use crate::planet_air::GroundAir;
use crate::planet_sea::SeaPlace;

/// `PBR_WATER_REFLECTANCE` of the shader, for all water.
const REFLECTANCE: f64 = 0.027;
/// `DISTANT_WATER_GLOSSINESS`: the smoothness at more than 5 km.
const SMOOTHNESS: f64 = 0.84;
/// `INSCATTERING_K`: how far the water scatters forward.
const FORWARD: f64 = 0.6;
/// `EXTINCTION_COEFFICIENT`.
const EXTINCTION: f64 = 0.3;

/// What water looks like, in linear colours.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Water {
    /// The colour where the depth is 0.
    pub shore: [f64; 3],
    pub deep: [f64; 3],
    /// Where the water has the colour `deep`: that far under the level of the sea, in the values of the height map.
    pub full_depth: f64,
}

impl Builder<'_> {
    /// `ground`, a shader, with the water over it. `body` is that of [`Builder::up_from`]. `sunlight` is what the
    /// air lets through of the sun.
    pub(crate) fn water_on_ground(
        &mut self, ground: SocketRef, body: u64, sea: SeaPlace, water: &Water, air: &GroundAir, sunlight: SocketRef,
    ) -> SocketRef {
        let depth = self.number("SUBTRACT", &[sea.level.into(), sea.height.into()], "");
        let depth = self.number("DIVIDE", &[depth.into(), water.full_depth.into()], "");
        let depth = self.number("MINIMUM", &[depth.into(), 1.0.into()], "Depth Share");
        let color = self.mixed(water.shore.into(), water.deep.into(), depth, "Water Colour");

        let sun = self.way_to_sun(air.shell, air.sun_axes);
        let sight = self.sight();
        let to_sun = self.measure("DOT_PRODUCT", &[sight.into(), sun.into()], "Sight To Sun");
        let forward = self.number("MULTIPLY_ADD", &[to_sun.into(), (-FORWARD).into(), 1.0.into()], "");
        let forward = self.number("MULTIPLY", &[forward.into(), forward.into()], "");
        let phase = self.number("DIVIDE", &[((1.0 - FORWARD * FORWARD) / (4.0 * PI * EXTINCTION)).into(), forward.into()], "Water Phase");

        let up = self.up_from(body);
        let down = self.measure("DOT_PRODUCT", &[up.into(), sight.into()], "");
        let facing = self.number("MULTIPLY", &[down.into(), (-1.0).into()], "");
        let fresnel = self.schlick(facing, "Fresnel");
        // The half vector is between the way to the sun and the way to the viewer.
        let half = self.number("MULTIPLY_ADD", &[to_sun.into(), (-0.5).into(), 0.5.into()], "");
        let half = self.number("SQRT", &[half.into()], "");
        let lobe = self.schlick(half, "Fresnel Of Lobe");

        let inside = self.number("SUBTRACT", &[1.0.into(), fresnel.into()], "");
        let inside = self.number("MULTIPLY", &[inside.into(), phase.into()], "");
        let inside = self.scaled(color.into(), inside.into(), "");
        let inside = self.vector("MULTIPLY", &[inside.into(), sunlight.into()], "Water Albedo");
        let diffuse = self.add("ShaderNodeBsdfDiffuse");
        self.link(inside, (diffuse, 0));

        let glint = self.number("MULTIPLY", &[fresnel.into(), lobe.into()], "");
        let glint = self.scaled(sunlight.into(), glint.into(), "Glint");
        let glossy = self.add("ShaderNodeBsdfAnisotropic");
        self.set(glossy, "distribution", Setting::Text("GGX"));
        let input = self.input(glossy, "Color");
        self.link(glint, input);
        let input = self.input(glossy, "Roughness");
        self.set_input(input, Constant::Float(1.0 - SMOOTHNESS));

        let sum = self.add("ShaderNodeAddShader");
        self.link((diffuse, 0), (sum, 0));
        self.link((glossy, 0), (sum, 1));
        let mix = self.labelled("ShaderNodeMixShader", "Ground And Water");
        self.link(sea.is_sea, (mix, 0));
        self.link(ground, (mix, 1));
        self.link((sum, 0), (mix, 2));
        (mix, 0)
    }

    /// The direction to the sun in the space of the object that the three empties `axes` stand on. `shell` is in the
    /// centre of that object, and its +Z points to the sun.
    pub(crate) fn way_to_sun(&mut self, shell: u64, axes: [u64; 3]) -> SocketRef {
        let [center, axes @ ..] = [shell, axes[0], axes[1], axes[2]].map(|object| {
            let coordinates = self.add("ShaderNodeTexCoord");
            self.tree.node_mut(coordinates).id_ptr = object;
            let position = self.output(coordinates, "Object");
            self.split("ShaderNodeSeparateXYZ", position)[2]
        });
        let node = self.labelled("ShaderNodeCombineXYZ", "");
        for (index, height) in axes.into_iter().enumerate() {
            let part = self.number("SUBTRACT", &[center.into(), height.into()], "");
            self.link(part, (node, index));
        }
        self.vector("NORMALIZE", &[(node, 0).into()], "Way To Sun")
    }

    /// The Fresnel of water by the rule of Schlick.
    fn schlick(&mut self, cosine: SocketRef, label: &str) -> SocketRef {
        // The flat faces of the sphere show a little of its far side.
        let cosine = self.number("MAXIMUM", &[cosine.into(), 0.0.into()], "");
        let rest = self.number("SUBTRACT", &[1.0.into(), cosine.into()], "");
        let rest = self.number("POWER", &[rest.into(), 5.0.into()], "");
        self.number("MULTIPLY_ADD", &[rest.into(), (1.0 - REFLECTANCE).into(), REFLECTANCE.into()], label)
    }
}

#[cfg(test)]
mod tests {
    use starbreaker_blend::node_tree::NodeTree;
    use starbreaker_blend::PtrAlloc;

    use super::*;
    use crate::planet::tests::{assert_near, Picture, Reader, AIR};
    use crate::{Ground, Library, PlanetSurface, Sea, SeaLook};

    const WATER: Water = Water { shore: [0.1, 0.2, 0.3], deep: [0.5, 0.4, 0.3], full_depth: 0.1 };

    fn tree() -> NodeTree {
        let sea = Sea { height: "//height.exr", height_size: [4, 2], level: 0.25, look: SeaLook::Water(WATER) };
        let ground = Ground::Rock { climate: "//c.exr", colors: ["//m0.exr", "//m1.exr"] };
        Library::default().planet_tree(&mut PtrAlloc::new(0x1000), &PlanetSurface { ground, sea: Some(sea), reflectance: [0.02; 3], air: AIR })
    }

    fn at(tree: &NodeTree, idname: &str) -> usize {
        tree.nodes().iter().position(|node| node.idname() == idname).unwrap()
    }

    /// The colours of the diffuse and the glossy node where the height map is `height`, on a body with the radius 10.
    /// Up is +X. `viewer` and `sun` are directions in the space of the body.
    fn colors(height: f64, viewer: [f64; 3], sun: [f64; 3]) -> [[f64; 3]; 2] {
        let tree = tree();
        let (heights, light) = (Picture::one([height, 0.0, 0.0]), Picture::one([1.0, 0.5, 0.25]));
        let pictures = [("Height Map", &heights), ("Sun Through Air", &light)];
        let reader = Reader {
            in_shell: [10.0 * (1.0 - sun[0] * sun[0]).sqrt(), 0.0, 10.0 * sun[0]], incoming: viewer, sun: sun.map(|axis| 10.0 * axis),
            ..Reader::of_body(&tree, [10.0, 0.0, 0.0], &pictures)
        };
        ["ShaderNodeBsdfDiffuse", "ShaderNodeBsdfAnisotropic"].map(|idname| reader.input(at(&tree, idname), 0))
    }

    #[test]
    fn the_colour_goes_from_the_shore_to_the_deep_water() {
        // The sun is behind the viewer, and both are straight above: the phase is 0.64 / (4 pi * 1.6^2), over 0.3.
        let above = [1.0, 0.0, 0.0];
        let light = 0.066_315 * (1.0 - 0.027);
        for (height, color) in [(0.25, [0.1, 0.2, 0.3]), (0.2, [0.3, 0.3, 0.3]), (0.15, [0.5, 0.4, 0.3]), (0.0, [0.5, 0.4, 0.3])] {
            let [diffuse, glossy] = colors(height, above, above);
            assert_near(diffuse, [color[0] * light, color[1] * light * 0.5, color[2] * light * 0.25]);
            assert_near(glossy, [0.000_729, 0.000_364_5, 0.000_182_25]);
        }
    }

    #[test]
    fn the_light_depends_on_the_sight_and_the_sun() {
        let side = 0.75f64.sqrt();
        // The mirror point: the viewer and the sun are 60 degrees from up, on both sides. The cosine between the sight
        // and the sun is 0.5, and both Fresnel values are 0.027 + 0.973 / 32.
        let [diffuse, glossy] = colors(0.0, [0.5, side, 0.0], [0.5, -side, 0.0]);
        let (fresnel, phase) = (0.057_406_25, 0.346_459_7);
        assert_near(diffuse, [0.5, 0.2, 0.075].map(|color| color * phase * (1.0 - fresnel)));
        assert_near(glossy, [1.0, 0.5, 0.25].map(|sun| sun * fresnel * fresnel));
        // The sun straight above, and the viewer at the horizon: all is reflected, and the lobe is at 45 degrees.
        let [diffuse, glossy] = colors(0.0, [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        assert_near(diffuse, [0.0; 3]);
        assert_near(glossy, [1.0, 0.5, 0.25].map(|sun| sun * (0.027 + 0.973 * (1.0 - 0.5f64.sqrt()).powi(5))));
    }

    /// The light of the sky is in the surface group, so the water has none.
    #[test]
    fn the_water_covers_the_ground_with_its_sky() {
        let tree = tree();
        let (mix, group) = (at(&tree, "ShaderNodeMixShader"), at(&tree, "ShaderNodeGroup"));
        assert_eq!(tree.source((at(&tree, "ShaderNodeOutputMaterial"), 0)), Some((mix, 0)));
        assert_eq!(tree.node_ref(tree.source((mix, 0)).unwrap().0).label, "Is Sea");
        assert_eq!(tree.source((mix, 1)), Some((group, 0)));
        let (sum, _) = tree.source((mix, 2)).unwrap();
        let parts = [0, 1].map(|input| tree.node_ref(tree.source((sum, input)).unwrap().0).idname());
        assert_eq!(parts, ["ShaderNodeBsdfDiffuse", "ShaderNodeBsdfAnisotropic"]);
    }
}
