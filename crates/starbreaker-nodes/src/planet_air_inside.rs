//! The air of a planet from inside it: [`Library::air_in_front`] is the light of the air between the camera and the point
//! that it sees, and what that air lets through.
//!
//! From outside, the shell reads finished sums ([`crate::planet_air`]). A camera inside can be at any height and see a point
//! at any distance, which is too much for an image. So the nodes do the sum of `starbreaker-3d`, `planet/air.rs` themselves,
//! in [`STEPS`] steps with no noise. They have the densities as formulas, and read the light that is at a height of the air
//! from one image ([`AirInsideLayout`]).
//!
//! The light on a surface in the air is that of its height too ([`Library::light_at_height`]): the sun from that image and the sky from a second one.
//!
//! The nodes are three groups: the way from the camera to the point, in it a way with a known start and length, which the clouds use
//! too ([`Library::air_on_way`]), and in that one step of the sum. The first gives no light and
//! lets all through where the camera is outside the air, because the shell shows it then, and for a ray that does not come
//! from the camera: such a ray finds the light of the sky in the shell ([`crate::planet_sky_light`]). A placed object gets them in its
//! own material ([`crate::object_air`]).
//!
//! The steps are short near the lowest point of the way, where the air is dense: the way from there grows with the square
//! of the step.

use starbreaker_blend::node_tree::{NodeGroup, SocketRef, SocketValue};
use starbreaker_blend::PtrAlloc;

use crate::builder::{group_node_name, Builder, Operand};
use crate::layout::arrange;
use crate::library::Library;
use crate::planet_air::{side_of, AirSeen};

/// Chosen, not game data. With 12 steps the light is within about 1 % of the sum with 4000 steps, also from the ground up through all the
/// air, and with 8 it is within 2.5 %.
const STEPS: usize = 12;
/// The size of a band of the image: heights of the sun, and heights over the ground.
const SUN_HEIGHTS: usize = 128;
const HEIGHTS: usize = 64;
const BANDS: usize = 3;

/// A part of the air that gets thinner with the height.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AirPart {
    /// The height, in ground radii, over which it gets thinner by the factor e.
    pub scale: f64,
    /// What it scatters at the ground, for each ground radius of the way.
    pub scatter: [f64; 3],
    /// What it takes away there.
    pub extinction: [f64; 3],
}

/// The part that only absorbs: the density is `exp(-6 |x|^2.5)` with `x` = -1 to 1 through its thickness.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AirLayer {
    pub height: f64,
    pub half_thickness: f64,
    pub extinction: [f64; 3],
}

/// The air as a camera inside it needs it. Lengths are in radii of the ground of the air, which can be under the ground that you see.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AirInside<'a> {
    /// The image, relative to the `.blend` file (`//...`).
    pub light: &'a str,
    /// The image of the light of the sky on flat ground at each height: [`AirInsideLayout::SKY_SIZE`]. Only surfaces read it: empty for the clouds.
    pub sky: &'a str,
    /// The radius of the ground of the air in units of the mesh.
    pub ground_radius: f64,
    /// The radius of the top of the air.
    pub top: f64,
    pub rayleigh: AirPart,
    pub mie: AirPart,
    pub mie_g: f64,
    /// The Mie light starts at the first length of the way, and is whole after the second one more. That one is 0 where all ways have it.
    pub mie_ramp: [f64; 2],
    pub layer: Option<AirLayer>,
    /// The light of the sun lamp times the tint of the air.
    pub sun: [f64; 3],
}

/// What a texel of the image is, for air with its top at `top` ground radii.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AirInsideLayout {
    top: f64,
}

/// The bands of the image, from the top.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightInside {
    /// What the Rayleigh part gets: the sun, and the light of the night from the other side.
    Rayleigh,
    /// What the Mie part gets: the sun.
    Mie,
    /// The light that the air scatters many times.
    Many,
}

impl AirInsideLayout {
    pub const SIZE: [usize; 2] = [SUN_HEIGHTS, BANDS * HEIGHTS];
    /// The image of the sky: one band.
    pub const SKY_SIZE: [usize; 2] = [SUN_HEIGHTS, HEIGHTS];

    pub fn new(top: f64) -> Self {
        Self { top }
    }

    /// The light of the texel in this column and line of the file, from the top, with its distance from the centre in ground
    /// radii and the cosine between up and the way to the sun.
    pub fn place(&self, [column, line]: [usize; 2]) -> (LightInside, f64, f64) {
        let band = [LightInside::Rayleigh, LightInside::Mie, LightInside::Many][line / HEIGHTS];
        let (radius, sun_height) = self.sky_place([column, line % HEIGHTS]);
        (band, radius, sun_height)
    }

