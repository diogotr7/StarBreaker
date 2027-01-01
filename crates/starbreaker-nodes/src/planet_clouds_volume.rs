//! The clouds of a planet as the volume that they are, for the camera: [`Library::cloud_volume_tree`].
//!
//! Three shells have this material, and each sees one piece of the line of sight ([`CloudSide`]). The nodes go through the
//! layer in [`STEPS`] steps and keep what comes through. The sum of the light would need the way to the sun at each step. In place of
//! that they pick [`LIT_POINTS`] of the steps at random, each as often as it adds to the picture, and light only those. So
//! the material needs no finished sums, and each time of the clouds and each place of the sun works (WOR-4976). The light is the rule
//! of [`crate::planet_clouds`], and that of the air in front of the clouds comes from [`crate::planet_air_inside`].
//!
//! The edges of all steps move by one random part of a step for each render sample. Without that they show as stripes from
//! inside the layer.
//!
//! [`crate::planet_clouds_density`] has the density. Lengths are kilometres of the game.
//!
//! Only Cycles draws this, and only for rays from the camera: the object must be hidden from all others. The flat layer stays for
//! these, and for EEVEE. The property [`CloudControls::volume`] of the clouds turns the volume off.

use std::f64::consts::TAU;

use starbreaker_blend::node_tree::{DriverVariable, NodeGroup, NodeTree, SocketRef, SocketValue};
use starbreaker_blend::PtrAlloc;

use crate::builder::{Builder, Operand, Setting};
use crate::emit::pixel_angle;
use crate::layout::arrange;
use crate::library::Library;
use crate::planet::LINEAR;
use crate::planet_air::AirSeen;
use crate::planet_air_inside::AirInside;
use crate::planet_air_shadow::Shade;
use crate::planet_clouds::{extinction_to_sun, CloudPhases};
use crate::planet_clouds_density::{group_inputs, CloudDensity, CloudView, VIEW_INPUTS};
use crate::surface::TextureFile;

/// The steps along the line of sight. Chosen, not game data (WOR-4976).
const STEPS: usize = 32;
/// Cycles has room for 255 numbers of the nodes. If there are more, it draws the material as nothing, and only the log says so. A step that
/// waits for the one before it takes no more room with more steps: the peak is 80 with four octaves of light (WOR-4999, `--log cycles --log-level trace`). The
/// limit stays as the guard for the time of a render.
const MOST_STEPS: usize = 32;
const _: () = assert!(STEPS <= MOST_STEPS);
/// The steps that get the light of the sun. Chosen, not game data (WOR-4976). The colour of a white noise has one free number for
/// each: its first one is the place in the step.
const LIT_POINTS: usize = 2;
/// The steps get longer with the distance from the camera, as in the game: in proportion to it, and to this part of the thickness of the
/// layer on top. Chosen, not game data (WOR-4976).
const NEAR: f64 = 0.2;
/// `DensityThreshold`: the game skips a thinner cloud.
const THINNEST: f64 = 1e-4;
/// Makes another white noise of the same direction.
const FIRST_NOISE: f64 = 0.37;
/// The direction changes little from one sample to the next, so the noise gets this multiple of it.
pub(crate) const SPREAD: f64 = 7919.0;
/// A length between two pixels, for the camera that gives none: the noise is sharp then.
const SMALLEST_PIXEL: f64 = 1e-6;

/// The absorption that thin cloud has on top. The names are those of `EdgeAlbedoControl`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CloudEdgeRule {
    pub amplitude: f64,
    pub density_ramp: f64,
    pub density_falloff: f64,
    pub depth_falloff: f64,
    pub occlusion: f64,
}

/// The custom properties of the object of the clouds that the materials read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CloudControls<'a> {
    /// The address of that object.
    pub object: u64,
    /// The name of the property that is 1 if the camera sees the volume, and 0 if it sees the flat layer.
    pub volume: &'a str,
    /// The name of the time in seconds, and the turns of the clouds in a second. `None` for clouds that do not move.
    pub time: Option<(&'a str, f64)>,
}

