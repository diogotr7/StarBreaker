//! How much cloud is at a point in the air of a planet, as nodes: [`Library::cloud_density`], and how much of it is between
//! a point and the sun: [`Library::cloud_sun_depth`].
//!
//! The rule is that of `starbreaker-3d`, `planet/clouds.rs`. The export contract has it in steps, with the layout of the
//! images ("Clouds as a volume"). All lengths here are kilometres of the game: the ground of the air has the radius
//! [`CloudDensity::ground`] on each body.
//!
//! Two things are not as in the rule. A noise is read at one of the two levels that are next to the wanted one, picked at random for each render
//! sample: that is one read in place of two. And a point outside the layer has no cloud.

use std::f64::consts::TAU;

use starbreaker_blend::node_tree::{NodeGroup, SocketRef, SocketValue};

use crate::builder::{group_node_name, Builder, Operand, Setting};
use crate::layout::arrange;
use crate::library::Library;
use crate::surface::TextureFile;

/// The steps to the sun. Chosen, not game data. With a sun of 1 or 6 degrees 8 steps let 1.5 to 1.8 times the light of 192 steps through, and 24 steps 1.04 to
/// 1.08 times (WOR-5077).
const SUN_STEPS: usize = 24;
/// The longest way to the sun that counts, in thicknesses of the layer. Chosen, not game data: with a low sun the clouds further
/// away than that are between the sun and the point only in thin parts of the layer (WOR-4976).
const LONGEST_WAY: f64 = 4.0;

/// A noise volume as one image with all its levels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CloudNoiseImage<'a> {
    /// Relative to the `.blend` file (`//...`).
    pub image: &'a str,
    pub size: [usize; 2],
    /// How many slices are in a row.
    pub across: usize,
    /// The side of each level, each half of the one before, and its first row from the top.
    pub levels: &'a [[usize; 2]],
    /// Repeats for each kilometre.
    pub tiles: f64,
    pub level_bias: f64,
    /// What the values 0 and 1 stand for.
    pub range: [f64; 2],
}

/// A number that goes with the shape value of the type map: `bias + scale * shape`, from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ByShape {
    pub scale: f64,
    pub bias: f64,
}

/// What the density reads. The names are those of `clouds.volume` in `scene.json`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CloudDensity<'a> {
    pub property_map: &'a str,
    pub still_map: Option<&'a str>,
    pub type_map: &'a str,
    pub shape_noise: CloudNoiseImage<'a>,
    pub erosion_noise: CloudNoiseImage<'a>,
    /// The radius of the ground of the air.
    pub ground: f64,
    /// The bottom and the top of the layer, from the centre.
    pub layer: [f64; 2],
    /// The shift of the property map and of the shape noise in the file, a part of a turn.
    pub shift: f64,
    /// The part of the turn of the property map by the wind that the shape noise makes.
    pub noise_ratio: f64,
    pub improved_shaping: bool,
    pub shape_control: f64,
    pub erosion: f64,
    pub detail: ByShape,
    /// The turn of both noises at the top of the layer, and the part of it that counts.
    pub lean_turns: f64,
    pub lean: ByShape,
    pub occlusion_strength: f64,
    /// The part of the strength that goes with the density at the point.
    pub occlusion_local: f64,
}

impl CloudDensity<'_> {
    pub(crate) fn thickness(&self) -> f64 {
        self.layer[1] - self.layer[0]
    }
}

/// What all points of one ray share: sockets of the tree that reads the density.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CloudView {
    /// The turn of the property map, as a shift of its coordinates.
    pub(crate) map_shift: SocketRef,
    /// The turn of the shape noise around the north axis.
    pub(crate) cosine: SocketRef,
    pub(crate) sine: SocketRef,
    /// A random number for the level of the noise.
    pub(crate) random: SocketRef,
}

/// The names of [`CloudView`] as inputs of a group, in the order of its fields.
pub(crate) const VIEW_INPUTS: [&str; 4] = ["Map Shift", "Noise Cosine", "Noise Sine", "Random Level"];

impl CloudView {
    pub(crate) fn operands(self) -> [Operand; 4] {
        [self.map_shift, self.cosine, self.sine, self.random].map(Operand::from)
    }

    /// From the group input node, whose output `first` is the first of [`VIEW_INPUTS`].
    pub(crate) fn of_group(input: usize, first: usize) -> Self {
        let [map_shift, cosine, sine, random] = std::array::from_fn(|index| (input, first + index));
        Self { map_shift, cosine, sine, random }
    }
}

