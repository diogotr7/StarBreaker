//! The images of the ground of an area of a tech v5 body, for a camera near the ground: [`Library::celled_ground`].
//!
//! The rule of the game (the shader `PlanetTerrainV5`, measured in WOR-4949): a small cell of about 2 m has one image. The cells lie on the sides of the cube
//! around the body, and the images on the flat mapping from the pole, as those of a tech v4 body ([`crate::planet_ground_texture`]). Each cell moves its image by
//! its random number and turns it by a multiple of 90 degrees. On steep ground the image lies on the side. A point mixes the four cells around it: here each
//! render sample takes one of them at random, with the parts that the mix has, as it takes one texel.
//!
//! An image has no colour of its own. Red changes the hue and the saturation of the ground, green its lightness, and blue is the part of rock, which brings in the
//! colour of loose rock or that of the layer of bare rock. Snow has one colour.
//!
//! The images fade out where a pixel is a large part of a repeat ([`CELL_FADE`]). A point with no image shows the colour that it has without this module.

use starbreaker_blend::node_tree::SocketRef;

use crate::builder::{Builder, Operand, Setting};
use crate::library::Library;
use crate::planet_ground_bumps::{unpacked_bump, GroundFinish};
use crate::planet_ground_texture::{TextureAtlas, NO_TEXTURE};
use crate::surface::TextureFile;

/// The layers of an area with the colour under images of loose rock and under those of rock that shows. The alpha of the second one is how much of the ground is the
/// layer of bare rock.
pub const GROUND_COLOR_STONE: &str = "Ground Colour Stone";
pub const GROUND_COLOR_ROCK: &str = "Ground Colour Rock";
/// The parts of a repeat that a pixel is as large as where an image begins to fade out, and where it is gone: the shader at its best quality.
pub const CELL_FADE: [f64; 2] = [0.25, 0.5];
/// `medCellHash` of the shader.
const HASH: [f64; 3] = [0.1031, 0.1030, 0.0973];
const HASH_SHIFT: f64 = 19.19;
/// The random numbers of a cell come from its number in 16 bits.
const CELL_NUMBERS: f64 = 65536.0;
/// A pixel looks at its image from another direction than its cell if its ground looks this much more there (`GetGroundCellProjection`).
const OTHER_VIEW: f64 = 0.3;

/// A side of the cube around the body, with the cells of the area on it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CubeFace {
    /// 0 to 2: the axis of the body that it is on, and whether that is its negative end.
    pub axis: usize,
    pub negative: bool,
    /// The cells are counted the other way along the first of the two other axes.
    pub mirrored: bool,
    /// The number of the first cell in the image, as they are counted.
    pub first: [i64; 2],
    /// Cells across and down, and the row of the image where they start.
    pub size: [u32; 2],
    pub row: u32,
}

/// The images of the ground of an area. The paths are relative to the `.blend` file (`//...`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroundCells<'a> {
    pub image: &'a str,
    /// The normal and the smoothness of the same images, at the same places.
    pub bumps: &'a str,
    pub atlas: TextureAtlas,
    /// An image with a texel for each cell. Red is the number of its image or [`NO_TEXTURE`], green is 0 when the game looks at it from above, 1 from the side along the
    /// second axis of the flat mapping, and 2 along the first. Blue is for the four cells from this one on: the image where the layer of bare rock shows, or
    /// [`NO_TEXTURE`] when one of them has rock.
    pub cells: &'a str,
    /// Its texels, across and down.
    pub size: [u32; 2],
    /// Not empty.
    pub faces: &'a [CubeFace],
    /// Cells on half a side of the cube.
    pub cells_per_radius: f64,
    /// The first image that the game turns, the first one of rock that shows, and the first one of snow. All after it are of the same or a later kind.
    pub turned: u32,
    pub rock: u32,
    pub snow: u32,
    /// The origin of the object from the centre of the body, in the axes of the body and in units of the scene.
    pub origin: [f64; 3],
    /// Of the body, in units of the scene.
    pub radius: f64,
    /// How often an image repeats on the whole flat mapping, which goes from 0 to 1, and on a unit of height.
    pub repeats: f64,
    pub side_repeats: f64,
    /// How much an image changes the hue and the saturation.
    pub hue: f64,
    pub saturation: f64,
    pub snow_color: f64,
}