    /// The same for the image of the sky, which has one light.
    pub fn sky_place(&self, [column, line]: [usize; 2]) -> (f64, f64) {
        let to_horizon = (HEIGHTS - 1 - line) as f64 / (HEIGHTS - 1) as f64 * self.horizon();
        let radius = (1.0 + to_horizon * to_horizon).sqrt();
        let place = 2.0 * column as f64 / (SUN_HEIGHTS - 1) as f64 - 1.0;
        let over_horizon = place * place.abs() * self.highest_sun();
        (radius, (over_horizon - to_horizon / radius).clamp(-1.0, 1.0))
    }

    /// From the top of the air to the horizon.
    fn horizon(&self) -> f64 {
        (self.top * self.top - 1.0).sqrt()
    }

    /// The most that the cosine of the sun can be over that of the horizon, which is under 0 at each height.
    fn highest_sun(&self) -> f64 {
        1.0 + side_of(1.0 / self.top)
    }
}

/// The inputs of the group of one step, in the order of its sockets.
const STEP_INPUTS: [&str; 14] = [
    "From", "To", "Start", "Rate", "Lowest", "Radius Squared", "Along", "Sun Height", "To Sun", "Rayleigh Phase", "Mie Phase", "Mie Ramp", "Light", "Through",
];
/// The first of them that is a vector.
const LIGHT_BEFORE: usize = 12;

impl Library {
    /// The air between the camera and the point `position`, from the centre of the body in units of the mesh. `sight` is
    /// the direction from the camera and `to_sun` that to the sun, in the same axes.
    pub(crate) fn air_in_front(&mut self, builder: &mut Builder, air: &AirInside, position: SocketRef, sight: SocketRef, to_sun: Operand) -> AirSeen {
        let group = self.air_group(builder.ptrs, air);
        let node = builder.tree.group_node(builder.ptrs, group_node_name(), &self.groups[group], [0.0; 2]);
        builder.tree.node_mut(node).label = "Air In Front".into();
        for (index, value) in [position.into(), sight.into(), to_sun].into_iter().enumerate() {
            builder.connect(value, (node, index));
        }
        AirSeen { light: (node, 0), through: (node, 1) }
    }

    /// The same for a way that is known: from `camera` in the direction `sight`, with the length `way`, all in ground radii.
    pub(crate) fn air_on_way(&mut self, builder: &mut Builder, air: &AirInside, [camera, sight]: [SocketRef; 2], to_sun: Operand, way: SocketRef) -> AirSeen {
        let group = self.way_group(builder.ptrs, air);
        let node = self.group_with(builder, group, "Air On Way", [camera.into(), sight.into(), to_sun, way.into()]);
        AirSeen { light: (node, 0), through: (node, 1) }
    }

    /// The group of the way from the camera. A file has one body, so one name is enough.
    fn air_group(&mut self, ptrs: &mut PtrAlloc, air: &AirInside) -> usize {
        const NAME: &str = "SB Air In Front";
        if let Some(group) = self.group(NAME) {
            return group;
        }
        let vector = SocketValue::Vector([0.0; 3]);
        let mut group = NodeGroup::new(ptrs, NAME, &[("Position", vector), ("Sight", vector), ("To Sun", vector)], &[("Light", vector), ("Through", vector)]);
        let input = group.input_node(ptrs, [0.0; 2]);
        let output = group.output_node(ptrs, [0.0; 2]);
        let mut builder = Builder { ptrs, tree: &mut group.tree };
        let [position, sight, to_sun] = [0, 1, 2].map(|index| (input, index));

        let node = builder.add("ShaderNodeCameraData");
        let distance = builder.output(node, "View Distance");
        let distance = builder.number("MULTIPLY", &[distance.into(), (1.0 / air.ground_radius).into()], "Way To Point");
        let position = builder.scaled(position.into(), (1.0 / air.ground_radius).into(), "Position");
        let back = builder.scaled(sight.into(), distance.into(), "");
        let camera = builder.vector("SUBTRACT", &[position.into(), back.into()], "Camera");
        let radius_squared = builder.measure("DOT_PRODUCT", &[camera.into(), camera.into()], "Radius Squared");
        let is_inside = builder.number("GREATER_THAN", &[(air.top * air.top).into(), radius_squared.into()], "Camera In Air");
        let node = builder.add("ShaderNodeLightPath");
        let is_camera_ray = builder.output(node, "Is Camera Ray");
        let shows = builder.number("MULTIPLY", &[is_inside.into(), is_camera_ray.into()], "");
        // A way with no length has no light and lets all through.
        let way = builder.number("MULTIPLY", &[distance.into(), shows.into()], "Way");
        let seen = self.air_on_way(&mut builder, air, [camera, sight], to_sun.into(), way);
        builder.link(seen.light, (output, 0));
        builder.link(seen.through, (output, 1));
        arrange(&mut group.tree);
        self.insert(group, None)
    }

