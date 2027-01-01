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
//! The ground of an area ([`Library::area_tree`]) is a mesh with relief around the area, not around the centre of the
//! body. Its vertices have the colours of the ground at three distances from the camera ([`GROUND_COLOR`], [`GroundFades`]) and, for
//! a sea, its height ([`GROUND_HEIGHT`]). The rest is the rule above, so the area goes over into the body where its colour fades out.
//! Near the camera its textures can lie over the colour ([`crate::planet_ground_texture`]).
//! A tech v5 body has other ones, on small cells ([`crate::planet_ground_cells`]).
//! The camera can be inside the air there ([`GroundAir::inside`]): then the air in front of the ground is a part of its
//! material, because nothing else is between the two. In Cycles the shell of the air gives the ground its sky and dims its sun then, as
//! for all that stands on it ([`crate::planet_sky_light`]), so the material has an output for Cycles without the two.
//!
//! A gas giant ([`Ground::Gas`]) has no climate: the green value of its cloud map is a place on the
//! first row of its tint gradient, and the colour there is the colour of the body.

use std::f64::consts::{PI, TAU};

use starbreaker_blend::node_tree::{NodeTree, SocketRef};
use starbreaker_blend::PtrAlloc;

use crate::builder::{Builder, Constant, Operand, Setting};
use crate::layout::arrange;
use crate::library::{ImageKind, Library};
use crate::planet_air::{AirSeen, GroundAir};
use crate::planet_ground_bumps::{GroundFinish, GROUND_GLOSS};
use crate::planet_ground_cells::{GroundCells, UnderCells, GROUND_COLOR_ROCK, GROUND_COLOR_STONE};
use crate::planet_ground_texture::{GroundTextures, UnderTexture, GROUND_COLOR_BARE};
use crate::planet_sea::{Sea, SeaLook, SeaPlace};
use crate::planet_water::Water;
use crate::surface::TextureFile;

const SURFACE_GROUP: &str = "SB To Principled Standard";
/// The colour space of the colour images and of the air: the exporter has made their texels linear.
pub(crate) const LINEAR: &str = "Linear Rec.709";

/// The layer of an area with the colour of its ground far from the camera. The alpha is the part of all three colours, over the
/// colour from space.
pub const GROUND_COLOR: &str = "Ground Colour";
/// The same close to the camera, and between the two: see [`GroundFades`]. The alpha of the close one is read only for a tech v5 body, whose far colour has the plants
/// and the rocks in it: the part of the ground between them.
pub const GROUND_COLOR_CLOSE: &str = "Ground Colour Close";
pub const GROUND_COLOR_MIDDLE: &str = "Ground Colour Middle";
/// The layer of an area with the height of its ground, also under the sea, in the values of the height map.
pub const GROUND_HEIGHT: &str = "Ground Height";

/// What the material of a body reads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlanetSurface<'a> {
    pub ground: Ground<'a>,
    pub sea: Option<Sea<'a>>,
    /// `Specular` of the terrain material.
    pub reflectance: [f64; 3],
    pub air: GroundAir<'a>,
}

/// The distances from the camera, in units of the scene, between which the colour of an area goes from one layer to another.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroundFades {
    /// From [`GROUND_COLOR_CLOSE`] to [`GROUND_COLOR_MIDDLE`].
    pub middle: [f64; 2],
    /// From these two to [`GROUND_COLOR`].
    pub far: [f64; 2],
}

/// What gives the colour of an area near the camera.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AreaColors<'a> {
    pub fades: GroundFades,
    /// With them the mesh also has the layers [`GROUND_COLOR_BARE`](crate::GROUND_COLOR_BARE), [`GROUND_GLOSS`](crate::GROUND_GLOSS) and
    /// [`GROUND_CLIMATE`](crate::GROUND_CLIMATE).
    pub textures: Option<GroundTextures<'a>>,
    /// The same for a tech v5 body. With them the mesh also has the layers [`GROUND_COLOR_BARE`](crate::GROUND_COLOR_BARE), [`GROUND_COLOR_STONE`](crate::GROUND_COLOR_STONE)
    /// and [`GROUND_COLOR_ROCK`](crate::GROUND_COLOR_ROCK).
    pub cells: Option<GroundCells<'a>>,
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