/// The ground of an area without its images.
pub(crate) struct UnderCells {
    /// What a point with no image shows.
    pub plain: SocketRef,
    /// The ground without the rock of the images, and the layers [`GROUND_COLOR_STONE`] and [`GROUND_COLOR_ROCK`].
    pub bare: SocketRef,
    pub stone: SocketRef,
    pub rock: SocketRef,
    /// How much of the ground is the layer of bare rock.
    pub rock_shows: SocketRef,
    /// From the camera, in units of the scene.
    pub distance: SocketRef,
}

/// The cell of a render sample.
struct SampleCell {
    /// The place of the cell in the image, in cells, and that of the first of the four around the point.
    place: SocketRef,
    corner: SocketRef,
    /// The numbers of the cell, before they are cut to 16 bits.
    number: SocketRef,
}

/// How the image of a cell lies on the ground. Each number is 0 or 1.
struct View {
    is_side: SocketRef,
    /// From the side along the first axis of the flat mapping.
    along_u: SocketRef,
}

/// The directions of the flat mapping at the origin of an area, and up. An area is small against the body.
fn flat_axes(origin: [f64; 3]) -> [[f64; 3]; 3] {
    let length = origin.iter().map(|axis| axis * axis).sum::<f64>().sqrt();
    let up @ [x, y, z] = origin.map(|axis| axis / length);
    let (above, side) = (1.0 + z.abs(), 1.0_f64.copysign(z));
    [[1.0 - x * x / above, -x * y / above, -side * x], [-x * y / above, 1.0 - y * y / above, -side * y], up]
}

impl Library {
    /// The colour of the ground of an area with the images of its cells, and their bumps and smoothness.
    pub(crate) fn celled_ground(&mut self, builder: &mut Builder, cells: &GroundCells, under: &UnderCells) -> (SocketRef, GroundFinish) {
        // New numbers for each render sample: the shaded point moves with each one.
        let geometry = builder.add("ShaderNodeNewGeometry");
        let position = builder.output(geometry, "Position");
        let noise = builder.labelled("ShaderNodeTexWhiteNoise", "Random For Each Sample");
        builder.link(position, (noise, 0));
        let color = builder.output(noise, "Color");
        let [random, right, down] = builder.split("ShaderNodeSeparateColor", color);
        let noise = builder.labelled("ShaderNodeTexWhiteNoise", "Random Cell For Each Sample");
        builder.link(color, (noise, 0));
        let random_cell = builder.output(noise, "Color");

        let cell = builder.sample_cell(cells, random_cell);
        let mut read = |place| {
            let address = builder.cell_address(cells.size, place);
            let texel = self.one_texel(builder, &TextureFile::data(cells.cells.to_owned()), address, "Ground Cells");
            let texel = builder.scaled(texel.into(), 255.0.into(), "");
            builder.split("ShaderNodeSeparateXYZ", texel)
        };
        let [own, view, _] = read(cell.place);
        let [_, _, under_rock] = read(cell.corner);
        // The layer of bare rock has the image of rock also where no cell around has it. The place on the image stays that of the cell.
        let shows = builder.number("GREATER_THAN", &[under.rock_shows.into(), 0.5.into()], "");
        let alone = builder.is_before(under_rock, NO_TEXTURE.into(), "No Rock Around");
        let other = builder.number("MULTIPLY", &[shows.into(), alone.into()], "");
        let image = builder.between(own, under_rock, other, "Ground Image");

        let axes = flat_axes(cells.origin);
        let geometry = builder.add("ShaderNodeNewGeometry");
        let normal = builder.output(geometry, "Normal");
        let normal = builder.turned(normal, ["WORLD", "OBJECT"], "");
        let view = builder.ground_view(axes, normal, view);
        let (flat, rise) = builder.ground_uv(cells.origin, cells.repeats);
        let uv = builder.cell_uv(cells, flat, rise, &view);
        let turn = builder.cell_turn(cells, own, cell.number);
        let uv = builder.turned_uv(uv, &turn);

        let (level, sharpness) = builder.ground_level(cells.origin, cells.repeats, &cells.atlas, under.distance, random);
        let shift = builder.combine(right, down, "Random Shift");
        let address = builder.atlas_address(&cells.atlas, image, uv, level, shift);
        let texel = self.one_texel(builder, &TextureFile { path: cells.image.to_owned(), color_space: "sRGB" }, address, "Ground Images");
        let bump = self.one_texel(builder, &TextureFile::data(cells.bumps.to_owned()), address, "Ground Image Bumps");

        let gone = builder.cells_gone(cells.atlas.size, sharpness);
        let there = builder.is_before(image, NO_TEXTURE.into(), "Has Image");
        let left = builder.number("SUBTRACT", &[1.0.into(), gone.into()], "");
        let part = builder.number("MULTIPLY", &[left.into(), there.into()], "Part Of Ground Image");
        let color = builder.image_on_ground(cells, texel, image, under);
        let color = builder.mixed(under.plain.into(), color.into(), part, "Ground With Images");
        (color, builder.cell_bump(cells.origin, axes, normal, &view, bump, &turn, part))
    }
}