/// The clouds as a volume. Scatter and extinction are per kilometre.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CloudVolume<'a> {
    pub density: CloudDensity<'a>,
    /// The air around them. It gives the light on them too.
    pub air: AirInside<'a>,
    /// Colours of the clouds by longitude and latitude at the time 0.
    pub tint: Option<&'a str>,
    pub scatter: [f64; 3],
    pub extinction: [f64; 3],
    pub edge: CloudEdgeRule,
    /// The cloud around a point dims the forward part over this length.
    pub local_length: f64,
    /// `forward_through` is not read: each lit point has its own.
    pub phases: CloudPhases,
    pub light_tint: [f64; 3],
    pub sun_color: [f64; 3],
    /// The light of the sun lamp.
    pub sun: [f64; 3],
    pub sun_shell: u64,
    /// As in [`crate::CloudShell`].
    pub sun_axes: [u64; 3],
    pub controls: CloudControls<'a>,
}

/// What a shell shows: the piece of the line of sight from the camera to the layer behind it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloudSide {
    /// The outer side of a shell under the layer, for a camera in the air: all in front of it. [`CloudVolume::floor`] is the sphere inside that
    /// shell which decides if a line meets it.
    Floor,
    /// The inner side of a shell over the layer, for a camera in the air: all in front of it that [`Self::Floor`] does not show.
    Ceiling,
    /// The outer side of a shell around the air, for a camera outside it.
    Space,
}

impl CloudSide {
    pub const ALL: [Self; 3] = [Self::Floor, Self::Ceiling, Self::Space];
}

/// A line of sight in the axes of the clouds.
#[derive(Debug, Clone, Copy)]
struct CloudSight {
    camera: SocketRef,
    sight: SocketRef,
    /// The distance of the camera from the centre.
    radius: SocketRef,
    /// The cosine between the two, times the radius.
    along: SocketRef,
}

/// Where a line comes into a sphere and where it goes out, from the camera, and if it meets the sphere.
#[derive(Debug, Clone, Copy)]
struct Crossings {
    enter: SocketRef,
    leave: SocketRef,
    hits: SocketRef,
}

/// What the steps keep: [`STATE`] in the order of the sockets.
const STATE: [&str; 8] = ["Edge", "Through", "Weight", "Weighted Way", "Way 1", "Share 1", "Way 2", "Share 2"];
const STATE_VECTORS: [&str; 3] = ["Through", "Share 1", "Share 2"];
/// The inputs of a step before its state.
const STEP_INPUTS: [&str; 9] = ["Camera", "Sight", "Noise Seed", "Step", "Edge Shift", "Start", "Growth", "Pixel Angle", "Pixel Length"];
const LIT_INPUTS: [&str; 8] = ["Camera", "Sight", "To Sun", "Way", "Share", "Jitter", "Pixel Angle", "Pixel Length"];

impl CloudVolume<'_> {
    /// The radius of the sphere in the shell of [`CloudSide::Floor`], whose mesh has its corners at the bottom of the layer.
    fn floor(&self) -> f64 {
        self.density.layer[0] / crate::view::radius_around(1.0)
    }

    fn near(&self) -> f64 {
        NEAR * self.density.thickness()
    }
}

