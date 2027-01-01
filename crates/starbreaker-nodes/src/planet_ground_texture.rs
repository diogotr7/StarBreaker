//! The ground textures of an area, for a camera near the ground: [`Library::textured_ground`]. Their bumps and smoothness: [`crate::planet_ground_bumps`].
//!
//! The rule of the game (`ApplyGroundLayer_V4` of the shader `PlanetTerrain`, measured in WOR-4945): one flat mapping from the pole, in which a
//! texture repeats every few metres, and one texture for each entry of a table by the climate. In the last tenth of an entry some
//! pixels take the next texture already. The texture is an overlay on the colour, and fades out to the grey that changes nothing.
//!
//! All textures of the area are in one image with their smaller levels ([`TextureAtlas`]), so the material reads one texel however many
//! textures there are. The nodes of `mip.rs` need an image for each level of each texture, and a graphics card has places for about 32.
//! The level is that of `far_texture.rs`: one texel is as large as one pixel of the picture. Each render sample takes one texel of one level at random, with the
//! parts that linear filtering has. So the mean over the samples is the filtered texture, and no texel of a neighbour in the image gets into it.
//!
//! A type of the table that is not in the image shows the colour that it has without this module.

use starbreaker_blend::node_tree::SocketRef;

use crate::builder::{Builder, Operand, Setting};
use crate::emit::pixel_angle;
use crate::library::{ImageKind, Library};
use crate::planet_ground_bumps::{GroundFinish, UnderBumps};
use crate::surface::TextureFile;

/// The layer of an area with the near colour table alone: what the texture lies over.
pub const GROUND_COLOR_BARE: &str = "Ground Colour Bare";
/// The layer of an area with three numbers: the humidity, the temperature, and how far the ground is over the edge of bedrock, which it is from 0 on.
pub const GROUND_CLIMATE: &str = "Ground Climate";
/// The value of the table for a type that is not in the image.
pub const NO_TEXTURE: u8 = 255;
/// The part of an entry of the table in which some pixels take the next texture: a constant of the shader.
const BORDER: f64 = 0.1;
/// The linear grey that changes nothing in an overlay: 0.5 in sRGB.
const GREY: f64 = 0.214_041_140_482_232_5;

/// Where the textures and their levels are in the one image. A texture is a block: its largest level, and under it the others side by side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextureAtlas {
    /// The texels across of the largest level, a power of 2.
    pub size: u32,
    /// Each level is half as wide as the one before.
    pub levels: u32,
    pub textures: u32,
}

impl TextureAtlas {
    /// Blocks beside each other: so many that the image is about square.
    pub fn columns(&self) -> u32 {
        (1.5 * f64::from(self.textures)).sqrt().ceil() as u32
    }

    fn rows(&self) -> u32 {
        self.textures.div_ceil(self.columns())
    }

    fn block_height(&self) -> u32 {
        self.size + self.size / 2
    }

    /// The texels of the image, across and down.
    pub fn dimensions(&self) -> [u32; 2] {
        [self.columns() * self.size, self.rows() * self.block_height()]
    }

    /// The first texel of a level, from the top left, and the texels across.
    pub fn place(&self, texture: u32, level: u32) -> ([u32; 2], u32) {
        let side = self.size >> level;
        let inside = if level == 0 { [0, 0] } else { [self.size - 2 * side, self.size] };
        let block = [texture % self.columns() * self.size, texture / self.columns() * self.block_height()];
        ([block[0] + inside[0], block[1] + inside[1]], side)
    }
}

/// The textures of an area. The paths are relative to the `.blend` file (`//...`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroundTextures<'a> {
    pub image: &'a str,
    /// The normal and the smoothness of the same textures, at the same places.
    pub bumps: &'a str,
    pub atlas: TextureAtlas,
    /// A grey image with the texture of each climate, or [`NO_TEXTURE`]: the humidity goes to the right and the temperature down.
    pub table: &'a str,
    /// Entries on a side of the table.
    pub table_size: u32,
    /// The texture of bedrock, if the area has some.
    pub bedrock: Option<u32>,
    /// The origin of the object from the centre of the body, in the axes of the body and in units of the scene.
    pub origin: [f64; 3],
    /// How often a texture repeats on the whole pole mapping, which goes from 0 to 1.
    pub repeats: f64,
}