/// The random place and the turn of the image of a cell.
struct Turn {
    /// The two random numbers, 0 to 1.
    shift: SocketRef,
    sine: SocketRef,
    cosine: SocketRef,
}

impl Builder<'_> {
    /// 1 when the whole number `value` is under the whole number `limit`.
    fn is_before(&mut self, value: SocketRef, limit: u32, label: &str) -> SocketRef {
        self.number("LESS_THAN", &[value.into(), (f64::from(limit) - 0.5).into()], label)
    }

    /// The number `from` where `part` is 0, and `to` where it is 1.
    fn between(&mut self, from: SocketRef, to: SocketRef, part: SocketRef, label: &str) -> SocketRef {
        let over = self.number("SUBTRACT", &[to.into(), from.into()], "");
        self.number("MULTIPLY_ADD", &[over.into(), part.into(), from.into()], label)
    }

    /// The cell that a render sample takes of the four around its point. `random` has two numbers from 0 to 1.
    fn sample_cell(&mut self, cells: &GroundCells, random: SocketRef) -> SampleCell {
        let point = self.position_from(0);
        let mut found: Option<(SocketRef, Operand)> = None;
        for face in cells.faces {
            let place = self.place_on_face(cells, face, point);
            // The number of a cell is that of the first one and its place. Whole numbers of 16 bits do not count.
            let first = [face.first[0], face.first[1] - i64::from(face.row)].map(|first| first.rem_euclid(CELL_NUMBERS as i64) as f64);
            let first = Operand::from([first[0], first[1], 0.0]);
            found = Some(match found {
                None => (place, first),
                Some((other_place, other_first)) => {
                    let is_on = self.is_on_face(cells.origin, face, point);
                    (self.mixed(other_place.into(), place.into(), is_on, ""), self.mixed(other_first, first, is_on, "").into())
                }
            });
        }
        let (place, first) = found.expect("an area lies on a side of the cube");
        let corner = self.vector("FLOOR", &[place.into()], "First Cell Around");
        let sample = self.vector("ADD", &[place.into(), random.into()], "");
        let sample = self.vector("MULTIPLY", &[sample.into(), [1.0, 1.0, 0.0].into()], "");
        let sample = self.vector("FLOOR", &[sample.into()], "Cell Of The Sample");
        SampleCell { place: sample, corner, number: self.vector("ADD", &[sample.into(), first], "Cell Number") }
    }

    /// The place of the point in the image of the cells, in cells, with a whole number in the middle of each. It works out the difference to the origin, as
    /// [`Self::ground_uv`] does: a side of the cube has about 1,000,000 cells, and 32 bits have no room for a part of one.
    fn place_on_face(&mut self, cells: &GroundCells, face: &CubeFace, point: SocketRef) -> SocketRef {
        let side = if face.negative { -1.0 } else { 1.0 };
        let depth = side * cells.origin[face.axis];
        let axes = [usize::from(face.axis == 0), if face.axis == 2 { 1 } else { 2 }];
        let from_origin: [SocketRef; 2] = std::array::from_fn(|index| {
            let mut along = [0.0; 3];
            along[axes[index]] = 1.0;
            along[face.axis] = -side * cells.origin[axes[index]] / depth;
            self.measure("DOT_PRODUCT", &[point.into(), along.into()], "")
        });
        let mut into = [0.0; 3];
        into[face.axis] = side;
        let deeper = self.measure("DOT_PRODUCT", &[point.into(), into.into()], "");
        let now = self.number("ADD", &[deeper.into(), depth.into()], "");
        let scale = self.number("DIVIDE", &[cells.cells_per_radius.into(), now.into()], "");
        let moved = self.combine(from_origin[0], from_origin[1], "");
        let moved = self.scaled(moved.into(), scale.into(), "");
        let turn = if face.mirrored { -1.0 } else { 1.0 };
        let start: [f64; 2] = std::array::from_fn(|index| {
            let along = cells.origin[axes[index]] / depth * cells.cells_per_radius * if index == 0 { turn } else { 1.0 };
            along - 0.5 - face.first[index] as f64
        });
        let place = self.vector("MULTIPLY_ADD", &[moved.into(), [turn, 1.0, 0.0].into(), [start[0], start[1], 0.0].into()], "Place In The Cells");
        // The cells at the edge of the image have no ground, so all that is outside has none.
        let last = face.size.map(|size| f64::from(size - 1));
        let place = self.vector("MAXIMUM", &[place.into(), [0.0; 3].into()], "");
        let place = self.vector("MINIMUM", &[place.into(), [last[0], last[1], 0.0].into()], "");
        self.vector("ADD", &[place.into(), [0.0, f64::from(face.row), 0.0].into()], "")
    }

    /// 1 when the point is on this side of the cube.
    fn is_on_face(&mut self, origin: [f64; 3], face: &CubeFace, point: SocketRef) -> SocketRef {
        let from_centre = self.vector("ADD", &[point.into(), origin.into()], "");
        let away = self.split("ShaderNodeSeparateXYZ", from_centre);
        let own = self.number("MULTIPLY", &[away[face.axis].into(), (if face.negative { -1.0 } else { 1.0 }).into()], "");
        let [first, second] = [(face.axis + 1) % 3, (face.axis + 2) % 3].map(|axis| self.number("ABSOLUTE", &[away[axis].into()], ""));
        let others = self.number("MAXIMUM", &[first.into(), second.into()], "");
        self.number("GREATER_THAN", &[own.into(), others.into()], "Is On This Side")
    }

    /// Where the image of the cells has the cell at `place`.
    fn cell_address(&mut self, [width, height]: [u32; 2], place: SocketRef) -> SocketRef {
        let [width, height] = [width, height].map(f64::from);
        self.vector("MULTIPLY_ADD", &[place.into(), [1.0 / width, -1.0 / height, 0.0].into(), [0.5 / width, 1.0 - 0.5 / height, 0.0].into()], "Ground Cells UV")
    }

    /// The direction from which a pixel looks at the image of its cell. `view` is that of the cell, as the image of the cells has it.
    fn ground_view(&mut self, axes: [[f64; 3]; 3], normal: SocketRef, view: SocketRef) -> View {
        let [u, v, up] = axes.map(|axis| {
            let along = self.measure("DOT_PRODUCT", &[normal.into(), axis.into()], "");
            self.number("ABSOLUTE", &[along.into()], "")
        });
        let is_side = self.number("GREATER_THAN", &[view.into(), 0.5.into()], "");
        let along_u = self.number("GREATER_THAN", &[view.into(), 1.5.into()], "");
        let side = self.between(v, u, along_u, "");
        let of_cell = self.between(up, side, is_side, "");
        let not_u = self.number("MAXIMUM", &[v.into(), up.into()], "");
        let most = self.number("MAXIMUM", &[u.into(), not_u.into()], "");
        let over = self.number("SUBTRACT", &[most.into(), of_cell.into()], "");
        let other = self.number("GREATER_THAN", &[over.into(), OTHER_VIEW.into()], "Looks Another Way");
        let own_u = self.number("GREATER_THAN", &[u.into(), not_u.into()], "");
        let own_side = self.number("GREATER_THAN", &[most.into(), up.into()], "");
        View { is_side: self.between(is_side, own_side, other, "From The Side"), along_u: self.between(along_u, own_u, other, "From The Side Along U") }
    }

    /// The place on the image before the cell turns it. `rise` is the height over the origin.
    fn cell_uv(&mut self, cells: &GroundCells, flat: SocketRef, rise: SocketRef, view: &View) -> SocketRef {
        let height = cells.origin.iter().map(|axis| axis * axis).sum::<f64>().sqrt() - cells.radius;
        let start = (-height * cells.side_repeats).rem_euclid(1.0);
        let up = self.number("MULTIPLY_ADD", &[rise.into(), (-cells.side_repeats).into(), start.into()], "Repeats Down The Side");
        let [u, v, _] = self.split("ShaderNodeSeparateXYZ", flat);
        let across = self.between(u, v, view.along_u, "");
        let down = self.between(v, up, view.is_side, "");
        let uv = self.combine(across, down, "");
        // A turn by 90 degrees keeps whole numbers whole.
        self.vector("FRACTION", &[uv.into()], "Ground Image UV")
    }

    /// The random numbers of a cell (`medCellHash`), and the turn that they give (`cellQuarterTurns`).
    fn cell_turn(&mut self, cells: &GroundCells, image: SocketRef, number: SocketRef) -> Turn {
        let [x, y, _] = self.split("ShaderNodeSeparateXYZ", number);
        let [x, y] = [x, y].map(|number| self.number("MODULO", &[number.into(), CELL_NUMBERS.into()], ""));
        // The products need the rounding of 32 bits, so there is one node for each.
        let products = [(x, HASH[0]), (y, HASH[1]), (x, HASH[2])].map(|(number, factor)| {
            let product = self.number("MULTIPLY", &[number.into(), factor.into()], "");
            self.number("FRACT", &[product.into()], "")
        });
        let mut shift = None;
        for index in 0..3 {
            let next = self.number("ADD", &[products[(index + 1) % 3].into(), HASH_SHIFT.into()], "");
            shift = Some(match shift {
                None => self.number("MULTIPLY", &[products[index].into(), next.into()], ""),
                Some(sum) => self.number("MULTIPLY_ADD", &[products[index].into(), next.into(), Operand::from(sum)], ""),
            });
        }
        let shift = shift.expect("three products");
        let [a, b, c] = products.map(|part| self.number("ADD", &[part.into(), shift.into()], ""));
        let [first, second] = [(b, c), (c, b)].map(|(added, factor)| {
            let sum = self.number("ADD", &[a.into(), added.into()], "");
            let product = self.number("MULTIPLY", &[sum.into(), factor.into()], "");
            self.number("FRACT", &[product.into()], "")
        });

        let sum = self.number("ADD", &[first.into(), second.into()], "");
        let part = self.number("FRACT", &[sum.into()], "");
        let quarters = self.number("MULTIPLY", &[part.into(), 4.0.into()], "");
        let quarters = self.number("FLOOR", &[quarters.into()], "");
        let stays = self.is_before(image, cells.turned, "");
        let turns = self.number("SUBTRACT", &[1.0.into(), stays.into()], "");
        let quarters = self.number("MULTIPLY", &[quarters.into(), turns.into()], "Quarter Turns");
        // The sine is 0, 1, 0, -1 for 0 to 3 of them, and the cosine 1, 0, -1, 0.
        let from = |builder: &mut Self, middle: f64| {
            let away = builder.number("SUBTRACT", &[quarters.into(), middle.into()], "");
            builder.number("ABSOLUTE", &[away.into()], "")
        };
        let sine = from(self, 1.0);
        let sine = self.number("SUBTRACT", &[1.0.into(), sine.into()], "Sine Of The Turn");
        let cosine = from(self, 2.0);
        let cosine = self.number("SUBTRACT", &[cosine.into(), 1.0.into()], "Cosine Of The Turn");
        Turn { shift: self.combine(first, second, "Random Place Of The Cell"), sine, cosine }
    }

    /// `(cos u - sin v, sin u + cos v)`, and the random shift.
    fn turned_uv(&mut self, uv: SocketRef, Turn { shift, sine, cosine }: &Turn) -> SocketRef {
        let [u, v, _] = self.split("ShaderNodeSeparateXYZ", uv);
        let back = self.number("MULTIPLY", &[(*sine).into(), (-1.0).into()], "");
        let turned = self.turned_by(u, v, *cosine, back);
        self.vector("ADD", &[turned.into(), (*shift).into()], "Turned Ground Image UV")
    }

    /// `(cosine u + sine v, cosine v - sine u)`.
    fn turned_by(&mut self, u: SocketRef, v: SocketRef, cosine: SocketRef, sine: SocketRef) -> SocketRef {
        let first = self.number("MULTIPLY", &[u.into(), cosine.into()], "");
        let first = self.number("MULTIPLY_ADD", &[v.into(), sine.into(), first.into()], "");
        let away = self.number("MULTIPLY", &[u.into(), sine.into()], "");
        let second = self.number("MULTIPLY", &[v.into(), cosine.into()], "");
        let second = self.number("SUBTRACT", &[second.into(), away.into()], "");
        self.combine(first, second, "")
    }

    /// How much of the images has faded out. `sharpness` is the logarithm of the texels of an image with `size` that a pixel is as large as.
    fn cells_gone(&mut self, size: u32, sharpness: SocketRef) -> SocketRef {
        let [start, end] = CELL_FADE.map(|part| (part * f64::from(size)).log2());
        let scale = 1.0 / (end - start);
        let gone = self.number("MULTIPLY_ADD", &[sharpness.into(), scale.into(), (-start * scale).into()], "");
        let gone = self.number("MAXIMUM", &[gone.into(), 0.0.into()], "");
        self.number("MINIMUM", &[gone.into(), 1.0.into()], "Ground Images Gone")
    }

    /// The colour of the ground with a texel of the image with this number.
    fn image_on_ground(&mut self, cells: &GroundCells, texel: SocketRef, image: SocketRef, under: &UnderCells) -> SocketRef {
        let [tint, light, rocky] = self.split("ShaderNodeSeparateColor", texel);
        let soil_or_stone = self.is_before(image, cells.rock, "");
        let rock = self.mixed(under.rock.into(), under.stone.into(), soil_or_stone, "Colour Of The Rock");
        let color = self.mixed(under.bare.into(), rock.into(), rocky, "Colour Under Ground Image");

        let split = self.labelled("ShaderNodeSeparateColor", "Hue And Lightness");
        self.set(split, "mode", Setting::Text("HSL"));
        self.link(color, (split, 0));
        let rest = self.number("SUBTRACT", &[1.0.into(), rocky.into()], "");
        let tint = self.number("SUBTRACT", &[tint.into(), 0.5.into()], "");
        let tint = self.number("MULTIPLY", &[tint.into(), rest.into()], "");
        let hue = self.number("MULTIPLY_ADD", &[tint.into(), cells.hue.into(), Operand::from((split, 0))], "");
        let hue = self.number("FRACT", &[hue.into()], "");
        let saturation = self.number("MULTIPLY_ADD", &[tint.into(), cells.saturation.into(), Operand::from((split, 1))], "");
        let saturation = self.number("MAXIMUM", &[saturation.into(), 0.0.into()], "");
        let saturation = self.number("MINIMUM", &[saturation.into(), 1.0.into()], "");
        let light = self.overlay(light, (split, 2));
        let joined = self.labelled("ShaderNodeCombineColor", "Ground Image On Ground");
        self.set(joined, "mode", Setting::Text("HSL"));
        for (index, value) in [hue, saturation, light].into_iter().enumerate() {
            self.link(value, (joined, index));
        }
        let snow = self.is_before(image, cells.snow, "Is Not Snow");
        self.mixed([cells.snow_color; 3].into(), (joined, 0).into(), snow, "")
    }

    /// The bump of a texel on the ground. An image that lies on the side has its `v` down.
    #[expect(clippy::too_many_arguments, reason = "all that a texel needs to lie on the ground")]
    fn cell_bump(
        &mut self, origin: [f64; 3], [u, v, up]: [[f64; 3]; 3], normal: SocketRef, view: &View, texel: SocketRef, turn: &Turn, part: SocketRef,
    ) -> GroundFinish {
        let (lean, rise, gloss) = unpacked_bump(self, texel);
        let strength = self.number("SQRT", &[part.into()], "Strength Of The Bumps");
        let lean = self.scaled(lean.into(), strength.into(), "");
        let [first, second, _] = self.split("ShaderNodeSeparateXYZ", lean);
        let lean = self.turned_by(first, second, turn.cosine, turn.sine);

        let position = self.position_from(0);
        let away = self.vector("ADD", &[position.into(), origin.into()], "");
        let up_here = self.vector("NORMALIZE", &[away.into()], "Up From The Body");
        let above = self.along_ground(up_here, lean);

        let [first, second, _] = self.split("ShaderNodeSeparateXYZ", lean);
        let across = self.mixed(u.into(), v.into(), view.along_u, "");
        let across = self.scaled(across.into(), first.into(), "");
        let down = self.scaled(up.map(|axis| -axis).into(), second.into(), "");
        let on_side = self.vector("ADD", &[across.into(), down.into()], "");
        let facing = self.mixed(v.into(), u.into(), view.along_u, "");
        let way = self.measure("DOT_PRODUCT", &[facing.into(), normal.into()], "");
        let way = self.number("SIGN", &[way.into()], "");
        let facing = self.scaled(facing.into(), way.into(), "");

        let side = self.mixed(above.into(), on_side.into(), view.is_side, "");
        let facing = self.mixed(up_here.into(), facing.into(), view.is_side, "Side Of The Image");
        let normal = self.bumped_normal(facing, side, rise);
        GroundFinish { normal, smoothness: self.number("MULTIPLY", &[gloss.into(), part.into()], "Smoothness Of The Ground Image") }
    }
}

#[cfg(test)]
mod tests;