    fn way_group(&mut self, ptrs: &mut PtrAlloc, air: &AirInside) -> usize {
        const NAME: &str = "SB Air On Way";
        if let Some(group) = self.group(NAME) {
            return group;
        }
        let step = self.step_group(ptrs, air);
        let vector = SocketValue::Vector([0.0; 3]);
        let mut group = NodeGroup::new(ptrs, NAME, &[("Camera", vector), ("Sight", vector), ("To Sun", vector), ("Way", SocketValue::Float(0.0))], &[("Light", vector), ("Through", vector)]);
        let input = group.input_node(ptrs, [0.0; 2]);
        let output = group.output_node(ptrs, [0.0; 2]);
        let mut builder = Builder { ptrs, tree: &mut group.tree };
        let [camera, sight, to_sun, way] = [0, 1, 2, 3].map(|index| (input, index));

        let radius_squared = builder.measure("DOT_PRODUCT", &[camera.into(), camera.into()], "Radius Squared");
        let along = builder.measure("DOT_PRODUCT", &[camera.into(), sight.into()], "Along");
        let sun_height = builder.measure("DOT_PRODUCT", &[camera.into(), to_sun.into()], "Sun Height");
        let to_sun = builder.measure("DOT_PRODUCT", &[sight.into(), to_sun.into()], "Sight To Sun");
        let [rayleigh_phase, mie_phase] = builder.phases(to_sun, air.mie_g);
        let ramp = builder.mie_ramp(way, air.mie_ramp);
        let mie_phase = builder.number("MULTIPLY", &[mie_phase.into(), ramp], "Mie Phase");

        let lowest = builder.number("MULTIPLY", &[along.into(), (-1.0).into()], "");
        let lowest = builder.number("MAXIMUM", &[lowest.into(), 0.0.into()], "");
        let lowest = builder.number("MINIMUM", &[lowest.into(), way.into()], "Way To Lowest");
        let rest = builder.number("SUBTRACT", &[way.into(), lowest.into()], "");
        let [before, after] = [lowest, rest].map(|part| builder.number("SQRT", &[part.into()], ""));
        let start = builder.number("MULTIPLY", &[before.into(), (-1.0).into()], "Start");
        let rate = builder.number("ADD", &[before.into(), after.into()], "Rate");

        let mut seen = [Operand::from([0.0; 3]), Operand::from([1.0; 3])];
        for index in 0..STEPS {
            let node = builder.tree.group_node(builder.ptrs, group_node_name(), &self.groups[step], [0.0; 2]);
            builder.tree.node_mut(node).label = format!("Step {}", index + 1);
            let [from, to] = [index, index + 1].map(|edge| Operand::from(edge as f64 / STEPS as f64));
            let [light, through] = seen;
            let values: [Operand; STEP_INPUTS.len()] = [
                from, to, start.into(), rate.into(), lowest.into(), radius_squared.into(), along.into(), sun_height.into(), to_sun.into(), rayleigh_phase.into(),
                mie_phase.into(), ramp, light, through,
            ];
            values.into_iter().enumerate().for_each(|(input, value)| builder.connect(value, (node, input)));
            seen = [(node, 0).into(), (node, 1).into()];
        }
        let light = builder.vector("MULTIPLY", &[seen[0], air.sun.into()], "Air Light");
        // It adds nothing. Cycles makes all nodes that one shader needs before the next shader. The light of a surface needs
        // what comes through and its haze is a second shader, so all steps would keep their numbers for that one, which is
        // most of the 255 that Cycles can hold. In this way each step is finished before the next one.
        let through = builder.vector("MULTIPLY_ADD", &[light.into(), [0.0; 3].into(), seen[1]], "Through With The Light");
        builder.link(light, (output, 0));
        builder.link(through, (output, 1));
        arrange(&mut group.tree);
        self.insert(group, None)
    }

