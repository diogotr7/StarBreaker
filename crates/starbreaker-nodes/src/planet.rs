//! The surface of a planet or moon seen from space: [`Library::planet_tree`].
//!
//! The rule of the game's far pass (`PlanetTerrain`, tech v4 and v5): the direction from the centre
//! gives a longitude and a latitude, they address the climate map, and its two values address the
//! colour table of the ground. The game reads the table half-way between its mips 0 and 1, so the
//! colour is the mean of the two. The surface has no smoothness, and the reflectance of its `.mtl`.
//!
//! The rows of an image go up from the bottom in Blender and down from the top in the game, so each
//! `v` of the game is `1 - v` here.

use std::f64::consts::{PI, TAU};

use starbreaker_blend::node_tree::{NodeTree, SocketRef};
use starbreaker_blend::PtrAlloc;

use crate::builder::{Builder, Constant, Setting};
use crate::layout::arrange;
use crate::library::{ImageKind, Library};
use crate::surface::TextureFile;

const SURFACE_GROUP: &str = "SB To Principled Standard";
/// The colour space of the tables: the exporter has made their texels linear.
const LINEAR: &str = "Linear Rec.709";

/// What the material of a body reads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlanetSurface<'a> {
    /// The climate map: red and green are the column and the row of the table. Relative to the
    /// `.blend` file (`//...`), as all paths here.
    pub climate: &'a str,
    /// The mips 0 and 1 of the colour table, with linear texels.
    pub colors: [&'a str; 2],
    /// `Specular` of the terrain material.
    pub reflectance: [f64; 3],
}

impl Library {
    /// The tree of a body. The mesh is a sphere around the origin of its object, with the north of
    /// the body at +Z.
    pub fn planet_tree(&mut self, ptrs: &mut PtrAlloc, surface: &PlanetSurface) -> NodeTree {
        let mut tree = NodeTree::default();
        let mut builder = Builder { ptrs: &mut *ptrs, tree: &mut tree };
        let uv = builder.map_uv();
        let climate = TextureFile::data(surface.climate.to_string());
        let climate = self.planet_image(&mut builder, &climate, uv, "Climate Map", "REPEAT");
        let climate = builder.split("ShaderNodeSeparateColor", climate);
        let row = builder.number("SUBTRACT", &[1.0.into(), climate[1].into()], "1 - Climate Y");
        let address = builder.combine(climate[0], row, "Colour Table UV");
        let [first, second] = [(0, "Colour Table Mip 0"), (1, "Colour Table Mip 1")].map(|(mip, label)| {
            let table = TextureFile { path: surface.colors[mip].to_string(), color_space: LINEAR };
            self.planet_image(&mut builder, &table, address, label, "EXTEND")
        });
        let sum = builder.vector("ADD", &[first.into(), second.into()], "");
        let albedo = builder.scaled(sum.into(), 0.5.into(), "Mip 0.5");

        let lighting = self.fixed_node(&mut builder, SURFACE_GROUP, "");
        let geometry = builder.add("ShaderNodeNewGeometry");
        let normal = builder.output(geometry, "Normal");
        let input = |builder: &Builder, name: &str| {
            let index = builder.tree.node_ref(lighting).inputs().position(|socket| socket.name == name);
            (lighting, index.unwrap_or_else(|| panic!("{SURFACE_GROUP} has no input {name}")))
        };
        for (name, from) in [("Albedo", albedo), ("Normal", normal)] {
            let to = input(&builder, name);
            builder.link(from, to);
        }
        for (name, value) in
            [("Smoothness", Constant::Float(0.0)), ("Reflectance", Constant::Vector(surface.reflectance)), ("Alpha", Constant::Float(1.0))]
        {
            let to = input(&builder, name);
            builder.set_input(to, value);
        }
        self.surface_output(ptrs, &mut tree, (lighting, 0), false, false);
        arrange(&mut tree);
        self.mark_used(&tree);
        tree
    }

    /// The colour of `file` at `uv`, with linear filtering.
    fn planet_image(&mut self, builder: &mut Builder, file: &TextureFile, uv: SocketRef, label: &str, extension: &str) -> SocketRef {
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
        let coordinates = self.add("ShaderNodeTexCoord");
        let position = self.output(coordinates, "Object");
        let up = self.vector("NORMALIZE", &[position.into()], "Up");
        let [x, y, z] = self.split("ShaderNodeSeparateXYZ", up);
        let [minus_x, minus_y] = [(x, "-X"), (y, "-Y")].map(|(axis, label)| self.number("MULTIPLY", &[axis.into(), (-1.0).into()], label));
        let longitude = self.number("ARCTAN2", &[minus_y.into(), minus_x.into()], "Longitude");
        let latitude = self.number("ARCSINE", &[z.into()], "Latitude");
        let u = self.number("MULTIPLY_ADD", &[longitude.into(), (1.0 / TAU).into(), 0.5.into()], "U");
        let v = self.number("MULTIPLY_ADD", &[latitude.into(), (1.0 / PI).into(), 0.5.into()], "V");
        self.combine(u, v, "Map UV")
    }

    /// The three outputs of a node that splits `value`.
    fn split(&mut self, idname: &str, value: SocketRef) -> [SocketRef; 3] {
        let node = self.add(idname);
        self.link(value, (node, 0));
        [(node, 0), (node, 1), (node, 2)]
    }

    fn combine(&mut self, x: SocketRef, y: SocketRef, label: &str) -> SocketRef {
        let node = self.labelled("ShaderNodeCombineXYZ", label);
        self.link(x, (node, 0));
        self.link(y, (node, 1));
        (node, 0)
    }
}

#[cfg(test)]
mod tests;
