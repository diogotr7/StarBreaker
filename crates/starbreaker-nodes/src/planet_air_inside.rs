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
//! from the camera: such a ray finds the light of the sky in the shell ([`crate::planet_sky_light`]). With clouds a diffuse ray has the air too, from
//! the place where it starts. A placed object gets them in its
//! own material ([`crate::object_air`]).
//!
//! The steps are short near the lowest point of the way, where the air is dense: the way from there grows with the square
//! of the step.
//!
//! On a body with clouds the three groups are there a second time, with the shadow of the clouds in the air ([`crate::planet_air_shadow`]).
//! On a body with low fog each step has that too ([`crate::planet_air_fog`]), and its length has a limit ([`crate::planet_air_steps`]). All directions are then in the axes of the body.

use starbreaker_blend::node_tree::{NodeGroup, SocketRef, SocketValue};
use starbreaker_blend::PtrAlloc;

use crate::builder::{group_node_name, Builder, Operand};
use crate::layout::arrange;
use crate::library::Library;
use crate::planet_air::{side_of, AirSeen};
use crate::planet_air_fog::{GroundFog, Scatters};
use crate::planet_air_fog_sky::LightOverFog;
use crate::planet_air_shadow::{picked_sockets, Shade, SunlitStep, PICKED, PICK_INPUTS, START_AFTER};
use crate::planet_air_steps::{limits, LimitedStep, LIMITED_INPUTS};
use crate::planet_clouds_volume::SPREAD;
use crate::planet_sun_glow::SunGlow;

/// Chosen, not game data. With 12 steps the light is within about 1 % of the sum with 4000 steps, also from the ground up through all the
/// air, and with 8 it is within 2.5 %.
pub(crate) const STEPS: usize = 12;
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
    pub fog: Option<GroundFog<'a>>,
    /// How soft the edge of the day is on a surface, as a sine: see [`Builder::sun_over_edge`]. 0 is a hard edge.
    pub sun_disc: f64,
    /// Around the disc of the sun. Only the sky has it.
    pub glow: Option<SunGlow>,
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

/// The inputs of the group of one step, in the order of its sockets. With low fog the first are [`LIMITED_INPUTS`].
const STEP_INPUTS: [&str; 14] = [
    "From", "To", "Start", "Rate", "Lowest", "Radius Squared", "Along", "Sun Height", "To Sun", "Rayleigh Phase", "Mie Phase", "Mie Ramp", "Light", "Through",
];
/// The first of them that is a vector.
const LIGHT_BEFORE: usize = 12;
/// The inputs after them that only the low fog needs. The first three are vectors: the line of sight, and [`Builder::loss_sun`].
const FOG_INPUTS: [&str; 4] = ["Camera", "Sight", "Loss Sun", "Fog Phase"];

/// The inputs of the group of one step, before those of [`PICK_INPUTS`].
fn step_inputs(air: &AirInside) -> Vec<(&'static str, SocketValue)> {
    let socket = |name, is_vector| (name, if is_vector { SocketValue::Vector([0.0; 3]) } else { SocketValue::Float(0.0) });
    let edges = if air.fog.is_some() { &LIMITED_INPUTS[..] } else { &STEP_INPUTS[..LIMITED_INPUTS.len()] };
    let own = edges.iter().copied().chain(STEP_INPUTS.into_iter().skip(edges.len())).enumerate().map(|(index, name)| socket(name, index >= LIGHT_BEFORE));
    let of_fog = FOG_INPUTS.into_iter().enumerate().map(|(index, name)| socket(name, index < 3)).filter(|_| air.fog.is_some());
    own.chain(of_fog).collect()
}