impl Library {
    /// The material of one of the three shells, which are children of the object [`CloudControls::object`] with no turn of their own.
    pub fn cloud_volume_tree(&mut self, ptrs: &mut PtrAlloc, clouds: &CloudVolume, side: CloudSide) -> NodeTree {
        let mut tree = NodeTree::default();
        let mut builder = Builder { ptrs: &mut *ptrs, tree: &mut tree };
        let density = &clouds.density;
        let [bottom, top] = density.layer;
        let sun = builder.way_to_sun(clouds.sun_shell, clouds.sun_axes);
        let line = builder.cloud_sight(density.ground / clouds.air.ground_radius);

        // The piece of the line, and if this shell has it.
        let air_top = clouds.air.top * density.ground;
        let [over, under, floor] = [top, bottom, clouds.floor()].map(|radius| builder.crossings(&line, radius));
        let meets_floor = builder.number("GREATER_THAN", &[floor.enter.into(), 0.0.into()], "");
        let meets_floor = builder.number("MULTIPLY", &[meets_floor.into(), floor.hits.into()], "Meets Floor");
        let is_under = builder.number("LESS_THAN", &[line.radius.into(), bottom.into()], "Camera Under Clouds");
        let in_air = builder.number("LESS_THAN", &[line.radius.into(), air_top.into()], "Camera In Air");
        let geometry = builder.add("ShaderNodeNewGeometry");
        let is_back = builder.output(geometry, "Backfacing");
        let is_front = builder.number("SUBTRACT", &[1.0.into(), is_back.into()], "");
        let first = builder.number("MAXIMUM", &[over.enter.into(), 0.0.into()], "");
        // From under the layer, or past the far side of the floor, the clouds start where the line comes out of the sphere under them.
        let beyond = builder.number("MAXIMUM", &[under.leave.into(), 0.0.into()], "");
        let (from, to, shows) = match side {
            CloudSide::Floor => {
                let shows = builder.number("MULTIPLY", &[is_front.into(), in_air.into()], "");
                (first, under.enter, builder.number("MULTIPLY", &[shows.into(), meets_floor.into()], "Shows Clouds"))
            }
            CloudSide::Ceiling => {
                let skips = builder.number("MAXIMUM", &[is_under.into(), meets_floor.into()], "");
                let skips = builder.number("MULTIPLY", &[skips.into(), under.hits.into()], "Starts Behind Floor");
                (builder.between(first, beyond, skips, ""), over.leave, builder.number("MULTIPLY", &[is_back.into(), in_air.into()], "Shows Clouds"))
            }
            CloudSide::Space => {
                let outside = builder.number("SUBTRACT", &[1.0.into(), in_air.into()], "");
                let shows = builder.number("MULTIPLY", &[is_front.into(), outside.into()], "");
                (first, builder.between(over.leave, under.enter, meets_floor, ""), builder.number("MULTIPLY", &[shows.into(), over.hits.into()], "Shows Clouds"))
            }
        };
        let to = builder.number("MAXIMUM", &[to.into(), from.into()], "End Of Clouds");
        let is_on = builder.control(&clouds.controls, clouds.controls.volume, None, "Clouds As Volume");
        let shows = builder.number("MULTIPLY", &[shows.into(), is_on.into()], "Shows Volume");

        let seen = self.clouds_on_way(&mut builder, clouds, &line, sun, [from, to], (side == CloudSide::Space).then_some(air_top));
        let lit = builder.shows_air(&seen);
        let clear = (builder.clear(""), 0);
        let volume = builder.mix_shader(shows, clear, lit, "Clouds Or Nothing");
        self.cycles_output(&mut builder, volume);
        let nothing = (builder.clear(""), 0);
        self.surface_output(ptrs, &mut tree, nothing, false, false);
        arrange(&mut tree);
        self.mark_used(&tree);
        tree
    }