/// What the ground is, with no light yet.
struct GroundLook<'a> {
    /// In the axes of the scene.
    normal: SocketRef,
    smoothness: Operand,
    reflectance: Operand,
    water: Option<(SeaPlace, Water)>,
    /// The address of [`Builder::up_from`].
    body: u64,
    air: &'a GroundAir<'a>,
    /// The light of the air in front.
    haze: Option<SocketRef>,
}

impl Library {
    /// The tree of a body. The mesh is a sphere around the origin of its object, with the north of
    /// the body at +Z.
    pub fn planet_tree(&mut self, ptrs: &mut PtrAlloc, surface: &PlanetSurface) -> NodeTree {
        self.ground_tree(ptrs, surface, None)
    }

    /// The tree of an area of the body at the address `body`: an object with the same axes, in any place, whose mesh
    /// has the layers of the colour and, with a sea, [`GROUND_HEIGHT`].
    pub fn area_tree(&mut self, ptrs: &mut PtrAlloc, surface: &PlanetSurface, colors: &AreaColors, body: u64) -> NodeTree {
        self.ground_tree(ptrs, surface, Some((body, colors)))
    }

    fn ground_tree(&mut self, ptrs: &mut PtrAlloc, surface: &PlanetSurface, area: Option<(u64, &AreaColors)>) -> NodeTree {
        let area_of = area.map(|(body, _)| body);
        let mut tree = NodeTree::default();
        let mut builder = Builder { ptrs: &mut *ptrs, tree: &mut tree };
        let body = area_of.unwrap_or(0);
        let up = builder.up_from(body);
        let uv = builder.map_uv_of(up);
        let mut albedo = match surface.ground {
            Ground::Rock { climate, colors } => self.rock_color(&mut builder, uv, climate, colors),
            Ground::Gas { clouds, tint } => self.gas_color(&mut builder, uv, clouds, tint),
        };
        let mut finish = None;
        if let Some((_, colors)) = area {
            let (color, part);
            (color, part, finish) = self.area_color(&mut builder, colors);
            albedo = builder.mixed(albedo.into(), color.into(), part, "Near And Far Colour");
        }
        let sea = surface.sea.map(|sea| {
            let place = if area_of.is_some() { builder.area_sea_place(&sea) } else { self.sea_place(&mut builder, uv, &sea) };
            (place, sea.look)
        });
        let ice = match sea {
            Some((place, SeaLook::Ice(ice))) => Some(self.ice_on_ground(&mut builder, uv, place.is_sea, &ice, albedo, surface.reflectance)),
            _ => None,
        };
        let mut albedo = ice.as_ref().map_or(albedo, |ice| ice.albedo);
        let (mut reflectance, mut smoothness) = match &ice {
            Some(ice) => (Operand::from(ice.reflectance), Operand::from(ice.smoothness)),
            None => (surface.reflectance.into(), 0.0.into()),
        };
        let geometry = builder.add("ShaderNodeNewGeometry");
        let mut normal = builder.output(geometry, "Normal");
        if let Some(finish) = finish {
            (normal, smoothness) = match (sea, smoothness) {
                // The ice is flat and has its own smoothness, which is 0 on land.
                (Some((place, SeaLook::Ice(_))), of_ice) => {
                    let land = builder.number("SUBTRACT", &[1.0.into(), place.is_sea.into()], "Is Land");
                    let smoothness = builder.number("MULTIPLY_ADD", &[finish.smoothness.into(), land.into(), of_ice], "Smoothness Of Land And Sea");
                    (builder.mixed(finish.normal.into(), normal.into(), place.is_sea, "Normal Of Land And Sea"), smoothness.into())
                }
                _ => (finish.normal, finish.smoothness.into()),
            };
        }
        let (bare_albedo, bare_reflectance) = (albedo, reflectance);
        // What the air in front does not let through is taken from all that the ground gives back.
        let behind = |builder: &mut Builder, seen: &AirSeen| {
            let albedo = builder.vector("MULTIPLY", &[bare_albedo.into(), seen.through.into()], "Albedo Through Air");
            (albedo, Operand::from(builder.vector("MULTIPLY", &[bare_reflectance, seen.through.into()], "")))
        };
        let in_front = surface.air.inside.as_ref().map(|inside| {
            let position = builder.position_from(body);
            let sight = builder.sight();
            let sun = builder.way_to_sun(surface.air.shell, surface.air.sun_axes);
            let seen = self.air_in_front(&mut builder, inside, position, sight, sun.into(), None);
            (albedo, reflectance) = behind(&mut builder, &seen);
            (seen, inside, sight)
        });
        let light = self.air_on_ground(&mut builder, &surface.air, albedo);

        let water = match sea {
            Some((place, SeaLook::Water(water))) => Some((place, water)),
            _ => None,
        };
        let look = GroundLook { normal, smoothness, reflectance, water, body, air: &surface.air, haze: in_front.as_ref().map(|(seen, ..)| seen.light) };
        let sun = match &in_front {
            Some((seen, ..)) if water.is_some() => builder.vector("MULTIPLY", &[light.sun.into(), seen.through.into()], "Sun Through Both"),
            _ => light.sun,
        };
        let shader = self.lit_ground(&mut builder, &look, light.sunlit, light.sky.into(), sun);
        if let Some((seen, inside, sight)) = in_front {
            // A camera in the air sees clouds only in Cycles, so only there they shade the air.
            let (seen, look, albedo) = match &surface.air.clouds {
                Some(clouds) => {
                    let position = builder.position_from(surface.air.shell);
                    let own_axes = builder.axes_in_shell(surface.air.shell, surface.air.sun_axes);
                    let sight = builder.to_shell(sight, own_axes, "Sight In Shell");
                    let axes = builder.axes_in_shell(clouds.sun_shell, clouds.sun_axes);
                    let seen = self.air_under_clouds(&mut builder, inside, clouds, [position, sight], axes);
                    let (albedo, reflectance) = behind(&mut builder, &seen);
                    let haze = Some(seen.light);
                    (seen, GroundLook { reflectance, haze, ..look }, albedo)
                }
                None => (seen, look, albedo),
            };
            let in_cycles = self.lit_ground(&mut builder, &look, albedo, [0.0; 3].into(), seen.through);
            self.cycles_output(&mut builder, in_cycles);
        }
        self.surface_output(ptrs, &mut tree, shader, false, false);
        arrange(&mut tree);
        self.mark_used(&tree);
        tree
    }

