//! The surface of a planet or moon seen from space: [`Library::planet_tree`].
//!
//! The rule of the game's far pass (`PlanetTerrain`, tech v4 and v5): the direction from the centre
//! gives a longitude and a latitude, they address the climate map, and its two values address the
//! colour table of the ground. The game reads the table half-way between its mips 0 and 1, so the
//! colour is the mean of the two. The surface has no smoothness, and the reflectance of its `.mtl`.
//! The air ([`crate::planet_air`]) dims the sun on it and lights it from the sky. A sea of ice
//! ([`crate::planet_sea`]) or water ([`crate::planet_water`]) covers the low ground.
//!
//! The rows of an image go up from the bottom in Blender and down from the top in the game, so each
//! `v` of the game is `1 - v` here.
//!
//! A gas giant ([`Ground::Gas`]) has no climate: the green value of its cloud map is a place on the
//! first row of its tint gradient, and the colour there is the colour of the body.

use std::f64::consts::{PI, TAU};

use starbreaker_blend::node_tree::{NodeTree, SocketRef};
use starbreaker_blend::PtrAlloc;

use crate::builder::{Builder, Constant, Operand, Setting};
use crate::layout::arrange;
use crate::library::{ImageKind, Library};
use crate::planet_air::GroundAir;
use crate::planet_sea::{Sea, SeaLook};
use crate::surface::TextureFile;

const SURFACE_GROUP: &str = "SB To Principled Standard";
/// The colour space of the colour images and of the air: the exporter has made their texels linear.
pub(crate) const LINEAR: &str = "Linear Rec.709";

/// What the material of a body reads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlanetSurface<'a> {
    pub ground: Ground<'a>,
    pub sea: Option<Sea<'a>>,
    /// `Specular` of the terrain material.
    pub reflectance: [f64; 3],
    pub air: GroundAir<'a>,
}

/// The images that give the colour of a body. The paths are relative to the `.blend` file (`//...`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ground<'a> {
    Rock {
        /// The climate map: red and green are the column and the row of the table.
        climate: &'a str,
        /// The mips 0 and 1 of the colour table, with linear texels.
        colors: [&'a str; 2],
    },
    Gas {
        /// The cloud map: green is the place on the gradient.
        clouds: &'a str,
        /// The gradient from left to right, with linear texels. Only its first row counts.
        tint: &'a str,
    },
}

impl Library {
    /// The tree of a body. The mesh is a sphere around the origin of its object, with the north of
    /// the body at +Z.
    pub fn planet_tree(&mut self, ptrs: &mut PtrAlloc, surface: &PlanetSurface) -> NodeTree {
        let mut tree = NodeTree::default();
        let mut builder = Builder { ptrs: &mut *ptrs, tree: &mut tree };
        let uv = builder.map_uv();
        let albedo = match surface.ground {
            Ground::Rock { climate, colors } => self.rock_color(&mut builder, uv, climate, colors),
            Ground::Gas { clouds, tint } => self.gas_color(&mut builder, uv, clouds, tint),
        };
        let sea = surface.sea.map(|sea| (self.sea_place(&mut builder, uv, &sea), sea.look));
        let ice = match sea {
            Some((place, SeaLook::Ice(ice))) => Some(self.ice_on_ground(&mut builder, uv, place.is_sea, &ice, albedo, surface.reflectance)),
            _ => None,
        };
        let albedo = ice.as_ref().map_or(albedo, |ice| ice.albedo);
        let light = self.air_on_ground(&mut builder, &surface.air, albedo);

        let lighting = self.fixed_node(&mut builder, SURFACE_GROUP, "");
        let geometry = builder.add("ShaderNodeNewGeometry");
        let normal = builder.output(geometry, "Normal");
        let input = |builder: &Builder, name: &str| {
            let index = builder.tree.node_ref(lighting).inputs().position(|socket| socket.name == name);
            (lighting, index.unwrap_or_else(|| panic!("{SURFACE_GROUP} has no input {name}")))
        };
        for (name, from) in [("Albedo", light.sunlit), ("Normal", normal), ("Emission", light.sky)] {
            let to = input(&builder, name);
            builder.link(from, to);
        }
        let (smoothness, reflectance) = match ice {
            Some(ice) => (Operand::from(ice.smoothness), Operand::from(ice.reflectance)),
            None => (0.0.into(), surface.reflectance.into()),
        };
        for (name, value) in [("Smoothness", smoothness), ("Reflectance", reflectance), ("Alpha", 1.0.into())] {
            let to = input(&builder, name);
            builder.connect(value, to);
        }
        let shader = match sea {
            Some((place, SeaLook::Water(water))) => builder.water_on_ground((lighting, 0), place, &water, &surface.air, light.sun),
            _ => (lighting, 0),
        };
        self.surface_output(ptrs, &mut tree, shader, false, false);
        arrange(&mut tree);
        self.mark_used(&tree);
        tree
    }