    /// The clouds and the air in front of them from the first to the second of two places on the line. The air starts at the
    /// camera, or where the line comes into the sphere `air_top`.
    fn clouds_on_way(
        &mut self, builder: &mut Builder, clouds: &CloudVolume, line: &CloudSight, sun: SocketRef, [from, to]: [SocketRef; 2], air_top: Option<f64>,
    ) -> AirSeen {
        let seed = builder.scaled(line.sight.into(), SPREAD.into(), "Noise Seed");
        let [_, random] = builder.cloud_random(seed, FIRST_NOISE.into());
        let [edge_shift, random_level, jitter] = builder.split("ShaderNodeSeparateColor", random);
        let turn = clouds.controls.time.map(|(time, rate)| builder.control(&clouds.controls, time, Some(rate), "Turn Of Clouds"));
        let view = builder.cloud_view(&clouds.density, turn, random_level);
        // The scene is square in its pixels, so one axis is enough.
        let [angle, length] = pixel_angle(builder, 0);
        let length = builder.number("MULTIPLY", &[length.into(), (clouds.density.ground / clouds.air.ground_radius).into()], "Pixel Length");

        let start = builder.number("ADD", &[from.into(), clouds.near().into()], "Start");
        let end = builder.number("ADD", &[to.into(), clouds.near().into()], "");
        let growth = builder.number("DIVIDE", &[end.into(), start.into()], "Growth");
        let step = self.step_of_clouds(builder, clouds);
        let mut state: [Operand; STATE.len()] = std::array::from_fn(|index| if STATE_VECTORS.contains(&STATE[index]) { [0.0; 3].into() } else { 0.0.into() });
        (state[0], state[1]) = (from.into(), [1.0; 3].into());
        for index in 0..STEPS {
            let own: [Operand; STEP_INPUTS.len()] = [
                line.camera.into(), line.sight.into(), seed.into(), (index as f64).into(), edge_shift.into(), start.into(), growth.into(), angle.into(), length.into(),
            ];
            let node = self.group_with(builder, step, &format!("Step {}", index + 1), own.into_iter().chain(view.operands()).chain(state));
            state = std::array::from_fn(|index| (node, index).into());
        }
        let [_, through, weight, weighted_way, first_way, first_share, second_way, second_share] = state;

        let lit = self.lit_point(builder, clouds);
        let points = [(first_way, first_share), (second_way, second_share)].into_iter().enumerate().map(|(index, (way, share))| {
            // The same random number for both points, in another part of the step.
            let jitter = builder.number("ADD", &[jitter.into(), (index as f64 / LIT_POINTS as f64).into()], "");
            let jitter = builder.number("FRACT", &[jitter.into()], "");
            let own: [Operand; LIT_INPUTS.len()] = [line.camera.into(), line.sight.into(), sun.into(), way, share, jitter.into(), angle.into(), length.into()];
            let node = self.group_with(builder, lit, &format!("Lit Point {}", index + 1), own.into_iter().chain(view.operands()));
            [0, 1, 2, 3].map(|output| (node, output))
        });
        let points: Vec<[SocketRef; 4]> = points.collect();

        let way = builder.number("DIVIDE", &[weighted_way, weight], "Way To Clouds");
        let place = builder.scaled(line.sight.into(), way.into(), "");
        let place = builder.vector("ADD", &[line.camera.into(), place.into()], "Middle Of Clouds");
        let [sunlight, even] = self.light_on_clouds(builder, clouds, place, sun);
        let to_sun = builder.measure("DOT_PRODUCT", &[line.sight.into(), sun.into()], "Sight To Sun");
        let direct = builder.octaves(&clouds.phases, to_sun, &mut |builder, attenuation| builder.sun_at_points(&clouds.phases, attenuation, &points, sunlight));
        let direct = builder.vector("MULTIPLY", &[direct, clouds.sun_color.into()], "Sunlight In Clouds");
        let mut open = Operand::from([0.0; 3]);
        for [_, share, _, occlusion] in &points {
            let part = builder.scaled((*share).into(), (*occlusion).into(), "");
            open = builder.vector("ADD", &[open, part.into()], "").into();
        }
        let light = builder.vector("MULTIPLY_ADD", &[open, even.into(), direct.into()], "");
        // Each point stands for the same part of the weight.
        let part = builder.number("MULTIPLY", &[weight, (1.0 / LIT_POINTS as f64).into()], "");
        let light = builder.scaled(light.into(), part.into(), "");
        let factor: [f64; 3] = std::array::from_fn(|channel| clouds.sun[channel] * clouds.light_tint[channel]);
        let mut light = builder.vector("MULTIPLY", &[light.into(), factor.into()], "Cloud Light");
        if let Some(tint) = clouds.tint {
            let up = builder.vector("NORMALIZE", &[place.into()], "");
            let mut uv = builder.map_uv_of(up);
            if let Some(turn) = turn {
                uv = builder.moved_map(uv, turn);
            }
            let tint = self.planet_image(builder, &TextureFile { path: tint.to_string(), color_space: LINEAR }, uv, "Cloud Tint", "REPEAT");
            light = builder.vector("MULTIPLY", &[light.into(), tint.into()], "Tinted Cloud Light");
        }

        let scale = 1.0 / clouds.density.ground;
        let enters: Operand = match air_top {
            Some(radius) => {
                let enters = builder.crossings(line, radius).enter;
                builder.number("MAXIMUM", &[enters.into(), 0.0.into()], "Way To Air").into()
            }
            None => Operand::from(0.0),
        };
        let way = builder.number("SUBTRACT", &[way.into(), enters], "");
        let way = builder.number("MAXIMUM", &[way.into(), 0.0.into()], "");
        let way = builder.number("MULTIPLY", &[way.into(), scale.into()], "Way In Air");
        let place = builder.scaled(place.into(), scale.into(), "");
        let back = builder.scaled(line.sight.into(), way.into(), "");
        let start = builder.vector("SUBTRACT", &[place.into(), back.into()], "Start Of Air");
        // A camera outside the air has the images of the air around the clouds, which have no shadow in them.
        let shade = air_top.is_none().then_some(Shade { density: &clouds.density, extinction: clouds.extinction, is_on: 1.0.into(), view });
        let air = self.air_on_way(builder, &clouds.air, [start, line.sight], sun.into(), way, shade.as_ref());
        let hides = builder.vector("SUBTRACT", &[[1.0; 3].into(), through], "");
        let in_front = builder.vector("MULTIPLY", &[hides.into(), air.light.into()], "");
        let light = builder.vector("MULTIPLY_ADD", &[light.into(), air.through.into(), in_front.into()], "Light Of Clouds And Air");
        // It adds nothing, and makes Cycles finish the steps before the second shader, as in `planet_air_inside.rs`.
        let through = builder.vector("MULTIPLY_ADD", &[light.into(), [0.0; 3].into(), through], "Seen Through Clouds");
        AirSeen { through, light }
    }