    /// The shader of the ground. `sky` is the light that it gives back by itself, and `sun` the part of the sunlight that comes
    /// to the water and from there to the viewer. `albedo` has that part already.
    fn lit_ground(&mut self, builder: &mut Builder, look: &GroundLook, albedo: SocketRef, sky: Operand, sun: SocketRef) -> SocketRef {
        let lighting = self.fixed_node(builder, SURFACE_GROUP, "");
        for (name, value) in [
            ("Albedo", albedo.into()), ("Normal", look.normal.into()), ("Emission", sky), ("Smoothness", look.smoothness), ("Reflectance", look.reflectance),
            ("Alpha", 1.0.into()),
        ] {
            let index = builder.tree.node_ref(lighting).inputs().position(|socket| socket.name == name);
            builder.connect(value, (lighting, index.unwrap_or_else(|| panic!("{SURFACE_GROUP} has no input {name}"))));
        }
        let ground = match &look.water {
            Some((place, water)) => builder.water_on_ground((lighting, 0), look.body, *place, water, look.air, sun),
            None => (lighting, 0),
        };
        let Some(haze) = look.haze else { return ground };
        let haze = builder.glow(haze);
        let sum = builder.labelled("ShaderNodeAddShader", "Ground And Air");
        builder.link(ground, (sum, 0));
        builder.link(haze, (sum, 1));
        (sum, 0)
    }

