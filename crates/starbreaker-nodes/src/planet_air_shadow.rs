//! The shadow of the clouds in the air in front of a camera inside it (WOR-5026). Without it the clear sky beside and under large clouds is
//! up to 20 % too bright.
//!
//! The rule is that of the game. At a point with the cloud depth `d` between it and the sun, the sunlight that the air scatters one time has the part
//! `T = exp(-d)`. The light that is scattered many times gets `sun * m * clamp(F - T, 0, 1) / (2 pi)` on top, with `m` the sine of the height of the
//! sun and `F` the light under an even layer of cloud ([`Builder::under_clouds`]).
//!
//! A way to the sun from each step of the air would be too much for Cycles. So for each render sample the steps of [`crate::planet_air_inside`]
//! keep one of them, picked at random by the sunlight that it scatters ([`PICKED`]), and [`Library::light_lost_in_shade`] goes to the sun from there. Its
//! light stands for that of all steps.
//!
//! All places and directions are in the axes of the clouds here, which are those of their object: [`Library::shade_of`] brings the line of sight into them.
//! The materials of the sky, the ground and the clouds have the shadow. Placed objects do not: the air in front of them is short.
//!
//! The same way to the sun gives the shadow of the clouds on all surfaces in the air: [`Library::sun_under_clouds`].

use std::f64::consts::PI;

use starbreaker_blend::node_tree::{NodeGroup, SocketRef, SocketValue};
use starbreaker_blend::PtrAlloc;

use crate::builder::{Builder, Operand};
use crate::layout::arrange;
use crate::library::Library;
use crate::planet_air::AirSeen;
use crate::planet_air_inside::AirInside;
use crate::planet_clouds::extinction_to_sun;
use crate::planet_clouds_density::{group_inputs, CloudDensity, CloudView};
use crate::planet_clouds_volume::{CloudControls, SPREAD};

/// The steps to the sun through the layer. Chosen, not game data. At a sun of 1 degree the way is 100 km long and crosses a few small clouds. Steps that jump
/// over them let too much light through: 2.4 to 2.9 times that of 192 steps with 8, and 1.1 to 1.2 times with 32, at 6 and 1 degrees (WOR-5077).
const SUN_STEPS: usize = 32;
/// The length between two pixels for the level of the noise, in kilometres of the game. Chosen, not game data: it is about a pixel of the cloud shadow map of
/// the game near the camera. Smooth noise makes holes in the clouds: with 4 km a sun of 6 degrees comes through 1.2 times as much as in that map, and with 1 km 1.03 times (WOR-5077).
const SMOOTH: f64 = 1.0;
/// The game does not count more cloud than that on the way to the sun.
pub(crate) const DEEPEST: f64 = 11.5;
/// Other white noises than those of the steps of the clouds, which have a whole number more than 0.37.
const VIEW_NOISE: f64 = 0.61;
const WALK_NOISE: f64 = 0.83;
const PICK_NOISE: f64 = 1.83;

/// The clouds that take sunlight from the air.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CloudShade<'a> {
    pub density: CloudDensity<'a>,
    /// Per kilometre.
    pub extinction: [f64; 3],
    /// The address of the shell of the air: its +Z points to the sun.
    pub sun_shell: u64,
    /// The addresses of three empties on the axes of the object of the clouds, as in [`crate::CloudShell`].
    pub sun_axes: [u64; 3],
    /// The air has the shadow if a camera in the air sees the clouds.
    pub controls: CloudControls<'a>,
}

/// The clouds as a tree with the air has them.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Shade<'a> {
    pub(crate) density: &'a CloudDensity<'a>,
    pub(crate) extinction: [f64; 3],
    /// 1 with the shadow, 0 without.
    pub(crate) is_on: Operand,
    pub(crate) view: CloudView,
}

/// The input of the groups before those of [`CloudView`].
const IS_ON: &str = "Clouds On";

impl<'a> Shade<'a> {
    /// The inputs of a group after its `own` ones, which are the vectors that are in `vectors` and numbers: none without a shade.
    pub(crate) fn inputs_of<'n>(shade: Option<&Self>, own: &[&'n str], vectors: &[&str]) -> Vec<(&'n str, SocketValue)> {
        let names: Vec<&str> = own.iter().copied().chain([IS_ON]).collect();
        let mut inputs = group_inputs(&names, vectors);
        if shade.is_none() {
            inputs.truncate(own.len());
        }
        inputs
    }

    pub(crate) fn operands(shade: Option<&Self>) -> Vec<Operand> {
        shade.map_or_else(Vec::new, |shade| [shade.is_on].into_iter().chain(shade.view.operands()).collect())
    }

    /// The same clouds in a group whose inputs from `first` are those of [`Self::inputs_of`].
    pub(crate) fn in_group(self, input: usize, first: usize) -> Self {
        Self { is_on: (input, first).into(), view: CloudView::of_group(input, first + 1), ..self }
    }
}