/// The inputs of a group: [`VIEW_INPUTS`] after the `own` ones. Those in `vectors` are vectors.
pub(crate) fn group_inputs<'n>(own: &[&'n str], vectors: &[&str]) -> Vec<(&'n str, SocketValue)> {
    let is_vector = |name: &str| name == VIEW_INPUTS[0] || vectors.contains(&name);
    let kind = |name: &str| if is_vector(name) { SocketValue::Vector([0.0; 3]) } else { SocketValue::Float(0.0) };
    own.iter().copied().chain(VIEW_INPUTS).map(|name| (name, kind(name))).collect()
}

impl Library {
    /// A node of the group at the index `group` with these inputs.
    pub(crate) fn group_with(&self, builder: &mut Builder, group: usize, label: &str, inputs: impl IntoIterator<Item = Operand>) -> usize {
        let node = builder.tree.group_node(builder.ptrs, group_node_name(), &self.groups[group], [0.0; 2]);
        builder.tree.node_mut(node).label = label.to_string().into();
        inputs.into_iter().enumerate().for_each(|(index, value)| builder.connect(value, (node, index)));
        node
    }

    /// The density and the occlusion at `position`, from the centre of the body. `level` is the binary logarithm of the
    /// length between two pixels there.
    pub(crate) fn cloud_density(&mut self, builder: &mut Builder, clouds: &CloudDensity, position: SocketRef, level: impl Into<Operand>, view: CloudView) -> [SocketRef; 2] {
        let group = self.density_group(builder, clouds);
        let node = self.group_with(builder, group, "Cloud Density", [position.into(), level.into()].into_iter().chain(view.operands()));
        [(node, 0), (node, 1)]
    }

    /// The density times the length from `position` to the top of the layer in the direction `to_sun`. Each step has its point at the part
    /// `jitter` of its length, and the steps get longer.
    pub(crate) fn cloud_sun_depth(
        &mut self, builder: &mut Builder, clouds: &CloudDensity, [position, to_sun, level, jitter]: [SocketRef; 4], view: CloudView,
    ) -> SocketRef {
        let group = self.sun_depth_group(builder, clouds);
        let inputs = [position, to_sun, level, jitter].map(Operand::from).into_iter().chain(view.operands());
        (self.group_with(builder, group, "Cloud To Sun", inputs), 0)
    }

    /// A file has one body, so one name is enough.
    fn density_group(&mut self, outer: &mut Builder, clouds: &CloudDensity) -> usize {
        const NAME: &str = "SB Cloud Density";
        if let Some(group) = self.group(NAME) {
            return group;
        }
        let float = SocketValue::Float(0.0);
        let inputs = group_inputs(&["Position", "Level"], &["Position"]);
        let mut group = NodeGroup::new(outer.ptrs, NAME, &inputs, &[("Density", float), ("Occlusion", float)]);
        let input = group.input_node(outer.ptrs, [0.0; 2]);
        let output = group.output_node(outer.ptrs, [0.0; 2]);
        let mut builder = Builder { ptrs: &mut *outer.ptrs, tree: &mut group.tree };
        let found = self.density_nodes(&mut builder, clouds, (input, 0), (input, 1), CloudView::of_group(input, 2));
        found.into_iter().enumerate().for_each(|(index, value)| builder.link(value, (output, index)));
        arrange(&mut group.tree);
        self.insert(group, None)
    }