impl Library {
    /// The air between the camera and the point `position`, from the centre of the body in units of the mesh. `sight` is
    /// the direction from the camera and `to_sun` that to the sun, in the same axes: with a `shade` those of the clouds.
    pub(crate) fn air_in_front(
        &mut self, builder: &mut Builder, air: &AirInside, position: SocketRef, sight: SocketRef, to_sun: Operand, shade: Option<&Shade>,
    ) -> AirSeen {
        let group = self.air_group(builder.ptrs, air, shade);
        let label = if shade.is_some() { "Air In Front With Shadow" } else { "Air In Front" };
        let node = self.group_with(builder, group, label, [position.into(), sight.into(), to_sun].into_iter().chain(Shade::operands(shade)));
        AirSeen { light: (node, 0), through: (node, 1) }
    }

    /// The same for a way that is known: from `camera` in the direction `sight`, with the length `way`, all in ground radii.
    pub(crate) fn air_on_way(
        &mut self, builder: &mut Builder, air: &AirInside, [camera, sight]: [SocketRef; 2], to_sun: Operand, way: SocketRef, shade: Option<&Shade>,
    ) -> AirSeen {
        let group = self.way_group(builder.ptrs, air, shade);
        let node = self.group_with(builder, group, "Air On Way", [camera.into(), sight.into(), to_sun, way.into()].into_iter().chain(Shade::operands(shade)));
        AirSeen { light: (node, 0), through: (node, 1) }
    }

    /// The group of the way from the camera. A file has one body, so one name is enough, and one more for the air with the shadow of the clouds.
    fn air_group(&mut self, ptrs: &mut PtrAlloc, air: &AirInside, shade: Option<&Shade>) -> usize {
        let name = if shade.is_some() { "SB Air In Front With Shadow" } else { "SB Air In Front" };
        if let Some(group) = self.group(name) {
            return group;
        }
        const OWN: [&str; 3] = ["Position", "Sight", "To Sun"];
        let vector = SocketValue::Vector([0.0; 3]);
        let mut group = NodeGroup::new(ptrs, name, &Shade::inputs_of(shade, &OWN, &OWN), &[("Light", vector), ("Through", vector)]);
        let input = group.input_node(ptrs, [0.0; 2]);
        let output = group.output_node(ptrs, [0.0; 2]);
        let mut builder = Builder { ptrs, tree: &mut group.tree };
        let [position, sight, to_sun] = [0, 1, 2].map(|index| (input, index));
        let shade = shade.map(|shade| shade.in_group(input, OWN.len()));

        let node = builder.add("ShaderNodeCameraData");
        let distance = builder.output(node, "View Distance");
        let distance = builder.number("MULTIPLY", &[distance.into(), (1.0 / air.ground_radius).into()], "Way To Point");
        let position = builder.scaled(position.into(), (1.0 / air.ground_radius).into(), "Position");
        let (distance, bounces) = match &shade {
            Some(shade) => {
                let bounces = builder.sees_all_around(shade.is_on);
                // The camera is not where such a ray starts.
                let node = builder.add("ShaderNodeLightPath");
                let length = builder.output(node, "Ray Length");
                let length = builder.number("MULTIPLY", &[length.into(), (1.0 / air.ground_radius).into()], "");
                (builder.between(distance, length, bounces, "Way To Point Or Of Ray"), Some(bounces))
            }
            None => (distance, None),
        };
        let back = builder.scaled(sight.into(), distance.into(), "");
        let camera = builder.vector("SUBTRACT", &[position.into(), back.into()], "Camera");
        let radius_squared = builder.measure("DOT_PRODUCT", &[camera.into(), camera.into()], "Radius Squared");
        let is_inside = builder.number("GREATER_THAN", &[(air.top * air.top).into(), radius_squared.into()], "Camera In Air");
        let node = builder.add("ShaderNodeLightPath");
        let is_camera_ray = builder.output(node, "Is Camera Ray");
        let sees = match bounces {
            Some(bounces) => builder.number("MAXIMUM", &[is_camera_ray.into(), bounces.into()], "Sees Air"),
            None => is_camera_ray,
        };
        let shows = builder.number("MULTIPLY", &[is_inside.into(), sees.into()], "");
        // A way with no length has no light and lets all through.
        let way = builder.number("MULTIPLY", &[distance.into(), shows.into()], "Way");
        let seen = self.air_on_way(&mut builder, air, [camera, sight], to_sun.into(), way, shade.as_ref());
        builder.link(seen.light, (output, 0));
        builder.link(seen.through, (output, 1));
        arrange(&mut group.tree);
        self.insert(group, None)
    }