    /// The colour of the ground of an area at its distance from the camera, and the part of it over the colour from space. With textures also
    /// the normal and the smoothness.
    fn area_color(&mut self, builder: &mut Builder, AreaColors { fades, textures, cells }: &AreaColors) -> (SocketRef, SocketRef, Option<GroundFinish>) {
        let [close, middle, far] = [GROUND_COLOR_CLOSE, GROUND_COLOR_MIDDLE, GROUND_COLOR].map(|layer| builder.color_layer(layer));
        let camera = builder.add("ShaderNodeCameraData");
        let distance = builder.output(camera, "View Distance");
        let [to_middle, to_far] = [(fades.middle, "To Middle Colour"), (fades.far, "To Far Colour")].map(|([start, end], label)| {
            let scale = 1.0 / (end - start);
            let way = builder.number("MULTIPLY_ADD", &[distance.into(), scale.into(), (-start * scale).into()], "");
            let way = builder.number("MAXIMUM", &[way.into(), 0.0.into()], "");
            builder.number("MINIMUM", &[way.into(), 1.0.into()], label)
        });
        let uncovered = builder.output(close, "Alpha");
        let [close, middle, far_color] = [close, middle, far].map(|node| builder.output(node, "Color"));
        let near = builder.mixed(close.into(), middle.into(), to_middle, "Colour With Ground Texture");
        // The images of a tech v5 body lie under what its far colour has more.
        let mut color = if cells.is_some() { near } else { builder.mixed(near.into(), far_color.into(), to_far, "Colour At Distance") };
        let part = builder.output(far, "Alpha");
        let mut finish = None;
        if let Some(textures) = textures {
            let bare = builder.color_layer(GROUND_COLOR_BARE);
            let bare = builder.output(bare, "Color");
            // The far colour is the near table with the middle one, and no texture.
            let base = builder.mixed(bare.into(), far_color.into(), to_middle, "Colour Under Ground Texture");
            let gloss = builder.color_layer(GROUND_GLOSS);
            let gloss = builder.output(gloss, "Color");
            let [near, with_middle, _] = builder.split("ShaderNodeSeparateColor", gloss);
            let more = builder.number("SUBTRACT", &[with_middle.into(), near.into()], "");
            let smoothness = builder.number("MULTIPLY_ADD", &[more.into(), to_middle.into(), near.into()], "Smoothness Under Ground Texture");
            let textured;
            (color, textured) = self.textured_ground(builder, textures, &UnderTexture { plain: color, base, gone: to_far, distance, smoothness });
            // The body from space has none.
            let smoothness = builder.number("MULTIPLY", &[textured.smoothness.into(), part.into()], "Smoothness Of The Area");
            finish = Some(GroundFinish { smoothness, ..textured });
        }
        if let Some(cells) = cells {
            let [bare, stone, rock] = [GROUND_COLOR_BARE, GROUND_COLOR_STONE, GROUND_COLOR_ROCK].map(|layer| builder.color_layer(layer));
            let rock_shows = builder.output(rock, "Alpha");
            let [bare, stone, rock] = [bare, stone, rock].map(|node| builder.output(node, "Color"));
            let textured;
            let ground;
            (ground, textured) = self.celled_ground(builder, cells, &UnderCells { plain: near, bare, stone, rock, rock_shows, distance });
            color = builder.covered_far_away(ground, close, far_color, uncovered, to_far);
            finish = Some(textured);
        }
        (color, part, finish)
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
    fn color_layer(&mut self, layer: &str) -> usize {
        let node = self.labelled("ShaderNodeVertexColor", layer);
        self.set(node, "layer_name", Setting::Text(layer));
        node
    }

    /// The `ground` with the plants and the rocks over it that the game paints on it far away. They are the `far` colour without the part of the `bare` ground in
    /// it, which is what they leave `uncovered`.
    fn covered_far_away(&mut self, ground: SocketRef, bare: SocketRef, far: SocketRef, uncovered: SocketRef, to_far: SocketRef) -> SocketRef {
        let between = self.scaled(bare.into(), uncovered.into(), "");
        let painted = self.vector("SUBTRACT", &[far.into(), between.into()], "Plants And Rocks");
        let painted = self.scaled(painted.into(), to_far.into(), "");
        let covered = self.number("SUBTRACT", &[1.0.into(), uncovered.into()], "");
        let covered = self.number("MULTIPLY", &[covered.into(), to_far.into()], "Covered Part");
        let left = self.number("SUBTRACT", &[1.0.into(), covered.into()], "");
        let ground = self.scaled(ground.into(), left.into(), "");
        self.vector("ADD", &[ground.into(), painted.into()], "Ground With Plants And Rocks")
    }

    /// The place of the direction `up` on a global map: `u = 0.5 + atan2(-y, -x) / 2 pi`, `v = 0.5 + asin(z) / pi`.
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
        self.up_from(0)
    }

    /// The direction from the centre of the object at the address `body`, in its axes. 0 is the object that has the material.
    pub(crate) fn up_from(&mut self, body: u64) -> SocketRef {
        let position = self.position_from(body);
        self.vector("NORMALIZE", &[position.into()], "Up")
    }

    /// The point from the centre of that object, in its axes and units.
    pub(crate) fn position_from(&mut self, body: u64) -> SocketRef {
        let coordinates = self.add("ShaderNodeTexCoord");
        self.tree.node_mut(coordinates).id_ptr = body;
        self.output(coordinates, "Object")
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