/// The colour of an area without its textures.
pub(crate) struct UnderTexture {
    /// What a type with no texture shows.
    pub plain: SocketRef,
    /// The colour that the texture lies over.
    pub base: SocketRef,
    /// 0 where the texture is there in full, and 1 where it has faded out.
    pub gone: SocketRef,
    /// From the camera, in units of the scene.
    pub distance: SocketRef,
    /// The smoothness of the ground.
    pub smoothness: SocketRef,
}

impl Library {
    /// The colour of the ground of an area with its textures, and their bumps and smoothness.
    pub(crate) fn textured_ground(&mut self, builder: &mut Builder, textures: &GroundTextures, under: &UnderTexture) -> (SocketRef, GroundFinish) {
        // A new number for each render sample: the shaded point moves with each one.
        let geometry = builder.add("ShaderNodeNewGeometry");
        let position = builder.output(geometry, "Position");
        let noise = builder.labelled("ShaderNodeTexWhiteNoise", "Random For Each Sample");
        builder.link(position, (noise, 0));
        let color = builder.output(noise, "Color");
        let [random, right, down] = builder.split("ShaderNodeSeparateColor", color);

        let texture = self.ground_type(builder, textures, random);
        let (uv, _) = builder.ground_uv(textures.origin, textures.repeats);
        let (level, _) = builder.ground_level(textures.origin, textures.repeats, &textures.atlas, under.distance, random);
        let shift = builder.combine(right, down, "Random Shift");
        let address = builder.atlas_address(&textures.atlas, texture, uv, level, shift);
        let texel = self.one_texel(builder, &TextureFile { path: textures.image.to_owned(), color_space: "sRGB" }, address, "Ground Textures");
        let texel = builder.mixed(texel.into(), [GREY; 3].into(), under.gone, "Ground Texture");
        let color = builder.overlay(texel, under.base);
        let is_there = builder.number("LESS_THAN", &[texture.into(), f64::from(textures.atlas.textures).into()], "Has Texture");
        let color = builder.mixed(under.plain.into(), color.into(), is_there, "Textured Ground");

        let left = builder.number("SUBTRACT", &[1.0.into(), under.gone.into()], "");
        let part = builder.number("MULTIPLY", &[left.into(), is_there.into()], "Part Of Ground Texture");
        let position = builder.position_from(0);
        let up = builder.vector("ADD", &[position.into(), textures.origin.into()], "");
        let up = builder.vector("NORMALIZE", &[up.into()], "Up From The Body");
        (color, self.ground_bumps(builder, textures.bumps, address, &UnderBumps { smoothness: under.smoothness, part, up }))
    }

    /// The number of the texture of the point.
    fn ground_type(&mut self, builder: &mut Builder, textures: &GroundTextures, random: SocketRef) -> SocketRef {
        let climate = builder.labelled("ShaderNodeAttribute", GROUND_CLIMATE);
        builder.set(climate, "attribute_name", Setting::Text(GROUND_CLIMATE));
        let climate = builder.output(climate, "Vector");
        let [humidity, temperature, bedrock] = builder.split("ShaderNodeSeparateXYZ", climate);
        let strip = BORDER / f64::from(textures.table_size);
        let column = builder.number("MULTIPLY_ADD", &[random.into(), strip.into(), humidity.into()], "Humidity At Border");
        let row = builder.number("MULTIPLY_ADD", &[random.into(), strip.into(), temperature.into()], "Temperature At Border");
        let row = builder.number("SUBTRACT", &[1.0.into(), row.into()], "1 - Temperature");
        let address = builder.combine(column, row, "Type Table UV");
        let entry = self.one_texel(builder, &TextureFile::data(textures.table.to_owned()), address, "Type Table");
        let [entry, _, _] = builder.split("ShaderNodeSeparateColor", entry);
        let entry = builder.number("MULTIPLY", &[entry.into(), 255.0.into()], "");
        let soil = builder.number("ROUND", &[entry.into()], "Type Of Soil");
        let is_soil = builder.number("LESS_THAN", &[bedrock.into(), 0.0.into()], "Is Soil");
        let on_bedrock = f64::from(textures.bedrock.unwrap_or(NO_TEXTURE.into()));
        let over = builder.number("SUBTRACT", &[soil.into(), on_bedrock.into()], "");
        builder.number("MULTIPLY_ADD", &[over.into(), is_soil.into(), on_bedrock.into()], "Ground Type")
    }