    /// The group of one step: it adds the light of a piece of the way to that of the pieces before it.
    fn step_group(&mut self, ptrs: &mut PtrAlloc, air: &AirInside) -> usize {
        let (vector, float) = (SocketValue::Vector([0.0; 3]), SocketValue::Float(0.0));
        let inputs: Vec<_> = STEP_INPUTS.iter().enumerate().map(|(index, name)| (*name, if index < LIGHT_BEFORE { float } else { vector })).collect();
        let mut group = NodeGroup::new(ptrs, "SB Air Step", &inputs, &[("Light", vector), ("Through", vector)]);
        let input = group.input_node(ptrs, [0.0; 2]);
        let output = group.output_node(ptrs, [0.0; 2]);
        let mut builder = Builder { ptrs, tree: &mut group.tree };
        let [from, to, start, rate, lowest, radius_squared, along, sun_height, to_sun, rayleigh_phase, mie_phase, ramp, light, through] =
            std::array::from_fn(|index| (input, index));

        let [from, to] = [from, to].map(|edge| {
            let side = builder.number("MULTIPLY_ADD", &[edge.into(), rate.into(), start.into()], "");
            let size = builder.number("ABSOLUTE", &[side.into()], "");
            builder.number("MULTIPLY_ADD", &[side.into(), size.into(), lowest.into()], "Edge")
        });
        let length = builder.number("SUBTRACT", &[to.into(), from.into()], "Length");
        let sum = builder.number("ADD", &[from.into(), to.into()], "");
        let way = builder.number("MULTIPLY", &[sum.into(), 0.5.into()], "Way To Middle");

        let square = builder.number("MULTIPLY_ADD", &[along.into(), 2.0.into(), way.into()], "");
        let square = builder.number("MULTIPLY_ADD", &[square.into(), way.into(), radius_squared.into()], "");
        let radius = builder.number("SQRT", &[square.into()], "Radius");
        let height = builder.number("SUBTRACT", &[radius.into(), 1.0.into()], "");
        // As in the game, the air is not denser than at its ground.
        let height = builder.number("MAXIMUM", &[height.into(), 0.0.into()], "Height");
        let sun_height = builder.number("MULTIPLY_ADD", &[to_sun.into(), way.into(), sun_height.into()], "");
        let sun_height = builder.number("DIVIDE", &[sun_height.into(), radius.into()], "Sun Height");
        let [rayleigh_light, mie_light, many] = self.light_inside(&mut builder, air, square, radius, sun_height);

        let [rayleigh, mie] = [(air.rayleigh, "Rayleigh"), (air.mie, "Mie")].map(|(part, label)| {
            let density = builder.number("MULTIPLY", &[height.into(), (-1.0 / part.scale).into()], "");
            let density = builder.number("EXPONENT", &[density.into()], label);
            [part.scatter, part.extinction].map(|coefficient| builder.scaled(coefficient.into(), density.into(), ""))
        });
        let mut extinction = builder.vector("ADD", &[rayleigh[1].into(), mie[1].into()], "Extinction");
        if let Some(layer) = air.layer {
            let absorbs = builder.absorbs(height, &layer);
            extinction = builder.vector("ADD", &[extinction.into(), absorbs.into()], "Extinction With Layer");
        }

        let from_rayleigh = builder.scaled(rayleigh_light.into(), rayleigh_phase.into(), "");
        let from_rayleigh = builder.vector("ADD", &[from_rayleigh.into(), many.into()], "");
        let from_mie = builder.scaled(mie_light.into(), mie_phase.into(), "");
        let many = builder.scaled(many.into(), ramp.into(), "");
        let from_mie = builder.vector("ADD", &[from_mie.into(), many.into()], "");
        let from_mie = builder.vector("MULTIPLY", &[from_mie.into(), mie[0].into()], "");
        let source = builder.vector("MULTIPLY_ADD", &[from_rayleigh.into(), rayleigh[0].into(), from_mie.into()], "Scattered Light");

        // The light of a step with a constant density.
        let depth = builder.scaled(extinction.into(), length.into(), "");
        let lets = builder.lets_through(depth, "Through Step");
        let loss = builder.vector("SUBTRACT", &[[1.0; 3].into(), lets.into()], "");
        let weight = builder.vector("DIVIDE", &[loss.into(), extinction.into()], "");
        let weight = builder.vector("MULTIPLY", &[weight.into(), through.into()], "");
        let light = builder.vector("MULTIPLY_ADD", &[weight.into(), source.into(), light.into()], "Light After");
        let through = builder.vector("MULTIPLY", &[through.into(), lets.into()], "Through After");
        builder.link(light, (output, 0));
        builder.link(through, (output, 1));
        arrange(&mut group.tree);
        self.insert(group, None)
    }

    /// The three bands of the image at a point: `square` is that of its `radius`.
    pub(crate) fn light_inside(&mut self, builder: &mut Builder, air: &AirInside, square: SocketRef, radius: SocketRef, sun_height: SocketRef) -> [SocketRef; 3] {
        let place = builder.place_inside(air, square, radius, sun_height);
        std::array::from_fn(|band| {
            let address = builder.in_height_band(air, place, band, BANDS);
            self.air_image(builder, air.light, address, ["Rayleigh Light Inside", "Mie Light Inside", "Many Light Inside"][band])
        })
    }