    fn way_group(&mut self, ptrs: &mut PtrAlloc, air: &AirInside, shade: Option<&Shade>) -> usize {
        let name = if shade.is_some() { "SB Air On Way With Shadow" } else { "SB Air On Way" };
        if let Some(group) = self.group(name) {
            return group;
        }
        let step = self.step_group(ptrs, air, shade.is_some());
        const OWN: [&str; 4] = ["Camera", "Sight", "To Sun", "Way"];
        let vector = SocketValue::Vector([0.0; 3]);
        let mut group = NodeGroup::new(ptrs, name, &Shade::inputs_of(shade, &OWN, &OWN[..3]), &[("Light", vector), ("Through", vector)]);
        let input = group.input_node(ptrs, [0.0; 2]);
        let output = group.output_node(ptrs, [0.0; 2]);
        let mut builder = Builder { ptrs, tree: &mut group.tree };
        let [camera, sight, sun, way] = [0, 1, 2, 3].map(|index| (input, index));
        let shade = shade.map(|shade| shade.in_group(input, OWN.len()));

        let radius_squared = builder.measure("DOT_PRODUCT", &[camera.into(), camera.into()], "Radius Squared");
        let along = builder.measure("DOT_PRODUCT", &[camera.into(), sight.into()], "Along");
        let sun_height = builder.measure("DOT_PRODUCT", &[camera.into(), sun.into()], "Sun Height");
        let to_sun = builder.measure("DOT_PRODUCT", &[sight.into(), sun.into()], "Sight To Sun");
        let [rayleigh_phase, mie_phase] = builder.phases(to_sun, air.mie_g);
        let ramp = builder.mie_ramp(way, air.mie_ramp);
        let mie_phase = builder.number("MULTIPLY", &[mie_phase.into(), ramp], "Mie Phase");
        let of_fog: Vec<Operand> = air.fog.map_or_else(Vec::new, |fog| {
            let [_, phase] = builder.phases(to_sun, fog.mie_g);
            let phase = builder.number("MULTIPLY", &[phase.into(), ramp], "Fog Phase");
            vec![camera.into(), sight.into(), builder.loss_sun(&fog, sun), phase.into()]
        });

        let lowest = builder.number("MULTIPLY", &[along.into(), (-1.0).into()], "");
        let lowest = builder.number("MAXIMUM", &[lowest.into(), 0.0.into()], "");
        let lowest = builder.number("MINIMUM", &[lowest.into(), way.into()], "Way To Lowest");
        let rest = builder.number("SUBTRACT", &[way.into(), lowest.into()], "");
        let [before, after] = [lowest, rest].map(|part| builder.number("SQRT", &[part.into()], ""));
        let (mut start, rate): (Operand, _) = match air.fog {
            Some(_) => (0.0.into(), after),
            None => (builder.number("MULTIPLY", &[before.into(), (-1.0).into()], "Start").into(), builder.number("ADD", &[before.into(), after.into()], "Rate")),
        };

        let seed = shade.map(|_| builder.scaled(sight.into(), SPREAD.into(), "Noise Seed"));
        let mut seen = [Operand::from([0.0; 3]), Operand::from([1.0; 3])];
        let mut picked: [Operand; PICKED.len()] = picked_sockets(&PICKED).into_iter().map(|(_, start)| match start {
            SocketValue::Vector(_) => [0.0; 3].into(),
            _ => 0.0.into(),
        }).collect::<Vec<_>>().try_into().expect("one for each");
        let start_after = 2 + if shade.is_some() { PICKED.len() } else { 0 };
        for index in 0..STEPS {
            let node = builder.tree.group_node(builder.ptrs, group_node_name(), &self.groups[step], [0.0; 2]);
            builder.tree.node_mut(node).label = format!("Step {}", index + 1);
            let edges = if air.fog.is_some() { limits(index) } else { [index, index + 1].map(|edge| edge as f64 / STEPS as f64) };
            let [from, to] = edges.map(Operand::from);
            let [light, through] = seen;
            let values: [Operand; STEP_INPUTS.len()] = [
                from, to, start, rate.into(), lowest.into(), radius_squared.into(), along.into(), sun_height.into(), to_sun.into(), rayleigh_phase.into(),
                mie_phase.into(), ramp, light, through,
            ];
            values.into_iter().chain(of_fog.iter().copied()).enumerate().for_each(|(input, value)| builder.connect(value, (node, input)));
            seen = [(node, 0).into(), (node, 1).into()];
            if let Some(seed) = seed {
                let more = [seed.into(), (index as f64).into()].into_iter().chain(picked);
                more.enumerate().for_each(|(input, value)| builder.connect(value, (node, STEP_INPUTS.len() + of_fog.len() + input)));
                picked = std::array::from_fn(|output| (node, 2 + output).into());
            }
            if shade.is_some() || air.fog.is_some() {
                start = (node, start_after).into();
            }
        }
        if let Some(shade) = &shade {
            let change = self.light_lost_in_shade(&mut builder, air, shade, [camera, sight, sun], picked);
            seen[0] = builder.vector("ADD", &[seen[0], change.into()], "Light With Shadow").into();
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
    /// With `picks` it also keeps what the shadow of the clouds needs.
    fn step_group(&mut self, ptrs: &mut PtrAlloc, air: &AirInside, picks: bool) -> usize {
        let (vector, float) = (SocketValue::Vector([0.0; 3]), SocketValue::Float(0.0));
        let mut inputs = step_inputs(air);
        let first_pick = inputs.len();
        let mut outputs = vec![("Light", vector), ("Through", vector)];
        if picks {
            inputs.extend([&PICK_INPUTS[..], &PICKED].into_iter().flat_map(picked_sockets));
            outputs.extend(picked_sockets(&PICKED));
        }
        let start_after = outputs.len();
        if picks || air.fog.is_some() {
            outputs.push((START_AFTER, float));
        }
        let mut group = NodeGroup::new(ptrs, if picks { "SB Air Step With Shadow" } else { "SB Air Step" }, &inputs, &outputs);
        let input = group.input_node(ptrs, [0.0; 2]);
        let output = group.output_node(ptrs, [0.0; 2]);
        let mut builder = Builder { ptrs, tree: &mut group.tree };
        let [from, to, start, rate, lowest, radius_squared, along, sun_height, to_sun, rayleigh_phase, mie_phase, ramp, light, through] =
            std::array::from_fn(|index| (input, index));

        let fog_inputs = |index: usize| (input, STEP_INPUTS.len() + index);
        let [from, to] = match &air.fog {
            Some(fog) => {
                let own = [from, to, start, rate, lowest];
                let step = LimitedStep { own, radius_squared, along, camera: fog_inputs(0), sight: fog_inputs(1), loss_sun: fog_inputs(2) };
                [start, self.end_of_step(&mut builder, air, fog, &step)]
            }
            None => [from, to].map(|edge| {
                let side = builder.number("MULTIPLY_ADD", &[edge.into(), rate.into(), start.into()], "");
                let size = builder.number("ABSOLUTE", &[side.into()], "");
                builder.number("MULTIPLY_ADD", &[side.into(), size.into(), lowest.into()], "Edge")
            }),
        };
        let length = builder.number("SUBTRACT", &[to.into(), from.into()], "Length");
        let sum = builder.number("ADD", &[from.into(), to.into()], "");
        let way = builder.number("MULTIPLY", &[sum.into(), 0.5.into()], "Way To Middle");

        let [square, radius, height] = builder.height_on_way(way, radius_squared, along);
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
        let own = [(rayleigh[0], rayleigh_phase.into(), 1.0.into()), (mie[0], mie_phase.into(), ramp.into())].map(|(scatter, phase, even)| Scatters { scatter, phase, even });
        let in_fog = air.fog.map(|fog| {
            let [camera, sight, loss_sun, phase] = std::array::from_fn(fog_inputs);
            let place = builder.scaled(sight.into(), way.into(), "");
            let place = builder.vector("ADD", &[camera.into(), place.into()], "Place");
            let here = self.fog_at(&mut builder, &fog, place, height, loss_sun.into());
            let mut all = own.to_vec();
            for ((part, density), (phase, even)) in fog.parts().into_iter().zip(here.density).zip([(own[0].phase, own[0].even), (phase.into(), ramp.into())]) {
                let Some(part) = part else { continue };
                let [scatter, more] = [part.scatter, part.extinction].map(|coefficient| builder.scaled(coefficient.into(), density.into(), ""));
                extinction = builder.vector("ADD", &[extinction.into(), more.into()], "Extinction With Fog");
                all.push(Scatters { scatter, phase, even });
            }
            builder.light_in_fog(&fog, &here, &all, [rayleigh_light, mie_light, many], sun_height)
        });
        let source = match &in_fog {
            Some(fog) => fog.source,
            None => {
                let from_rayleigh = builder.scaled(rayleigh_light.into(), rayleigh_phase.into(), "");
                let from_rayleigh = builder.vector("ADD", &[from_rayleigh.into(), many.into()], "");
                let from_mie = builder.scaled(mie_light.into(), mie_phase.into(), "");
                let many = builder.scaled(many.into(), ramp.into(), "");
                let from_mie = builder.vector("ADD", &[from_mie.into(), many.into()], "");
                let from_mie = builder.vector("MULTIPLY", &[from_mie.into(), mie[0].into()], "");
                builder.vector("MULTIPLY_ADD", &[from_rayleigh.into(), rayleigh[0].into(), from_mie.into()], "Scattered Light")
            }
        };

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
        let mut all_picked = None;
        if picks {
            // The light of the night is not that of the sun, so this is the band of the Mie part for both.
            let sun = builder.vector("MULTIPLY", &[weight.into(), mie_light.into()], "");
            let scattered = in_fog.map_or_else(|| builder.scattered(&own), |fog| fog.scattered);
            let [direct, even] = scattered.map(|scatter| builder.vector("MULTIPLY", &[scatter.into(), sun.into()], ""));
            let [seed, step] = std::array::from_fn(|index| (input, first_pick + index));
            let before = std::array::from_fn(|index| (input, first_pick + PICK_INPUTS.len() + index));
            let picked = builder.pick_step([seed, step], before, &SunlitStep { start: from, length, direct, even });
            picked.into_iter().enumerate().for_each(|(index, value)| builder.link(value, (output, 2 + index)));
            all_picked = Some(picked);
        }
        if picks || air.fog.is_some() {
            let next = builder.start_after([light, through], all_picked, if air.fog.is_some() { to } else { start });
            builder.link(next, (output, start_after));
        }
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
    /// the sun at +Z. `shell` is the address of their object, or 0 in its own material.
    pub(crate) fn light_at_height(&mut self, builder: &mut Builder, air: &AirInside, position: SocketRef, shell: u64) -> [SocketRef; 2] {
        let position = builder.scaled(position.into(), (1.0 / air.ground_radius).into(), "Position To Sun");
        let square = builder.measure("DOT_PRODUCT", &[position.into(), position.into()], "");
        let radius = builder.number("SQRT", &[square.into()], "Radius");
        let to_sun = builder.split("ShaderNodeSeparateXYZ", position)[2];
        let sun_height = builder.number("DIVIDE", &[to_sun.into(), radius.into()], "Sun Height");
        let place = builder.place_inside(air, square, radius, sun_height);
        let sun = builder.in_height_band(air, place, LightInside::Mie as usize, BANDS);
        let sky = builder.in_height_band(air, place, 0, 1);
        let [sun, sky] = [(air.light, sun, "Sun Through Air"), (air.sky, sky, "Sky Light")].map(|(path, address, label)| self.air_image(builder, path, address, label));
        let sun = match air.sun_disc {
            0.0 => sun,
            disc => {
                let part = builder.sun_over_edge(place.over_horizon, radius, disc);
                builder.scaled(sun.into(), part.into(), "Sun With Soft Edge")
            }
        };
        let Some(fog) = air.fog else { return [sun, sky] };
        let height = builder.number("SUBTRACT", &[radius.into(), 1.0.into()], "");
        let height = builder.number("MAXIMUM", &[height.into(), 0.0.into()], "Height");
        self.light_under_fog(builder, &fog, [position, height], LightOverFog { sun, sky, sun_height }, shell)
    }
}

/// Where the images have a point of the air: the place along a line, and the way to the horizon, which says the line.
#[derive(Clone, Copy)]
struct PlaceInside {
    u: SocketRef,
    to_horizon: SocketRef,
    /// The cosine between up and the sun, less that of the horizon.
    over_horizon: SocketRef,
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
        let part = self.number("MULTIPLY", &[over_horizon.into(), (1.0 / layout.highest_sun()).into()], "");
        let u = self.sun_place(part);
        PlaceInside { u: self.texel_center(u.into(), SUN_HEIGHTS, SUN_HEIGHTS, "Sun U"), to_horizon, over_horizon }
    }

    /// The part of the sun that lights a surface, `ComputeSunDiscFraction` of the game (WOR-5082): as if the sun were a disc with the angular radius `disc`
    /// that the horizon covers. The air and the clouds get the whole sun. `over_horizon` is that of [`PlaceInside`], and `radius` is in ground radii.
    fn sun_over_edge(&mut self, over_horizon: SocketRef, radius: SocketRef, disc: f64) -> SocketRef {
        let place = self.number("MULTIPLY", &[over_horizon.into(), radius.into()], "");
        let place = self.clamped("MULTIPLY_ADD", &[place.into(), (0.5 / disc).into(), 0.5.into()], "");
        let square = self.number("MULTIPLY", &[place.into(), place.into()], "");
        let rest = self.number("MULTIPLY_ADD", &[place.into(), (-2.0).into(), 3.0.into()], "");
        self.number("MULTIPLY", &[square.into(), rest.into()], "Sun Over Edge")
    }

    /// The address of the place in a band, from the top, of an image with this number of `bands`.
    fn in_height_band(&mut self, air: &AirInside, PlaceInside { u, to_horizon, .. }: PlaceInside, band: usize, bands: usize) -> SocketRef {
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

    /// The square of the radius, the radius and the height over the ground at this length of the way.
    pub(crate) fn height_on_way(&mut self, way: SocketRef, radius_squared: SocketRef, along: SocketRef) -> [SocketRef; 3] {
        let square = self.number("MULTIPLY_ADD", &[along.into(), 2.0.into(), way.into()], "");
        let square = self.number("MULTIPLY_ADD", &[square.into(), way.into(), radius_squared.into()], "");
        let radius = self.number("SQRT", &[square.into()], "Radius");
        let height = self.number("SUBTRACT", &[radius.into(), 1.0.into()], "");
        // As in the game, the air is not denser than at its ground.
        [square, radius, self.number("MAXIMUM", &[height.into(), 0.0.into()], "Height")]
    }

    fn absorbs(&mut self, height: SocketRef, layer: &AirLayer) -> SocketRef {
        let density = self.absorption(height, layer);
        self.scaled(layer.extinction.into(), density.into(), "")
    }

    /// The density of the layer at this height.
    pub(crate) fn absorption(&mut self, height: SocketRef, layer: &AirLayer) -> SocketRef {
        let place = self.number("MULTIPLY_ADD", &[height.into(), (1.0 / layer.half_thickness).into(), (-layer.height / layer.half_thickness).into()], "");
        let place = self.number("ABSOLUTE", &[place.into()], "");
        let place = self.number("POWER", &[place.into(), 2.5.into()], "");
        let place = self.number("MULTIPLY", &[place.into(), (-6.0).into()], "");
        self.number("EXPONENT", &[place.into()], "Absorption")
    }
}

#[cfg(test)]
pub(crate) mod tests;