    /// The colour of the texel of `file` at `uv`, with no filter.
    pub(crate) fn one_texel(&mut self, builder: &mut Builder, file: &TextureFile, uv: SocketRef, label: &str) -> SocketRef {
        let node = self.texture_node(builder, file, ImageKind::Stored);
        builder.tree.node_mut(node).label = label.to_string();
        builder.set(node, "interpolation", Setting::Text("Closest"));
        builder.set(node, "extension", Setting::Text("EXTEND"));
        let input = builder.input(node, "Vector");
        builder.link(uv, input);
        builder.output(node, "Color")
    }
}

impl Builder<'_> {
    /// The place on the textures, with 1 for each repeat and `v` down: `n.xy / (1 + |n.z|) * repeats / 2` with `n` from the centre of the body. That number
    /// is about 100,000 and 32 bits have no room for the texel, so this works out the difference to the origin, from differences alone. The second number is how much
    /// farther the point is from the centre than the origin.
    pub(crate) fn ground_uv(&mut self, origin: [f64; 3], repeats: f64) -> (SocketRef, SocketRef) {
        let [x, y, z] = origin;
        let away = (x * x + y * y + z * z).sqrt();
        // `n.xy / (1 + |n.z|)` is `P.xy / whole`, with `whole = |P| + |P.z|`.
        let whole = away + z.abs();
        let start = [x / whole, y / whole];
        let point = self.position_from(0);

        // |P| - |origin| = point * (2 origin + point) / (|P| + |origin|).
        let both = self.vector("ADD", &[point.into(), origin.map(|axis| 2.0 * axis).into()], "Twice The Origin And Point");
        let rise = self.measure("DOT_PRODUCT", &[point.into(), both.into()], "");
        let from_centre = self.vector("ADD", &[point.into(), origin.into()], "From The Centre");
        let length = self.measure("LENGTH", &[from_centre.into()], "");
        let length = self.number("ADD", &[length.into(), away.into()], "");
        let rise = self.number("DIVIDE", &[rise.into(), length.into()], "Rise From The Centre");
        // The same for |P.z|, also when the point is on the other side of the equator.
        let [_, _, up] = self.split("ShaderNodeSeparateXYZ", point);
        let poleward = self.number("MULTIPLY", &[up.into(), 1.0_f64.copysign(z).into()], "To The Pole");
        let other_side = self.number("MULTIPLY_ADD", &[poleward.into(), (-1.0).into(), (-2.0 * z.abs()).into()], "");
        let poleward = self.number("MAXIMUM", &[poleward.into(), other_side.into()], "");
        let grown = self.number("ADD", &[rise.into(), poleward.into()], "Grown");

        let behind = self.scaled([-start[0], -start[1], 0.0].into(), grown.into(), "");
        let moved = self.vector("ADD", &[point.into(), behind.into()], "");
        let now = self.number("ADD", &[grown.into(), whole.into()], "");
        let scale = self.number("DIVIDE", &[(repeats / 2.0).into(), now.into()], "");
        let moved = self.scaled(moved.into(), scale.into(), "Repeats From The Origin");
        let [u, v] = start.map(|start| ((0.5 + 0.5 * start) * repeats).rem_euclid(1.0));
        (self.vector("ADD", &[moved.into(), [u, v, 0.0].into()], "Ground Texture UV"), rise)
    }

    /// The level of the texel, a whole number: with the part of the way to the next one as the chance of that one. The second number is the level before it is cut to
    /// those that there are.
    pub(crate) fn ground_level(&mut self, [x, y, z]: [f64; 3], repeats: f64, atlas: &TextureAtlas, distance: SocketRef, random: SocketRef) -> (SocketRef, SocketRef) {
        let repeat = 2.0 * ((x * x + y * y + z * z).sqrt() + z.abs()) / repeats;
        let [perspective, orthographic] = pixel_angle(self, 0);
        let pixel = self.number("MULTIPLY_ADD", &[distance.into(), perspective.into(), orthographic.into()], "Pixel Size");
        let texels = self.number("MULTIPLY", &[pixel.into(), (f64::from(atlas.size) / repeat).into()], "Pixel Size, texels");
        // Blender's logarithm of 0 is 0: with no camera it is the full image.
        let any_level = self.number("LOGARITHM", &[texels.into(), 2.0.into()], "Level Of A Pixel");
        let level = self.number("MAXIMUM", &[any_level.into(), 0.0.into()], "");
        let level = self.number("MINIMUM", &[level.into(), f64::from(atlas.levels - 1).into()], "Level");
        let level = self.number("ADD", &[level.into(), random.into()], "");
        (self.number("FLOOR", &[level.into()], "Level Of The Sample"), any_level)
    }

    /// Where the image has the texel of `texture` at `uv`. `shift` has two random numbers from 0 to 1.
    pub(crate) fn atlas_address(&mut self, atlas: &TextureAtlas, texture: SocketRef, uv: SocketRef, level: SocketRef, shift: SocketRef) -> SocketRef {
        let size = f64::from(atlas.size);
        let texel = self.number("POWER", &[2.0.into(), level.into()], "");
        let texel = self.number("DIVIDE", &[texel.into(), size.into()], "One Texel Of The Level");
        let side = self.number("DIVIDE", &[1.0.into(), texel.into()], "Texels Of The Level");
        let shift = self.vector("SUBTRACT", &[shift.into(), [0.5; 3].into()], "");
        let shift = self.scaled(shift.into(), texel.into(), "");
        let uv = self.vector("ADD", &[uv.into(), shift.into()], "");
        let uv = self.vector("FRACTION", &[uv.into()], "");
        let inside = self.scaled(uv.into(), side.into(), "");
        let inside = self.vector("FLOOR", &[inside.into()], "Texel In The Level");

        let right = self.number("MULTIPLY_ADD", &[side.into(), (-2.0).into(), size.into()], "");
        let right = self.number("MAXIMUM", &[right.into(), 0.0.into()], "");
        let down = self.number("MINIMUM", &[level.into(), 1.0.into()], "");
        let columns = f64::from(atlas.columns());
        let column = self.number("MODULO", &[texture.into(), columns.into()], "");
        let row = self.number("DIVIDE", &[texture.into(), columns.into()], "");
        let row = self.number("FLOOR", &[row.into()], "");
        let right = self.number("MULTIPLY_ADD", &[column.into(), size.into(), right.into()], "");
        let down = self.number("MULTIPLY", &[down.into(), size.into()], "");
        let down = self.number("MULTIPLY_ADD", &[row.into(), f64::from(atlas.block_height()).into(), down.into()], "");
        let corner = self.combine(right, down, "First Texel Of The Level");
        let texel = self.vector("ADD", &[inside.into(), corner.into()], "Texel");
        let texel = self.vector("ADD", &[texel.into(), [0.5, 0.5, 0.0].into()], "");
        let [width, height] = atlas.dimensions().map(f64::from);
        self.vector("MULTIPLY_ADD", &[texel.into(), [1.0 / width, -1.0 / height, 0.0].into(), [0.0, 1.0, 0.0].into()], "Ground Textures UV")
    }

    /// `OverlayBlendApprox` of the shader: of `over` on `base`, both linear.
    pub(crate) fn overlay(&mut self, over: SocketRef, base: SocketRef) -> SocketRef {
        let half = [0.5; 3];
        let [a, b] = [over, base].map(|color| self.vector("POWER", &[color.into(), half.into()], ""));
        // The square root of the result is `flat + slope * b`. Dark of the grey `x` it is `a / x * b`, and light of it `z a - (z - 1) + z (1 - a) b`.
        let x = GREY.sqrt();
        let z = 1.0 / (1.0 - x);
        let every = |value: f64| Operand::from([value; 3]);
        let flat = self.vector("MULTIPLY_ADD", &[a.into(), every(z), every(1.0 - z)], "");
        let flat = self.vector("MAXIMUM", &[flat.into(), every(0.0)], "");
        let dark = self.vector("MULTIPLY", &[a.into(), every(1.0 / x)], "");
        let light = self.vector("MULTIPLY_ADD", &[a.into(), every(-z), every(z)], "");
        let slope = self.vector("MINIMUM", &[dark.into(), light.into()], "");
        let root = self.vector("MULTIPLY_ADD", &[slope.into(), b.into(), flat.into()], "");
        self.vector("MULTIPLY", &[root.into(), root.into()], "Overlay")
    }
}

#[cfg(test)]
mod tests;