/// What the steps of the air keep for the shadow, in the order of the sockets: the sunlight that all steps scatter, as one number, and for the picked step the
/// way from the camera to a place in it, the sunlight that it scatters to the camera, and the same without the phases.
pub(crate) const PICKED: [&str; 4] = ["Sunlight Sum", "Picked Way", "Picked Sunlight", "Picked Even Sunlight"];
const PICKED_VECTORS: [&str; 2] = ["Picked Sunlight", "Picked Even Sunlight"];
/// The inputs of a step of the air that only the shadow needs, before [`PICKED`].
pub(crate) const PICK_INPUTS: [&str; 2] = ["Noise Seed", "Step"];

/// The last output of a step of the air on a body with clouds or low fog: where the next step starts.
pub(crate) const START_AFTER: &str = "Start After";

/// The inputs or outputs of a group with these names of [`PICKED`] and [`PICK_INPUTS`].
pub(crate) fn picked_sockets(names: &[&'static str]) -> Vec<(&'static str, SocketValue)> {
    let is_vector = |name: &str| name == PICK_INPUTS[0] || PICKED_VECTORS.contains(&name);
    names.iter().map(|name| (*name, if is_vector(name) { SocketValue::Vector([0.0; 3]) } else { SocketValue::Float(0.0) })).collect()
}

/// A step of the air: the way from the camera to its start, its length, its sunlight, and that without the phases.
pub(crate) struct SunlitStep {
    pub(crate) start: SocketRef,
    pub(crate) length: SocketRef,
    pub(crate) direct: SocketRef,
    pub(crate) even: SocketRef,
}

impl Library {
    /// The clouds for a tree with a line of sight: the direction `sight` changes a little from one render sample to the next. `is_on` is 1 if the clouds are on.
    fn shade_of<'a>(&self, builder: &mut Builder, clouds: &'a CloudShade<'a>, sight: SocketRef, is_on: SocketRef) -> Shade<'a> {
        let seed = builder.scaled(sight.into(), SPREAD.into(), "Noise Seed");
        let [random, _] = builder.cloud_random(seed, VIEW_NOISE.into());
        let turn = clouds.controls.time.map(|(time, rate)| builder.control(&clouds.controls, time, Some(rate), "Turn Of Clouds"));
        Shade { density: &clouds.density, extinction: clouds.extinction, is_on: is_on.into(), view: builder.cloud_view(&clouds.density, turn, random) }
    }

    /// The air in front of a point, as [`Self::air_in_front`], with the shadow of the `clouds` in it. The point and the sight are in the axes of the shell of the air,
    /// and `axes` are [`Builder::axes_in_shell`] of the clouds.
    pub(crate) fn air_under_clouds(
        &mut self, builder: &mut Builder, air: &AirInside, clouds: &CloudShade, [position, sight]: [SocketRef; 2], axes: [SocketRef; 3],
    ) -> AirSeen {
        let [position, sight] = [(position, "Position In Clouds"), (sight, "Sight In Clouds")].map(|(vector, label)| builder.from_shell(vector, axes, label));
        let sun = builder.way_to_sun(clouds.sun_shell, clouds.sun_axes);
        let is_on = builder.control(&clouds.controls, clouds.controls.volume, None, "Clouds As Volume");
        let shade = self.shade_of(builder, clouds, sight, is_on);
        self.air_in_front(builder, air, position, sight, sun.into(), Some(&shade))
    }

    /// The part of the sun that the clouds let through to `start`, a place in the axes of the shell of the air, in whose material this is. `ground_radius` is that of the
    /// ground of the air in the unit of the mesh. The ray to the lamp has another direction in each render sample, and the steps move with it.
    pub(crate) fn sun_under_clouds(&mut self, builder: &mut Builder, clouds: &CloudShade, is_on: SocketRef, start: SocketRef, ground_radius: f64) -> SocketRef {
        let axes = builder.axes_in_shell(clouds.sun_shell, clouds.sun_axes);
        let place = builder.from_shell(start, axes, "Start In Clouds");
        let place = builder.scaled(place.into(), (clouds.density.ground / ground_radius).into(), "");
        let sun = builder.way_to_sun(clouds.sun_shell, clouds.sun_axes);
        let geometry = builder.add("ShaderNodeNewGeometry");
        let back = builder.output(geometry, "Incoming");
        let shade = self.shade_of(builder, clouds, back, is_on);
        let depth = self.depth_to_sun(builder, &shade, [place, sun, back]);
        let depth = builder.number("MINIMUM", &[depth.into(), DEEPEST.into()], "");
        let depth = builder.number("MULTIPLY", &[depth.into(), (-1.0).into()], "");
        builder.number("EXPONENT", &[depth.into()], "Sun Through Clouds")
    }

    /// The depth of the clouds from `place` to the sun, both in the axes of the clouds and in kilometres of the game. `sight` is another direction in each render sample.
    fn depth_to_sun(&mut self, builder: &mut Builder, shade: &Shade, [place, to_sun, sight]: [SocketRef; 3]) -> SocketRef {
        let seed = builder.scaled(sight.into(), SPREAD.into(), "Noise Seed");
        let [jitter, _] = builder.cloud_random(seed, WALK_NOISE.into());
        let group = self.over_air_group(builder.ptrs, shade.density);
        let inputs = [place, to_sun, jitter].map(Operand::from).into_iter().chain(shade.view.operands());
        let depth = (self.group_with(builder, group, "Clouds To Sun", inputs), 0);
        builder.number("MULTIPLY", &[depth.into(), extinction_to_sun(shade.extinction).into()], "")
    }

    /// What the light of the air changes by the clouds, on top of its low fog. `camera` is in radii of the ground of the air.
    pub(crate) fn light_lost_in_shade(
        &mut self, builder: &mut Builder, air: &AirInside, shade: &Shade, [camera, sight, to_sun]: [SocketRef; 3], picked: [Operand; PICKED.len()],
    ) -> SocketRef {
        let [sum, way, direct, even] = picked;
        let place = builder.scaled(sight.into(), way, "");
        let place = builder.vector("ADD", &[camera.into(), place.into()], "Picked Place");
        let radius = builder.measure("LENGTH", &[place.into()], "");
        let height = builder.measure("DOT_PRODUCT", &[place.into(), to_sun.into()], "");
        let sun_height = builder.clamped("DIVIDE", &[height.into(), radius.into()], "Sun Over Horizon");

        // The fog has taken its part of the light in the steps already.
        let fog = air.fog.filter(|fog| fog.dims_sun).map(|fog| {
            let height = builder.number("SUBTRACT", &[radius.into(), 1.0.into()], "");
            let height = builder.number("MAXIMUM", &[height.into(), 0.0.into()], "Height");
            let loss_sun = builder.loss_sun(&fog, to_sun);
            let here = self.fog_at(builder, &fog, place, height, loss_sun);
            builder.fog_to_sun(&fog, &here, sun_height)
        });
        let place = builder.scaled(place.into(), shade.density.ground.into(), "Picked Place In Clouds");
        let depth = self.depth_to_sun(builder, shade, [place, to_sun, sight]);
        let depth = builder.number("MULTIPLY", &[depth.into(), shade.is_on], "");
        let both = fog.map_or(depth, |fog| builder.number("ADD", &[depth.into(), fog.into()], "With Fog"));
        let depth = builder.number("MINIMUM", &[both.into(), DEEPEST.into()], "Depth To Sun");
        let mut change = builder.under_clouds(depth, sun_height);
        if let Some(fog) = fog {
            let of_fog = builder.under_clouds(fog, sun_height);
            change = [0, 1].map(|index| builder.number("SUBTRACT", &[change[index].into(), of_fog[index].into()], "More Than The Fog"));
        }
        let [lost, more] = change;

        let direct_change = builder.scaled(direct, lost.into(), "");
        let even_change = builder.scaled(even, more.into(), "");
        let change = builder.vector("ADD", &[direct_change.into(), even_change.into()], "");
        // The chance of the step was its part of the sum. With no sunlight on the way both are 0, and so is the division.
        let own = builder.mean_color(direct, "");
        let stands_for = builder.number("DIVIDE", &[sum, own.into()], "Stands For");
        builder.scaled(change.into(), stands_for.into(), "Change By Clouds")
    }

    /// The group of the way to the sun from a point in the air: the density times the length, from where the way comes into the layer to its top. There
    /// is none for a point over the layer.
    fn over_air_group(&mut self, ptrs: &mut PtrAlloc, clouds: &CloudDensity) -> usize {
        const NAME: &str = "SB Clouds Over Air";
        if let Some(group) = self.group(NAME) {
            return group;
        }
        const OWN: [&str; 3] = ["Position", "To Sun", "Jitter"];
        let mut group = NodeGroup::new(ptrs, NAME, &group_inputs(&OWN, &OWN[..2]), &[("Depth", SocketValue::Float(0.0))]);
        let input = group.input_node(ptrs, [0.0; 2]);
        let output = group.output_node(ptrs, [0.0; 2]);
        let mut builder = Builder { ptrs, tree: &mut group.tree };
        let [position, to_sun, jitter] = std::array::from_fn(|index| (input, index));
        let view = CloudView::of_group(input, OWN.len());

        let radius = builder.measure("LENGTH", &[position.into()], "Radius");
        let along = builder.measure("DOT_PRODUCT", &[position.into(), to_sun.into()], "Along");
        let [start, end] = clouds.layer.map(|sphere| {
            // Not the difference of two squares: a 32-bit number has no room for them.
            let [less, more] = ["SUBTRACT", "ADD"].map(|operation| builder.number(operation, &[radius.into(), sphere.into()], ""));
            let over = builder.number("MULTIPLY", &[less.into(), more.into()], "");
            let square = builder.number("MULTIPLY", &[along.into(), along.into()], "");
            let square = builder.number("SUBTRACT", &[square.into(), over.into()], "");
            let root = builder.number("SQRT", &[square.into()], "");
            let way = builder.number("SUBTRACT", &[root.into(), along.into()], "");
            let is_under = builder.number("LESS_THAN", &[less.into(), 0.0.into()], "");
            builder.number("MULTIPLY", &[way.into(), is_under.into()], "Way To Sphere")
        });
        let length = builder.number("SUBTRACT", &[end.into(), start.into()], "Way In Layer");
        let level = SMOOTH.log2();
        let mut depth = Operand::from(0.0);
        for index in 0..SUN_STEPS {
            let jitter = builder.after(depth, jitter);
            let part = builder.number("ADD", &[jitter.into(), (index as f64).into()], "");
            let part = builder.number("MULTIPLY", &[part.into(), (1.0 / SUN_STEPS as f64).into()], "");
            let way = builder.number("MULTIPLY_ADD", &[part.into(), length.into(), start.into()], "");
            let place = builder.scaled(to_sun.into(), way.into(), "");
            let place = builder.vector("ADD", &[position.into(), place.into()], "");
            let [density, _] = self.cloud_density(&mut builder, clouds, place, level, view);
            depth = builder.number("ADD", &[depth, density.into()], "").into();
        }
        let step = builder.number("MULTIPLY", &[length.into(), (1.0 / SUN_STEPS as f64).into()], "");
        let depth = builder.number("MULTIPLY", &[depth, step.into()], "Depth");
        builder.link(depth, (output, 0));
        arrange(&mut group.tree);
        self.insert(group, None)
    }
}

impl Builder<'_> {
    /// In the group of a step of the air: [`PICKED`] after this step. `seed` and `step` are [`PICK_INPUTS`].
    pub(crate) fn pick_step(&mut self, [seed, step]: [SocketRef; 2], before: [SocketRef; PICKED.len()], own: &SunlitStep) -> [SocketRef; PICKED.len()] {
        let [sum, way, direct, even] = before;
        let size = self.mean_color(own.direct.into(), "Sunlight Of Step");
        let sum = self.number("ADD", &[sum.into(), size.into()], "Sunlight Sum After");
        let other = self.number("ADD", &[step.into(), PICK_NOISE.into()], "");
        let [random, _] = self.cloud_random(seed, other.into());
        let pick = self.number("MULTIPLY", &[random.into(), sum.into()], "");
        let takes = self.number("LESS_THAN", &[pick.into(), size.into()], "Takes This Step");
        // A step is taken where `random * sum < size`, so `random * sum / size` is then any number from 0 to 1, each as often: the place in the step. With only its middle the
        // places jump where the length of a step does, in low fog, and the sky has hard edges (WOR-5108).
        let part = self.clamped("DIVIDE", &[pick.into(), size.into()], "Part Of Step");
        let own_way = self.number("MULTIPLY_ADD", &[part.into(), own.length.into(), own.start.into()], "Way In Step");
        let way = self.between(way, own_way, takes, "Picked Way After");
        let [direct, even] = [(direct, own.direct), (even, own.even)].map(|(old, new)| self.mixed(old.into(), new.into(), takes, ""));
        [sum, way, direct, even]
    }

    /// In the group of a step of the air: the `start` of the next step, which waits for all that this step gives on: the light, what comes through and, with clouds, what it picks. It adds nothing. Without it
    /// Cycles leaves the picks of all steps to the end and holds the numbers of each: more than the 255 that it has room for, for the ground of an area of microTech and for its clouds. Then
    /// it draws the material as nothing, and only the log says so. With it the peak is 113 (WOR-5100, `--log cycles --log-level trace`).
    pub(crate) fn start_after(&mut self, [light, through]: [SocketRef; 2], picked: Option<[SocketRef; PICKED.len()]>, start: SocketRef) -> SocketRef {
        let mut all = self.measure("DOT_PRODUCT", &[light.into(), through.into()], "");
        if let Some([sum, way, direct, even]) = picked {
            let picked = self.measure("DOT_PRODUCT", &[direct.into(), even.into()], "");
            let picked = self.number("MULTIPLY_ADD", &[sum.into(), way.into(), picked.into()], "");
            all = self.number("ADD", &[all.into(), picked.into()], "");
        }
        self.number("MULTIPLY_ADD", &[all.into(), 0.0.into(), start.into()], START_AFTER)
    }

    /// What a cloud of this depth does at a place with this sine of the height of the sun: the change of the sunlight as a part of it, which is under 0, and the light
    /// that is scattered many times on top, as a part of the sun.
    pub(crate) fn under_clouds(&mut self, depth: SocketRef, sun_height: SocketRef) -> [SocketRef; 2] {
        let [through, soft] = [-1.0, -0.75].map(|rate| {
            let power = self.number("MULTIPLY", &[depth.into(), rate.into()], "");
            self.number("EXPONENT", &[power.into()], "")
        });
        // (2 + 3 m + (2 - 3 m) exp(-0.75 d)) / (4 + 3 d m)
        let [plus, minus] = [3.0, -3.0].map(|rate: f64| self.number("MULTIPLY_ADD", &[sun_height.into(), rate.into(), 2.0.into()], ""));
        let under = self.number("MULTIPLY_ADD", &[minus.into(), soft.into(), plus.into()], "");
        let whole = self.number("MULTIPLY", &[depth.into(), sun_height.into()], "");
        let whole = self.number("MULTIPLY_ADD", &[whole.into(), 3.0.into(), 4.0.into()], "");
        let under = self.number("DIVIDE", &[under.into(), whole.into()], "Light Under Clouds");
        let more = self.clamped("SUBTRACT", &[under.into(), through.into()], "");
        let more = self.number("MULTIPLY", &[more.into(), sun_height.into()], "");
        let more = self.number("MULTIPLY", &[more.into(), (0.5 / PI).into()], "Even Light On Top");
        [self.number("SUBTRACT", &[through.into(), 1.0.into()], "Sunlight Lost"), more]
    }

    fn mean_color(&mut self, color: Operand, label: &str) -> SocketRef {
        self.measure("DOT_PRODUCT", &[color, [1.0 / 3.0; 3].into()], label)
    }

    /// The axes of the object that the three empties `axes` stand on, in those of the `shell`, which is in its centre and turns with the empties.
    pub(crate) fn axes_in_shell(&mut self, shell: u64, axes: [u64; 3]) -> [SocketRef; 3] {
        let center = self.position_from(shell);
        axes.map(|empty| {
            let from_empty = self.position_from(empty);
            let axis = self.vector("SUBTRACT", &[center.into(), from_empty.into()], "");
            self.vector("NORMALIZE", &[axis.into()], "Axis In Shell")
        })
    }

    /// `vector`, in the axes of the shell of the air, in those of the object with these [`Self::axes_in_shell`].
    pub(crate) fn from_shell(&mut self, vector: SocketRef, axes: [impl Into<Operand> + Copy; 3], label: &str) -> SocketRef {
        let node = self.labelled("ShaderNodeCombineXYZ", label);
        for (index, axis) in axes.into_iter().enumerate() {
            let part = self.measure("DOT_PRODUCT", &[vector.into(), axis.into()], "");
            self.link(part, (node, index));
        }
        (node, 0)
    }

    /// The other way round of [`Self::from_shell`].
    pub(crate) fn to_shell(&mut self, vector: SocketRef, axes: [SocketRef; 3], label: &str) -> SocketRef {
        let parts = self.split("ShaderNodeSeparateXYZ", vector);
        let [x, y, z] = [0, 1, 2].map(|index| self.scaled(axes[index].into(), parts[index].into(), ""));
        let sum = self.vector("ADD", &[x.into(), y.into()], "");
        self.vector("ADD", &[sum.into(), z.into()], label)
    }
}

#[cfg(test)]
pub(crate) mod tests;