    fn density_nodes(&mut self, builder: &mut Builder, clouds: &CloudDensity, position: SocketRef, level: SocketRef, view: CloudView) -> [SocketRef; 2] {
        let radius = builder.measure("LENGTH", &[position.into()], "Radius");
        let up = builder.vector("NORMALIZE", &[position.into()], "Up");
        let uv = builder.map_uv_of(up);
        let moved = builder.vector("ADD", &[uv.into(), view.map_shift.into()], "Property UV");
        let property = self.planet_image(builder, &TextureFile::data(clouds.property_map.into()), moved, "Cloud Property", "REPEAT");
        let [mut kind, _, mut cover] = builder.split("ShaderNodeSeparateColor", property);
        if let Some(still) = clouds.still_map {
            let still = self.planet_image(builder, &TextureFile::data(still.into()), uv, "Cloud Still", "REPEAT");
            let [offset, stencil, _] = builder.split("ShaderNodeSeparateColor", still);
            kind = builder.number("ADD", &[kind.into(), offset.into()], "Type");
            cover = builder.number("MULTIPLY", &[cover.into(), stencil.into()], "Cover");
        }

        let [bottom, _] = clouds.layer;
        let height = builder.number("MULTIPLY_ADD", &[radius.into(), (1.0 / clouds.thickness()).into(), (-bottom / clouds.thickness()).into()], "Height In Layer");
        let address = builder.combine(kind, height, "Type UV");
        let types = self.planet_image(builder, &TextureFile::data(clouds.type_map.into()), address, "Cloud Types", "EXTEND");
        let [density, shape, noise_kind] = builder.split("ShaderNodeSeparateColor", types);
        let occlusion = builder.output(types.0, "Alpha");
        let [over, under] = [("GREATER_THAN", 0.0), ("LESS_THAN", 1.0)].map(|(is, edge)| builder.number(is, &[height.into(), edge.into()], ""));
        let is_in = builder.number("MULTIPLY", &[over.into(), under.into()], "In Layer");
        let density = builder.number("MULTIPLY", &[density.into(), is_in.into()], "");
        let density = if clouds.improved_shaping { builder.number("MULTIPLY", &[density.into(), cover.into()], "Covered Density") } else { density };

        // 1 - `low` of the contract. With 0 the division below gives 0.
        let soft = builder.number("SUBTRACT", &[1.0.into(), shape.into()], "");
        let amount = builder.number("MULTIPLY", &[density.into(), clouds.shape_control.into()], "");
        let amount = builder.clamped("MULTIPLY", &[amount.into(), soft.into()], "Cloud Amount");

        let leaning = builder.leaning(clouds, position, radius, shape, height);
        let turned = builder.turned_around_north(leaning, view.cosine.into(), view.sine.into());
        let [first, second] = self.cloud_noise(builder, &clouds.shape_noise, turned, level, view.random, "Cloud Shape Noise").map(|value| {
            let [low, high] = clouds.shape_noise.range;
            builder.clamped("MULTIPLY_ADD", &[value.into(), (high - low).into(), low.into()], "")
        });
        let noise = if clouds.improved_shaping { builder.between(first, second, noise_kind, "Shape Noise") } else { first };
        let above = builder.number("ADD", &[noise.into(), amount.into()], "");
        let above = builder.number("SUBTRACT", &[above.into(), 1.0.into()], "");
        let shaped = builder.clamped("DIVIDE", &[above.into(), amount.into()], "Shaped");

        let [erosion, _] = self.cloud_noise(builder, &clouds.erosion_noise, leaning, level, view.random, "Cloud Erosion Noise");
        let other = builder.number("SUBTRACT", &[1.0.into(), erosion.into()], "");
        let erosion = builder.between(other, erosion, noise_kind, "");
        let erosion = builder.number("MULTIPLY", &[erosion.into(), clouds.erosion.into()], "Erosion");
        let left = builder.number("SUBTRACT", &[shaped.into(), erosion.into()], "");
        // A full erosion leaves nothing: a division by 0 gives 0.
        let whole = builder.number("SUBTRACT", &[1.0.into(), erosion.into()], "");
        let whole = builder.number("MAXIMUM", &[whole.into(), 0.0.into()], "");
        let eroded = builder.clamped("DIVIDE", &[left.into(), whole.into()], "Eroded");

        let detail = builder.by_shape(clouds.detail, shape);
        let full = builder.number("SUBTRACT", &[1.0.into(), density.into()], "");
        let density = builder.number("MULTIPLY_ADD", &[full.into(), detail.into(), density.into()], "");
        let density = builder.number("MULTIPLY", &[eroded.into(), density.into()], "Density");

        let strength = clouds.occlusion_strength;
        let taken = builder.number("MULTIPLY_ADD", &[shaped.into(), (strength * clouds.occlusion_local).into(), (strength * (1.0 - clouds.occlusion_local)).into()], "");
        let open = builder.number("SUBTRACT", &[1.0.into(), occlusion.into()], "");
        let mut taken = builder.number("MULTIPLY", &[taken.into(), open.into()], "");
        if clouds.improved_shaping {
            taken = builder.number("MULTIPLY", &[taken.into(), cover.into()], "");
        }
        let sum = builder.number("ADD", &[occlusion.into(), taken.into()], "");
        [density, builder.number("DIVIDE", &[occlusion.into(), sum.into()], "Occlusion")]
    }

