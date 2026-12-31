//! The sea of a planet or moon seen from space: [`Sea`]. [`Library::sea_place`] has the nodes for its place,
//! [`Library::ice_on_ground`] those of a frozen sea; [`crate::planet_water`] has those of water.
//!
//! The sea is where the height map is under the level of the sea. A frozen sea is ice, and an image says how much
//! of it is under snow. The two have a colour, a reflectance and a smoothness each. The exporter
//! (`starbreaker-3d`, `planet/sea.rs`) says where the numbers come from.
//!
//! The game reads the height at texel `u * width` and mixes it with the next one. A Blender image has
//! the centre of a texel half a texel further on, so the address here is moved by that.

use starbreaker_blend::node_tree::SocketRef;

use crate::builder::{Builder, Operand, Setting};
use crate::library::Library;
use crate::planet::GROUND_HEIGHT;
use crate::planet_water::Water;
use crate::surface::TextureFile;

/// What one part of the sea looks like, in linear colours.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SeaPart {
    pub albedo: [f64; 3],
    pub reflectance: [f64; 3],
    pub smoothness: f64,
}

/// A sea. The images have the same places as the climate map; their paths are relative to the `.blend` file.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sea<'a> {
    /// The height map, 0 to 1 in red.
    pub height: &'a str,
    /// The width and the height of that image in pixels.
    pub height_size: [u32; 2],
    /// The sea is where the height map is under this.
    pub level: f64,
    pub look: SeaLook<'a>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SeaLook<'a> {
    Ice(Ice<'a>),
    Water(Water),
}

/// A frozen sea.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ice<'a> {
    /// The image that says how much of the ice is under snow.
    pub snow_share: &'a str,
    pub ice: SeaPart,
    /// The albedo that the ice goes to where some snow lies on it.
    pub ice_under_snow: [f64; 3],
    pub snow: SeaPart,
}

/// Where the sea is.
#[derive(Clone, Copy)]
pub(crate) struct SeaPlace {
    /// The value of the height map.
    pub(crate) height: SocketRef,
    /// The sea is where the height is under this.
    pub(crate) level: f64,
    /// 1 on the sea, 0 on land.
    pub(crate) is_sea: SocketRef,
}

/// The ground with the ice on it.
pub(crate) struct IceAndGround {
    pub(crate) albedo: SocketRef,
    pub(crate) reflectance: SocketRef,
    pub(crate) smoothness: SocketRef,
}

impl Library {
    /// `uv` is the place on the global maps.
    pub(crate) fn sea_place(&mut self, builder: &mut Builder, uv: SocketRef, sea: &Sea) -> SeaPlace {
        let [right, down] = sea.height_size.map(|size| 0.5 / f64::from(size));
        let at = builder.vector("ADD", &[uv.into(), [right, -down, 0.0].into()], "Height Map UV");
        let height = self.planet_image(builder, &TextureFile::data(sea.height.to_string()), at, "Height Map", "REPEAT");
        let [height, ..] = builder.split("ShaderNodeSeparateColor", height);
        builder.under_level(height, sea.level)
    }

    /// The ice over a ground of the colour `albedo` with no smoothness. `uv` is the place on the global maps.
    pub(crate) fn ice_on_ground(
        &mut self, builder: &mut Builder, uv: SocketRef, is_sea: SocketRef, sea: &Ice, albedo: SocketRef, reflectance: [f64; 3],
    ) -> IceAndGround {
        let snow = self.planet_image(builder, &TextureFile::data(sea.snow_share.to_string()), uv, "Snow On Ice", "REPEAT");
        let [snow, ..] = builder.split("ShaderNodeSeparateColor", snow);

        let ice = builder.mixed(sea.ice.albedo.into(), sea.ice_under_snow.into(), snow, "Ice Albedo");
        let color = builder.mixed(ice.into(), sea.snow.albedo.into(), snow, "Sea Albedo");
        let shine = builder.mixed(sea.ice.reflectance.into(), sea.snow.reflectance.into(), snow, "Sea Reflectance");
        let more = builder.number("MULTIPLY_ADD", &[snow.into(), (sea.snow.smoothness - sea.ice.smoothness).into(), sea.ice.smoothness.into()], "Sea Smoothness");
        IceAndGround {
            albedo: builder.mixed(albedo.into(), color.into(), is_sea, "Ground And Sea Albedo"),
            reflectance: builder.mixed(reflectance.into(), shine.into(), is_sea, "Ground And Sea Reflectance"),
            smoothness: builder.number("MULTIPLY", &[more.into(), is_sea.into()], "Ground And Sea Smoothness"),
        }
    }
}