    /// The light of the sun and that of the sky on flat ground at `position`, from the centre of the body in units of the mesh, in axes with
    /// the sun at +Z.
    pub(crate) fn light_at_height(&mut self, builder: &mut Builder, air: &AirInside, position: SocketRef) -> [SocketRef; 2] {
        let position = builder.scaled(position.into(), (1.0 / air.ground_radius).into(), "Position To Sun");
        let square = builder.measure("DOT_PRODUCT", &[position.into(), position.into()], "");
        let radius = builder.number("SQRT", &[square.into()], "Radius");
        let to_sun = builder.split("ShaderNodeSeparateXYZ", position)[2];
        let sun_height = builder.number("DIVIDE", &[to_sun.into(), radius.into()], "Sun Height");
        let place = builder.place_inside(air, square, radius, sun_height);
        let sun = builder.in_height_band(air, place, LightInside::Mie as usize, BANDS);
        let sky = builder.in_height_band(air, place, 0, 1);
        [(air.light, sun, "Sun Through Air"), (air.sky, sky, "Sky Light")].map(|(path, address, label)| self.air_image(builder, path, address, label))
    }
}

/// Where the images have a point of the air: the place along a line, and the way to the horizon, which says the line.
#[derive(Clone, Copy)]
struct PlaceInside {
    u: SocketRef,
    to_horizon: SocketRef,
}

impl Builder<'_> {
    /// `square` is that of the `radius`.
    fn place_inside(&mut self, air: &AirInside, square: SocketRef, radius: SocketRef, sun_height: SocketRef) -> PlaceInside {
        let layout = AirInsideLayout::new(air.top);
        // The square root of a number below 0 is 0 in Blender: a point under the ground of the air.
        let to_horizon = self.number("SUBTRACT", &[square.into(), 1.0.into()], "");
        let to_horizon = self.number("SQRT", &[to_horizon.into()], "Way To Horizon");
        let under = self.number("DIVIDE", &[to_horizon.into(), radius.into()], "");
        let over_horizon = self.number("ADD", &[sun_height.into(), under.into()], "Sun Over Horizon");
        let over_horizon = self.number("MULTIPLY", &[over_horizon.into(), (1.0 / layout.highest_sun()).into()], "");
        let u = self.sun_place(over_horizon);
        PlaceInside { u: self.texel_center(u.into(), SUN_HEIGHTS, SUN_HEIGHTS, "Sun U"), to_horizon }
    }

    /// The address of the place in a band, from the top, of an image with this number of `bands`.
    fn in_height_band(&mut self, air: &AirInside, PlaceInside { u, to_horizon }: PlaceInside, band: usize, bands: usize) -> SocketRef {
        let lines = (bands * HEIGHTS) as f64;
        let rate = (HEIGHTS - 1) as f64 / (lines * AirInsideLayout::new(air.top).horizon());
        let first = ((bands - 1 - band) * HEIGHTS) as f64 + 0.5;
        let v = self.number("MULTIPLY_ADD", &[to_horizon.into(), rate.into(), (first / lines).into()], "Height V");
        self.combine(u, v, "Light UV")
    }

    /// How much of the Mie light a way of this length has.
    fn mie_ramp(&mut self, way: SocketRef, [start, distance]: [f64; 2]) -> Operand {
        if distance == 0.0 {
            return 1.0.into();
        }
        let ramp = self.number("MULTIPLY_ADD", &[way.into(), (1.0 / distance).into(), (-start / distance).into()], "");
        let ramp = self.number("MAXIMUM", &[ramp.into(), 0.0.into()], "");
        self.number("MINIMUM", &[ramp.into(), 1.0.into()], "Mie Ramp").into()
    }

    fn absorbs(&mut self, height: SocketRef, layer: &AirLayer) -> SocketRef {
        let place = self.number("MULTIPLY_ADD", &[height.into(), (1.0 / layer.half_thickness).into(), (-layer.height / layer.half_thickness).into()], "");
        let place = self.number("ABSOLUTE", &[place.into()], "");
        let place = self.number("POWER", &[place.into(), 2.5.into()], "");
        let place = self.number("MULTIPLY", &[place.into(), (-6.0).into()], "");
        let density = self.number("EXPONENT", &[place.into()], "Absorption");
        self.scaled(layer.extinction.into(), density.into(), "")
    }
}

#[cfg(test)]
pub(crate) mod tests;