    /// The part of the sun that comes through the air to `place`, and the light that the air scatters many times there.
    fn light_on_clouds(&mut self, builder: &mut Builder, clouds: &CloudVolume, place: SocketRef, sun: SocketRef) -> [SocketRef; 2] {
        let place = builder.scaled(place.into(), (1.0 / clouds.density.ground).into(), "");
        let square = builder.measure("DOT_PRODUCT", &[place.into(), place.into()], "");
        let radius = builder.number("SQRT", &[square.into()], "");
        let sun_height = builder.measure("DOT_PRODUCT", &[place.into(), sun.into()], "");
        let sun_height = builder.number("DIVIDE", &[sun_height.into(), radius.into()], "Sun Height");
        let [_, sunlight, even] = self.light_inside(builder, &clouds.air, square, radius, sun_height);
        // The octaves have powers of it, without the colour of the sun.
        [builder.vector("DIVIDE", &[sunlight.into(), clouds.sun_color.into()], "Sun On Clouds"), even]
    }

    /// The group of one step: it adds a piece of the line to the [`STATE`].
    fn step_of_clouds(&mut self, outer: &mut Builder, clouds: &CloudVolume) -> usize {
        const NAME: &str = "SB Cloud Step";
        if let Some(group) = self.group(NAME) {
            return group;
        }
        let kind = |name: &'static str| (name, if STATE_VECTORS.contains(&name) { SocketValue::Vector([0.0; 3]) } else { SocketValue::Float(0.0) });
        let inputs: Vec<_> = group_inputs(&STEP_INPUTS, &STEP_INPUTS[..3]).into_iter().chain(STATE.map(kind)).collect();
        let mut group = NodeGroup::new(outer.ptrs, NAME, &inputs, &STATE.map(kind));
        let input = group.input_node(outer.ptrs, [0.0; 2]);
        let output = group.output_node(outer.ptrs, [0.0; 2]);
        let mut builder = Builder { ptrs: &mut *outer.ptrs, tree: &mut group.tree };
        let [camera, sight, seed, step, edge_shift, start, growth, angle, length] = std::array::from_fn(|index| (input, index));
        let view = CloudView::of_group(input, STEP_INPUTS.len());
        let [edge, through, weight, weighted_way, first_way, first_share, second_way, second_share] =
            std::array::from_fn(|index| (input, STEP_INPUTS.len() + VIEW_INPUTS.len() + index));

        let place = builder.number("ADD", &[step.into(), 1.0.into()], "");
        let place = builder.number("SUBTRACT", &[place.into(), edge_shift.into()], "");
        let place = builder.clamped("MULTIPLY", &[place.into(), (1.0 / (STEPS - 1) as f64).into()], "");
        let grown = builder.number("POWER", &[growth.into(), place.into()], "");
        let next = builder.number("MULTIPLY_ADD", &[start.into(), grown.into(), (-clouds.near()).into()], "Next Edge");
        let size = builder.number("SUBTRACT", &[next.into(), edge.into()], "Length");
        let other = builder.number("ADD", &[step.into(), (1.0 + FIRST_NOISE).into()], "");
        let [jitter, picks] = builder.cloud_random(seed, other.into());
        // The first channel is the same number as `jitter`.
        let [_, first_pick, second_pick] = builder.split("ShaderNodeSeparateColor", picks);
        let way = builder.number("MULTIPLY_ADD", &[size.into(), jitter.into(), edge.into()], "Way");

        let (_, [density, occlusion]) = self.density_on_way(&mut builder, clouds, [camera, sight, way, angle, length], view);
        // Along the line the edge does not know the cloud on the way to the sun: that is for the lit points.
        let extinction = builder.cloud_extinction(clouds, density, occlusion, 0.0.into());
        let depth = builder.scaled(extinction.into(), size.into(), "");
        let lets = builder.lets_through(depth, "Through Step");
        let taken = builder.vector("SUBTRACT", &[[1.0; 3].into(), lets.into()], "");
        let taken = builder.vector("MULTIPLY", &[taken.into(), through.into()], "Taken");
        let own = builder.measure("DOT_PRODUCT", &[taken.into(), [1.0 / 3.0; 3].into()], "Weight Of Step");
        let weight = builder.number("ADD", &[weight.into(), own.into()], "Weight After");
        let weighted_way = builder.number("MULTIPLY_ADD", &[own.into(), way.into(), weighted_way.into()], "");
        let through = builder.vector("MULTIPLY", &[through.into(), lets.into()], "Through After");

        // A point stays with the chance that the weight gives it. Its share is the colour of what the step takes.
        let share = builder.number("DIVIDE", &[1.0.into(), own.into()], "");
        let share = builder.scaled(taken.into(), share.into(), "Share");
        let [first, second] = [(first_pick, first_way, first_share), (second_pick, second_way, second_share)].map(|(pick, old_way, old_share)| {
            let pick = builder.number("MULTIPLY", &[pick.into(), weight.into()], "");
            let takes = builder.number("LESS_THAN", &[pick.into(), own.into()], "Takes This Step");
            [builder.between(old_way, way, takes, ""), builder.mixed(old_share.into(), share.into(), takes, "")]
        });
        // It adds nothing, and makes Cycles finish a step before the next one. Without it Cycles leaves the picks of all steps to the end and
        // holds 8 numbers for each: with 32 steps it has no room for them ([`MOST_STEPS`]).
        let shares = builder.measure("DOT_PRODUCT", &[first[1].into(), second[1].into()], "");
        let picked = builder.number("MULTIPLY_ADD", &[first[0].into(), second[0].into(), shares.into()], "");
        let picked = builder.number("MULTIPLY", &[picked.into(), weighted_way.into()], "");
        let edge = builder.number("MULTIPLY_ADD", &[picked.into(), 0.0.into(), next.into()], "Edge After Step");
        for (index, value) in [edge, through, weight, weighted_way, first[0], first[1], second[0], second[1]].into_iter().enumerate() {
            builder.link(value, (output, index));
        }
        arrange(&mut group.tree);
        self.insert(group, None)
    }