    /// The two channels of a noise at the point `at`.
    fn cloud_noise(&mut self, builder: &mut Builder, noise: &CloudNoiseImage, at: SocketRef, level: SocketRef, random: SocketRef, label: &str) -> [SocketRef; 2] {
        let [side, _] = noise.levels[0];
        let at = builder.scaled(at.into(), noise.tiles.into(), "");
        let at = builder.vector("FRACTION", &[at.into()], "Place In Noise");
        let [x, y, z] = builder.split("ShaderNodeSeparateXYZ", at);

        let level = builder.number("ADD", &[level.into(), ((noise.tiles * side as f64).log2() + noise.level_bias).into()], "");
        let level = builder.number("MAXIMUM", &[level.into(), 0.0.into()], "Wanted Level");
        let level = builder.number("ADD", &[level.into(), random.into()], "");
        let level = builder.number("FLOOR", &[level.into()], "");
        let level = builder.number("MINIMUM", &[level.into(), ((noise.levels.len() - 1) as f64).into()], "Level");
        let part = builder.number("POWER", &[0.5.into(), level.into()], "");
        let side = builder.number("MULTIPLY", &[part.into(), (side as f64).into()], "Side");
        let mut top = Operand::from(noise.levels[0][1] as f64);
        for (index, pair) in noise.levels.windows(2).enumerate() {
            let is_over = builder.number("GREATER_THAN", &[level.into(), (index as f64 + 0.5).into()], "");
            top = builder.number("MULTIPLY_ADD", &[is_over.into(), (pair[1][1] as f64 - pair[0][1] as f64).into(), top], "First Row").into();
        }

        let depth = builder.number("MULTIPLY_ADD", &[z.into(), side.into(), (-0.5).into()], "");
        let slice = builder.number("FLOOR", &[depth.into()], "");
        let between = builder.number("SUBTRACT", &[depth.into(), slice.into()], "Between Slices");
        // The slice before the first is the last. The remainder of a number under 0 is under 0 in Blender.
        let slice = builder.number("ADD", &[slice.into(), side.into()], "");
        let slice = builder.number("MODULO", &[slice.into(), side.into()], "Slice");
        let row = builder.number("DIVIDE", &[slice.into(), (noise.across as f64).into()], "");
        let row = builder.number("FLOOR", &[row.into()], "Row Of Slice");
        let column = builder.number("MULTIPLY_ADD", &[row.into(), (-(noise.across as f64)).into(), slice.into()], "Column Of Slice");

        let cell = builder.number("ADD", &[side.into(), 2.0.into()], "Cell");
        // From the corner of the cell, over its border.
        let [x, y] = [x, y].map(|axis| builder.number("MULTIPLY_ADD", &[axis.into(), side.into(), 1.0.into()], ""));
        let x = builder.number("MULTIPLY_ADD", &[column.into(), cell.into(), x.into()], "");
        let y = builder.number("MULTIPLY_ADD", &[row.into(), cell.into(), y.into()], "");
        let y = builder.number("ADD", &[y.into(), top], "");
        let [width, height] = noise.size.map(|size| size as f64);
        let u = builder.number("DIVIDE", &[x.into(), width.into()], "");
        let v = builder.number("MULTIPLY_ADD", &[y.into(), (-1.0 / height).into(), 1.0.into()], "");
        let address = builder.combine(u, v, "Noise UV");
        let texel = self.planet_image(builder, &TextureFile::data(noise.image.into()), address, label, "EXTEND");
        let [red, green, blue] = builder.split("ShaderNodeSeparateColor", texel);
        let alpha = builder.output(texel.0, "Alpha");
        [(red, blue), (green, alpha)].map(|(here, next)| builder.between(here, next, between, ""))
    }