    fn rock_color(&mut self, builder: &mut Builder, uv: SocketRef, climate: &str, colors: [&str; 2]) -> SocketRef {
        let climate = self.planet_image(builder, &TextureFile::data(climate.to_string()), uv, "Climate Map", "REPEAT");
        let climate = builder.split("ShaderNodeSeparateColor", climate);
        let row = builder.number("SUBTRACT", &[1.0.into(), climate[1].into()], "1 - Climate Y");
        let address = builder.combine(climate[0], row, "Colour Table UV");
        let [first, second] = [(0, "Colour Table Mip 0"), (1, "Colour Table Mip 1")].map(|(mip, label)| {
            let table = TextureFile { path: colors[mip].to_string(), color_space: LINEAR };
            self.planet_image(builder, &table, address, label, "EXTEND")
        });
        let sum = builder.vector("ADD", &[first.into(), second.into()], "");
        builder.scaled(sum.into(), 0.5.into(), "Mip 0.5")
    }

    fn gas_color(&mut self, builder: &mut Builder, uv: SocketRef, clouds: &str, tint: &str) -> SocketRef {
        let clouds = self.planet_image(builder, &TextureFile::data(clouds.to_string()), uv, "Cloud Map", "REPEAT");
        let [_, place, _] = builder.split("ShaderNodeSeparateColor", clouds);
        let address = builder.combine_at(place, 1.0, "Tint Gradient UV");
        let tint = TextureFile { path: tint.to_string(), color_space: LINEAR };
        self.planet_image(builder, &tint, address, "Tint Gradient", "EXTEND")
    }

    /// The colour of `file` at `uv`, with linear filtering.
    pub(crate) fn planet_image(&mut self, builder: &mut Builder, file: &TextureFile, uv: SocketRef, label: &str, extension: &str) -> SocketRef {
        let node = self.texture_node(builder, file, ImageKind::Stored);
        builder.tree.node_mut(node).label = label.to_string().into();
        builder.set(node, "extension", Setting::Text(extension));
        let input = builder.input(node, "Vector");
        builder.link(uv, input);
        builder.output(node, "Color")
    }
}

impl Builder<'_> {
    /// The place on a global map: `u = 0.5 + atan2(-y, -x) / 2 pi`, `v = 0.5 + asin(z) / pi`.
    fn map_uv(&mut self) -> SocketRef {
        let up = self.up();
        self.map_uv_of(up)
    }

    /// The same for the direction `up` from the centre.
    pub(crate) fn map_uv_of(&mut self, up: SocketRef) -> SocketRef {
        let [x, y, latitude] = self.sphere_place(up);
        let [minus_x, minus_y] = [(x, "-X"), (y, "-Y")].map(|(axis, label)| self.number("MULTIPLY", &[axis.into(), (-1.0).into()], label));
        let longitude = self.number("ARCTAN2", &[minus_y.into(), minus_x.into()], "Longitude");
        let u = self.number("MULTIPLY_ADD", &[longitude.into(), (1.0 / TAU).into(), 0.5.into()], "U");
        let v = self.number("MULTIPLY_ADD", &[latitude.into(), (1.0 / PI).into(), 0.5.into()], "V");
        self.combine(u, v, "Map UV")
    }

    /// The direction from the centre of the body to the point.
    pub(crate) fn up(&mut self) -> SocketRef {
        let coordinates = self.add("ShaderNodeTexCoord");
        let position = self.output(coordinates, "Object");
        self.vector("NORMALIZE", &[position.into()], "Up")
    }

    /// Where the direction `up` from the centre goes: its x and y, and its latitude in radians.
    pub(crate) fn sphere_place(&mut self, up: SocketRef) -> [SocketRef; 3] {
        let [x, y, z] = self.split("ShaderNodeSeparateXYZ", up);
        [x, y, self.number("ARCSINE", &[z.into()], "Latitude")]
    }

    /// The three outputs of a node that splits `value`.
    pub(crate) fn split(&mut self, idname: &str, value: SocketRef) -> [SocketRef; 3] {
        let node = self.add(idname);
        self.link(value, (node, 0));
        [(node, 0), (node, 1), (node, 2)]
    }

    pub(crate) fn combine(&mut self, x: SocketRef, y: SocketRef, label: &str) -> SocketRef {
        let node = self.labelled("ShaderNodeCombineXYZ", label);
        self.link(x, (node, 0));
        self.link(y, (node, 1));
        (node, 0)
    }

    /// `x` on the line `y`.
    fn combine_at(&mut self, x: SocketRef, y: f64, label: &str) -> SocketRef {
        let node = self.labelled("ShaderNodeCombineXYZ", label);
        self.link(x, (node, 0));
        self.set_input((node, 1), Constant::Float(y));
        (node, 0)
    }
}

#[cfg(test)]
pub(crate) mod tests;