    /// The group of a point that gets light: the depth to the sun, what the cloud scatters of the light there as a part of what
    /// the step takes, that part for the forward light, and the occlusion.
    fn lit_point(&mut self, outer: &mut Builder, clouds: &CloudVolume) -> usize {
        const NAME: &str = "SB Cloud Light";
        if let Some(group) = self.group(NAME) {
            return group;
        }
        let (vector, float) = (SocketValue::Vector([0.0; 3]), SocketValue::Float(0.0));
        let inputs = group_inputs(&LIT_INPUTS, &["Camera", "Sight", "To Sun", "Share"]);
        let mut group = NodeGroup::new(outer.ptrs, NAME, &inputs, &[("Depth To Sun", float), ("Scattered", vector), ("Scattered Forward", vector), ("Occlusion", float)]);
        let input = group.input_node(outer.ptrs, [0.0; 2]);
        let output = group.output_node(outer.ptrs, [0.0; 2]);
        let mut builder = Builder { ptrs: &mut *outer.ptrs, tree: &mut group.tree };
        let [camera, sight, to_sun, way, share, jitter, angle, length] = std::array::from_fn(|index| (input, index));
        let view = CloudView::of_group(input, LIT_INPUTS.len());

        let ([place, level], [density, occlusion]) = self.density_on_way(&mut builder, clouds, [camera, sight, way, angle, length], view);
        let to_sun = self.cloud_sun_depth(&mut builder, &clouds.density, [place, to_sun, level, jitter], view);
        let to_sun = builder.number("MULTIPLY", &[to_sun.into(), extinction_to_sun(clouds.extinction).into()], "Depth To Sun");
        let extinction = builder.cloud_extinction(clouds, density, occlusion, to_sun.into());
        let scatter = builder.scaled(clouds.scatter.into(), density.into(), "");
        let scatter = builder.vector("DIVIDE", &[scatter.into(), extinction.into()], "");
        let scattered = builder.vector("MULTIPLY", &[scatter.into(), share.into()], "Scattered");
        let near = builder.scaled(extinction.into(), clouds.local_length.into(), "");
        let near = builder.lets_through(near, "Through Near Cloud");
        let forward = builder.vector("MULTIPLY", &[scattered.into(), near.into()], "Scattered Forward");
        for (index, value) in [to_sun, scattered, forward, occlusion].into_iter().enumerate() {
            builder.link(value, (output, index));
        }
        arrange(&mut group.tree);
        self.insert(group, None)
    }