    fn sun_depth_group(&mut self, outer: &mut Builder, clouds: &CloudDensity) -> usize {
        const NAME: &str = "SB Cloud To Sun";
        if let Some(group) = self.group(NAME) {
            return group;
        }
        let inputs = group_inputs(&["Position", "To Sun", "Level", "Jitter"], &["Position", "To Sun"]);
        let mut group = NodeGroup::new(outer.ptrs, NAME, &inputs, &[("Depth", SocketValue::Float(0.0))]);
        let input = group.input_node(outer.ptrs, [0.0; 2]);
        let output = group.output_node(outer.ptrs, [0.0; 2]);
        let mut builder = Builder { ptrs: &mut *outer.ptrs, tree: &mut group.tree };
        let [position, to_sun, level, jitter] = std::array::from_fn(|index| (input, index));
        let view = CloudView::of_group(input, 4);

        let top = clouds.layer[1];
        let along = builder.measure("DOT_PRODUCT", &[position.into(), to_sun.into()], "");
        let radius_squared = builder.measure("DOT_PRODUCT", &[position.into(), position.into()], "");
        let square = builder.number("MULTIPLY", &[along.into(), along.into()], "");
        let square = builder.number("SUBTRACT", &[square.into(), radius_squared.into()], "");
        let square = builder.number("ADD", &[square.into(), (top * top).into()], "");
        let root = builder.number("SQRT", &[square.into()], "");
        let way = builder.number("SUBTRACT", &[root.into(), along.into()], "");
        let way = builder.number("MINIMUM", &[way.into(), (LONGEST_WAY * clouds.thickness()).into()], "Way To Sun");
        let mut depth = Operand::from(0.0);
        for index in 0..SUN_STEPS {
            let [from, to] = [index, index + 1].map(|edge| (edge as f64 / SUN_STEPS as f64).powi(2));
            let jitter = builder.after(depth, jitter);
            let place = builder.number("MULTIPLY_ADD", &[jitter.into(), (to - from).into(), from.into()], "");
            let place = builder.number("MULTIPLY", &[place.into(), way.into()], "");
            let place = builder.scaled(to_sun.into(), place.into(), "");
            let place = builder.vector("ADD", &[position.into(), place.into()], "");
            let [density, _] = self.cloud_density(&mut builder, clouds, place, level, view);
            depth = builder.number("MULTIPLY_ADD", &[density.into(), (to - from).into(), depth], "").into();
        }
        let depth = builder.number("MULTIPLY", &[depth, way.into()], "Depth");
        builder.link(depth, (output, 0));
        arrange(&mut group.tree);
        self.insert(group, None)
    }
}

impl Builder<'_> {
    /// `number`, for a step that waits for the sum `before` of the steps before it. It adds nothing. Without it Cycles starts all steps at once and holds the numbers of each
    /// (see [`Builder::start_after`]).
    pub(crate) fn after(&mut self, before: Operand, number: SocketRef) -> SocketRef {
        match before {
            Operand::Socket(_) => self.number("MULTIPLY_ADD", &[before, 0.0.into(), number.into()], "Starts After"),
            // The first step has none before it.
            _ => number,
        }
    }

    /// A Math node whose result is held from 0 to 1.
    pub(crate) fn clamped(&mut self, operation: &str, operands: &[Operand], label: &str) -> SocketRef {
        let result = self.number(operation, operands, label);
        self.set(result.0, "use_clamp", Setting::Bool(true));
        result
    }

    fn by_shape(&mut self, rule: ByShape, shape: SocketRef) -> SocketRef {
        self.clamped("MULTIPLY_ADD", &[shape.into(), rule.scale.into(), rule.bias.into()], "")
    }

    /// `position` turned around the north axis.
    fn turned_around_north(&mut self, position: SocketRef, cosine: Operand, sine: Operand) -> SocketRef {
        let [x, y, z] = self.split("ShaderNodeSeparateXYZ", position);
        let [across, along] = [x, y].map(|axis| self.number("MULTIPLY", &[axis.into(), sine], ""));
        let x = self.number("MULTIPLY", &[x.into(), cosine], "");
        let x = self.number("SUBTRACT", &[x.into(), along.into()], "");
        let y = self.number("MULTIPLY_ADD", &[y.into(), cosine, across.into()], "");
        let node = self.labelled("ShaderNodeCombineXYZ", "Turned");
        [x, y, z].into_iter().enumerate().for_each(|(axis, value)| self.link(value, (node, axis)));
        (node, 0)
    }

    /// Where both noises are read for `position`: the clouds lean more to the top of the layer.
    fn leaning(&mut self, clouds: &CloudDensity, position: SocketRef, radius: SocketRef, shape: SocketRef, height: SocketRef) -> SocketRef {
        if clouds.lean_turns == 0.0 {
            return position;
        }
        let (sine, cosine) = (TAU * clouds.lean_turns).sin_cos();
        let there = self.turned_around_north(position, cosine.into(), sine.into());
        let part = self.by_shape(clouds.lean, shape);
        let part = self.number("MULTIPLY", &[part.into(), height.into()], "Part Of Lean");
        let way = self.vector("SUBTRACT", &[there.into(), position.into()], "");
        let way = self.scaled(way.into(), part.into(), "");
        let there = self.vector("ADD", &[position.into(), way.into()], "");
        let there = self.vector("NORMALIZE", &[there.into()], "");
        self.scaled(there.into(), radius.into(), "Leaning")
    }
}

#[cfg(test)]
pub(crate) mod tests;