impl Builder<'_> {
    fn under_level(&mut self, height: SocketRef, level: f64) -> SeaPlace {
        let is_sea = self.number("GREATER_THAN", &[level.into(), height.into()], "Is Sea");
        SeaPlace { height, level, is_sea }
    }

    /// The place of the sea on the mesh of an area: the mesh has the height, with that of the ground tiles in it.
    pub(crate) fn area_sea_place(&mut self, sea: &Sea) -> SeaPlace {
        let height = self.labelled("ShaderNodeAttribute", GROUND_HEIGHT);
        self.set(height, "attribute_name", Setting::Text(GROUND_HEIGHT));
        let height = self.output(height, "Fac");
        self.under_level(height, sea.level)
    }

    /// `a` where `part` is 0, `b` where it is 1.
    pub(crate) fn mixed(&mut self, a: Operand, b: Operand, part: SocketRef, label: &str) -> SocketRef {
        let rest = self.number("SUBTRACT", &[1.0.into(), part.into()], "");
        let [a, b] = [(a, rest), (b, part)].map(|(value, part)| self.scaled(value, part.into(), ""));
        self.vector("ADD", &[a.into(), b.into()], label)
    }
}

#[cfg(test)]
mod tests {
    use starbreaker_blend::PtrAlloc;

    use super::*;
    use crate::planet::tests::{Picture, Reader, assert_near, AIR};
    use crate::{Ground, PlanetSurface};

    const GROUND: [f64; 3] = [0.9, 0.8, 0.7];
    const SEA: Sea = Sea {
        height: "//height.exr", height_size: [4, 2], level: 0.25,
        look: SeaLook::Ice(Ice {
            snow_share: "//snow.png",
            ice: SeaPart { albedo: [0.0, 0.1, 0.2], reflectance: [0.05; 3], smoothness: 0.8 },
            ice_under_snow: [0.4, 0.5, 0.6],
            snow: SeaPart { albedo: [0.8, 0.9, 1.0], reflectance: [0.03; 3], smoothness: 0.4 },
        }),
    };

    /// Albedo, reflectance and smoothness at a point of a body with these heights and this share of snow.
    fn look(point: [f64; 3], heights: [f64; 8], snow: f64) -> [[f64; 3]; 3] {
        let surface = PlanetSurface {
            ground: Ground::Rock { climate: "//c.exr", colors: ["//m0.exr", "//m1.exr"] }, sea: Some(SEA), reflectance: [0.02; 3], air: AIR,
        };
        let tree = Library::default().planet_tree(&mut PtrAlloc::new(0x1000), &surface);
        let heights = Picture { size: [4, 2], texels: heights.map(|height| [height, 0.0, 0.0]).to_vec() };
        let (climate, table, snow) = (Picture::one([0.5, 0.5, 0.0]), Picture::one(GROUND), Picture::one([snow; 3]));
        let pictures = [
            ("Climate Map", &climate), ("Colour Table Mip 0", &table), ("Colour Table Mip 1", &table), ("Height Map", &heights), ("Snow On Ice", &snow),
        ];
        let reader = Reader::of_body(&tree, point, &pictures);
        let lighting = tree.nodes().iter().position(|node| node.idname() == "ShaderNodeGroup").unwrap();
        let input = |name: &str| reader.input(lighting, tree.node_ref(lighting).inputs().position(|socket| socket.name == name).unwrap());
        [reader.input(reader.node("Sunlit Albedo"), 0), input("Reflectance"), input("Smoothness")]
    }

    #[test]
    fn the_sea_is_under_its_level_and_has_ice_and_snow() {
        let at = [0.0, -1.0, 0.0];
        let [low, high] = [[0.2499; 8], [0.2501; 8]];
        assert_eq!(look(at, high, 1.0).map(|value| value[0]), [0.9, 0.02_f32.into(), 0.0], "land keeps its colour and has no smoothness");
        for (snow, color, reflectance, smoothness) in [(0.0, [0.0, 0.1, 0.2], 0.05, 0.8), (1.0, [0.8, 0.9, 1.0], 0.03, 0.4), (0.5, [0.5, 0.6, 0.7], 0.04, 0.6)] {
            let [albedo, shine, smooth] = look(at, low, snow);
            assert_near(albedo, color);
            assert_near(shine, [reflectance; 3]);
            assert_near(smooth, [smoothness; 3]);
        }
    }

    /// The game reads texel 0 at `u = 0`, not at its centre.
    #[test]
    fn the_height_is_read_from_the_corner_of_a_texel() {
        // Only column 1 of the first row is low. In the game it is at u = 1/4, v = 0 from the top; here the place is a little north of the equator.
        let heights = [1.0, 0.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0];
        let point = |u: f64, v: f64| {
            let (longitude, latitude) = ((u - 0.5) * std::f64::consts::TAU, (0.5 - v) * std::f64::consts::PI);
            [-longitude.cos() * latitude.cos(), -longitude.sin() * latitude.cos(), latitude.sin()]
        };
        let is_sea = |u: f64, v: f64| look(point(u, v), heights, 0.0)[2][0] > 0.0;
        // The height is 1 - (1 - 4 |u - 1/4|) (1 - 2 v): under 0.25 only within 0.0625 of the column and 0.125 of the row.
        assert!(is_sea(0.25, 0.01) && is_sea(0.30, 0.01) && is_sea(0.20, 0.01) && is_sea(0.25, 0.12));
        assert!(!is_sea(0.32, 0.01) && !is_sea(0.18, 0.01) && !is_sea(0.25, 0.13) && !is_sea(0.375, 0.25));
    }
}