    /// The point at `way` on the line with the level of the noise there, and the density and the occlusion.
    fn density_on_way(
        &mut self, builder: &mut Builder, clouds: &CloudVolume, [camera, sight, way, angle, length]: [SocketRef; 5], view: CloudView,
    ) -> ([SocketRef; 2], [SocketRef; 2]) {
        let place = builder.scaled(sight.into(), way.into(), "");
        let place = builder.vector("ADD", &[camera.into(), place.into()], "Place");
        let pixel = builder.number("MULTIPLY_ADD", &[way.into(), angle.into(), length.into()], "Length Between Pixels");
        let pixel = builder.number("MAXIMUM", &[pixel.into(), SMALLEST_PIXEL.into()], "");
        let level = builder.number("LOGARITHM", &[pixel.into(), 2.0.into()], "Level");
        let found = self.cloud_density(builder, &clouds.density, place, level, view);
        ([place, level], found)
    }
}

impl Builder<'_> {
    /// The value of a custom property of the clouds, times `rate`. The expression has no call, so it also runs with scripts off.
    pub(crate) fn control(&mut self, controls: &CloudControls, property: &str, rate: Option<f64>, label: &str) -> SocketRef {
        let node = self.labelled("ShaderNodeValue", label);
        let variable = DriverVariable { name: "value".into(), object: Some(controls.object), data_path: format!("[\"{property}\"]"), fallback: None };
        let expression = rate.map_or_else(|| "value".to_string(), |rate| format!("value * {rate:.17}"));
        self.tree.drive_output(self.ptrs, (node, 0), &expression, vec![variable]);
        (node, 0)
    }

    /// The coordinates of a global map that is `turn` of a turn further.
    pub(crate) fn moved_map(&mut self, uv: SocketRef, turn: SocketRef) -> SocketRef {
        let shift = self.labelled("ShaderNodeCombineXYZ", "Map Shift");
        self.link(turn, (shift, 0));
        self.vector("ADD", &[uv.into(), (shift, 0).into()], "Moved UV")
    }

    /// What all points share, for clouds that the wind has turned by `turn`.
    pub(crate) fn cloud_view(&mut self, clouds: &CloudDensity, turn: Option<SocketRef>, random: SocketRef) -> CloudView {
        let shift = self.labelled("ShaderNodeCombineXYZ", "Map Shift");
        let turn = turn.map_or(Operand::from(0.0), Operand::from);
        let map = self.number("ADD", &[turn, clouds.shift.into()], "");
        self.link(map, (shift, 0));
        let angle = self.number("MULTIPLY_ADD", &[turn, (TAU * clouds.noise_ratio).into(), (TAU * clouds.shift).into()], "Turn Of Noise");
        let [cosine, sine] = ["COSINE", "SINE"].map(|operation| self.number(operation, &[angle.into()], ""));
        CloudView { map_shift: (shift, 0), cosine, sine, random }
    }

    /// Random numbers for each render sample: one, and three of which the first is the same one.
    pub(crate) fn cloud_random(&mut self, seed: SocketRef, other: Operand) -> [SocketRef; 2] {
        let noise = self.labelled("ShaderNodeTexWhiteNoise", "Random For Each Sample");
        self.set(noise, "noise_dimensions", Setting::Text("4D"));
        let [vector, w] = ["Vector", "W"].map(|name| self.input(noise, name));
        self.use_sockets(noise, &[vector.1, w.1], &[0, 1]);
        self.link(seed, vector);
        self.connect(other, w);
        ["Value", "Color"].map(|name| self.output(noise, name))
    }

    /// The line from the camera through the point of the shell. `scale`: kilometres of the game in one unit of the mesh.
    fn cloud_sight(&mut self, scale: f64) -> CloudSight {
        let position = self.position_from(0);
        let sight = self.sight();
        let path = self.add("ShaderNodeLightPath");
        let length = self.output(path, "Ray Length");
        let back = self.scaled(sight.into(), length.into(), "");
        let camera = self.vector("SUBTRACT", &[position.into(), back.into()], "");
        let camera = self.scaled(camera.into(), scale.into(), "Camera");
        let radius = self.measure("LENGTH", &[camera.into()], "Radius Of Camera");
        let along = self.measure("DOT_PRODUCT", &[camera.into(), sight.into()], "Along");
        CloudSight { camera, sight, radius, along }
    }

    fn crossings(&mut self, line: &CloudSight, radius: f64) -> Crossings {
        // Not the difference of two squares: a 32-bit number has no room for them.
        let [less, more] = ["SUBTRACT", "ADD"].map(|operation| self.number(operation, &[line.radius.into(), radius.into()], ""));
        let over = self.number("MULTIPLY", &[less.into(), more.into()], "");
        let square = self.number("MULTIPLY", &[line.along.into(), line.along.into()], "");
        let square = self.number("SUBTRACT", &[square.into(), over.into()], "");
        let hits = self.number("GREATER_THAN", &[square.into(), 0.0.into()], "Hits Sphere");
        let half = self.number("SQRT", &[square.into()], "");
        let middle = self.number("MULTIPLY", &[line.along.into(), (-1.0).into()], "");
        let [enter, leave] = [("SUBTRACT", "Enter"), ("ADD", "Leave")].map(|(operation, label)| self.number(operation, &[middle.into(), half.into()], label));
        Crossings { enter, leave, hits }
    }

    /// What the cloud at a point takes, per kilometre. `depth` is the cloud between it and the sun.
    fn cloud_extinction(&mut self, clouds: &CloudVolume, density: SocketRef, occlusion: SocketRef, depth: Operand) -> SocketRef {
        let edge = &clouds.edge;
        let thin = self.clamped("MULTIPLY_ADD", &[density.into(), edge.density_ramp.into(), (1.0 - edge.density_ramp).into()], "");
        let falls = self.number("MULTIPLY", &[density.into(), (-edge.density_falloff).into()], "");
        let falls = self.number("MULTIPLY_ADD", &[depth, (-edge.depth_falloff).into(), falls.into()], "");
        let falls = self.number("EXPONENT", &[falls.into()], "");
        let open = self.clamped("MULTIPLY_ADD", &[occlusion.into(), edge.occlusion.into(), (1.0 - edge.occlusion).into()], "");
        let is_cloud = self.number("GREATER_THAN", &[density.into(), THINNEST.into()], "Is Cloud");
        let amount = self.number("MULTIPLY", &[is_cloud.into(), edge.amplitude.into()], "");
        let absorbs = [thin, falls, open].into_iter().fold(amount, |product, factor| self.number("MULTIPLY", &[product.into(), factor.into()], "Edge Absorption"));
        let density = self.number("MULTIPLY", &[density.into(), is_cloud.into()], "");
        let extinction = self.scaled(clouds.extinction.into(), density.into(), "");
        self.vector("ADD", &[extinction.into(), absorbs.into()], "Extinction")
    }

    /// The sunlight of an octave without its phases, for the backward part and for what the forward part has on top, as
    /// [`crate::planet_clouds`] has it for the flat layer.
    fn sun_at_points(&mut self, phases: &CloudPhases, attenuation: f64, points: &[[SocketRef; 4]], sunlight: SocketRef) -> [SocketRef; 2] {
        [(attenuation, 1), (attenuation + 1.0, 2)].map(|(depths, output)| {
            let mut sum = Operand::from([0.0; 3]);
            for point in points {
                let through = self.number("MULTIPLY", &[point[0].into(), (-depths).into()], "");
                let through = self.number("EXPONENT", &[through.into()], "Sun Through Clouds");
                let light = self.scaled(point[output].into(), through.into(), "");
                sum = self.vector("ADD", &[sum, light.into()], "").into();
            }
            let sun = self.sun_of_octave(phases, depths, sunlight);
            self.vector("MULTIPLY", &[sum, sun.into()], "")
        })
    }
}

#[cfg(test)]
mod tests;
