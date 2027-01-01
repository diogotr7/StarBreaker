//! The clouds of a planet, seen from outside its air: [`Library::cloud_tree`] is the material of a shell around the air.
//!
//! The clouds of the game are a volume. The exporter makes one flat layer of them (`starbreaker-3d`,
//! `planet/cloud_map.rs` has the rule) and the nodes here put it on a sphere inside the shell: where the line of sight
//! comes to that sphere they read how much cloud is there, and how it is lit.
//!
//! With `density` and `edge` from the image, the depths of the layer are
//!
//! * to the viewer: `(extinction * density + edge) * way`,
//! * to the sun: `extinction * density * way to the sun`, with the largest of the three colours ([`extinction_to_sun`]),
//!
//! where a `way` is 1 straight up and grows to the horizon as it does in a shell with the thickness of the layer.
//! The light is the sum over the layer of the rule of the game. With `mean(x) = (1 - exp(-x)) / x` that is
//!
//! `scatter * density * way * (sun color * octaves + even * occlusion * mean(viewer))`
//!
//! where each octave has `backward * mean(viewer + a sun) * air^a + (forward - backward) * mean(viewer + (a + 1) sun) * near * air^(a + 1)`.
//! `air` is what the air lets through from the sun, `near` what the cloud around a point does, and `even` the light that the
//! air scatters many times.
//!
//! The shell is around the air, so its light has the air in front of the clouds in it: `air images` with the ground at
//! the clouds ([`AirLayout`]). What is behind the clouds, the air too, is dimmed by them.
//!
//! The inner side of the shell shows nothing, but it takes the light from a shadow ray: so the clouds give shadow.
//! Such a ray goes to the sun, so its depth is that to the sun with the way of the ray. In the package of an area, in Cycles and with the clouds on, the
//! volume does that for rays that start in the air ([`crate::planet_sky_light`]), and this layer lets them through.
//! The object can turn, and the clouds drift. For that reason the way to the sun comes from three empties, as in
//! [`crate::planet_water`].
//!
//! In Cycles the camera sees the volume ([`crate::planet_clouds_volume`]) in place of this layer if [`CloudControls::space`] is on. The cloud time turns
//! the whole layer. The stencil and the type offset do not turn in the game, so the layer is only about right at other times than 0.

use std::f64::consts::{E, PI};

use starbreaker_blend::node_tree::{NodeTree, SocketRef};
use starbreaker_blend::PtrAlloc;

use crate::builder::{Builder, Operand};
use crate::layout::arrange;
use crate::library::Library;
use crate::planet::LINEAR;
use crate::planet_air::{AirLayout, AirSeen, AirShell, SightLine};
use crate::planet_clouds_volume::CloudControls;
use crate::surface::TextureFile;

/// What the shell of the clouds reads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CloudShell<'a> {
    /// The image of the layer by longitude and latitude, relative to the `.blend` file (`//...`): density and edge
    /// absorption, both times the thickness, and occlusion.
    pub layer: &'a str,
    /// Colours of the clouds by longitude and latitude.
    pub tint: Option<&'a str>,
    /// The air in front of the clouds. Its ground is where most of their light comes from. The two lower bands of
    /// its light image are what it lets through from the sun and the even light there, both without `light_tint`,
    /// and the first without `sun_color`: the octaves have powers of it.
    pub air: AirShell<'a>,
    /// The radius of the layer in units of the mesh, and its thickness in such radii.
    pub radius: f64,
    pub thickness: f64,
    /// Per length of the image.
    pub scatter: [f64; 3],
    pub extinction: [f64; 3],
    /// The tint of the light that the clouds scatter.
    pub light_tint: [f64; 3],
    /// The colour of the sunlight. `even` and the light of the air have it in their images.
    pub sun_color: [f64; 3],
    pub phases: CloudPhases,
    /// An object in the centre of the shell with its +Z to the sun.
    pub sun_shell: u64,
    /// Three empties that turn as that object does, on +X, +Y and +Z of the shell, all at the same distance.
    pub sun_axes: [u64; 3],
    /// What the user can change.
    pub controls: CloudControls<'a>,
    /// The shell of the air shades what is in the air, as it does in the package of an area.
    pub air_gives_shadow: bool,
}

/// The light that a cloud scatters many times is a sum of octaves: the first is one scatter, and each other one is
/// weaker, more even and less dimmed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CloudPhases {
    /// How far the clouds scatter forward and backward, by the rule of Henyey and Greenstein.
    pub forward: f64,
    pub backward: f64,
    /// 0 to 1: below 0.5 the forward part goes into the backward part, above it the other way round.
    pub preferred: f64,
    pub octaves: u32,
    /// The factors from one octave to the next: of the depth to the sun, of the light, and of the two numbers above.
    pub attenuation: f64,
    pub contribution: f64,
    pub eccentricity: f64,
    /// The first factor counts for the depth of the air to the sun too, and the air dims the forward part one time more.
    pub air_octaves: bool,
    /// What the cloud around a point lets through of the forward part.
    pub forward_through: [f64; 3],
}

/// The extinction on each way to the sun (`BetaExShadow` of the game): the largest of the three colours, for each of them.
pub fn extinction_to_sun(extinction: [f64; 3]) -> f64 {
    extinction.into_iter().fold(0.0, f64::max)
}

impl Library {
    /// The material of the shell. It is for a camera outside it.
    pub fn cloud_tree(&mut self, ptrs: &mut PtrAlloc, shell: &CloudShell) -> NodeTree {
        let mut tree = NodeTree::default();
        let mut builder = Builder { ptrs: &mut *ptrs, tree: &mut tree };
        let sun = builder.way_to_sun(shell.sun_shell, shell.sun_axes);

        let line = builder.sight_line(shell.air.ground_radius);
        let place = builder.sight_place(&line, Some(sun), &AirLayout::new(shell.air.top));
        let AirSeen { through: air_through, light: air_light } = self.air_seen(&mut builder, &shell.air, &place);
        let [sunlight, even_light] = self.light_at(&mut builder, shell.air.light, place.sun_height, ["Sun On Clouds", "Even Light On Clouds"]);

        let line = builder.sight_line(shell.radius);
        let up = builder.crossing(&line);
        let mut uv = builder.map_uv_of(up);
        if let Some((time, rate)) = shell.controls.time {
            let turn = builder.control(&shell.controls, time, Some(rate), "Turn Of Clouds");
            uv = builder.moved_map(uv, turn);
        }
        let layer = self.planet_image(&mut builder, &TextureFile::data(shell.layer.to_string()), uv, "Cloud Layer", "REPEAT");
        let [density, edge, occlusion] = builder.split("ShaderNodeSeparateColor", layer);

        let sun_height = builder.measure("DOT_PRODUCT", &[up.into(), sun.into()], "");
        let sun_height = builder.number("MAXIMUM", &[sun_height.into(), 0.0.into()], "Sun Over Clouds");
        let [way, sun_way] = [(line.down, "Way To Viewer"), (sun_height, "Way To Sun")].map(|(up, label)| builder.way_through(up, shell.thickness, label));
        let straight = builder.scaled(shell.extinction.into(), density.into(), "");
        let to_viewer = builder.vector("ADD", &[straight.into(), edge.into()], "");
        let to_viewer = builder.scaled(to_viewer.into(), way.into(), "Depth To Viewer");
        let straight = builder.scaled([extinction_to_sun(shell.extinction); 3].into(), density.into(), "");
        let [to_sun, on_ray] = [(sun_way, "Depth To Sun"), (way, "Depth On Ray To Sun")].map(|(way, label)| builder.scaled(straight.into(), way.into(), label));

        let direct = builder.octaves(&shell.phases, place.to_sun, &mut |builder, attenuation| {
            builder.sun_in_clouds(&shell.phases, attenuation, to_viewer, to_sun, sunlight)
        });
        let direct = builder.vector("MULTIPLY", &[direct, shell.sun_color.into()], "Sunlight In Clouds");
        let even = builder.mean_through(to_viewer);
        let even = builder.scaled(even.into(), occlusion.into(), "");
        let light = builder.vector("MULTIPLY_ADD", &[even.into(), even_light.into(), direct.into()], "");
        let amount = builder.number("MULTIPLY", &[density.into(), way.into()], "");
        let light = builder.scaled(light.into(), amount.into(), "");
        let factor: [f64; 3] = std::array::from_fn(|channel| shell.scatter[channel] * shell.air.sun[channel] * shell.light_tint[channel]);
        let mut light = builder.vector("MULTIPLY", &[light.into(), factor.into()], "Cloud Light");
        if let Some(tint) = shell.tint {
            let file = TextureFile { path: tint.to_string(), color_space: LINEAR };
            let tint = self.planet_image(&mut builder, &file, uv, "Cloud Tint", "REPEAT");
            light = builder.vector("MULTIPLY", &[light.into(), tint.into()], "Tinted Cloud Light");
        }

        let through = builder.lets_through(to_viewer, "Through Clouds");
        let hides = builder.vector("SUBTRACT", &[[1.0; 3].into(), through.into()], "");
        let air = builder.vector("MULTIPLY", &[hides.into(), air_light.into()], "");
        let light = builder.vector("MULTIPLY_ADD", &[light.into(), air_through.into(), air.into()], "Light Of Clouds And Air");
        let path = builder.add("ShaderNodeLightPath");
        let is_shadow = builder.output(path, "Is Shadow Ray");
        let shown = builder.shown(&line, is_shadow);
        let sun_through = builder.lets_through(on_ray, "");
        let through = builder.mixed(through.into(), sun_through.into(), is_shadow, "");
        let through = builder.mixed([1.0; 3].into(), through.into(), shown, "Seen Through Clouds");

        let emission = builder.add("ShaderNodeEmission");
        builder.link(light, (emission, 0));
        builder.link(shown, (emission, 1));
        let transparent = builder.add("ShaderNodeBsdfTransparent");
        builder.link(through, (transparent, 0));
        let sum = builder.add("ShaderNodeAddShader");
        builder.link((emission, 0), (sum, 0));
        builder.link((transparent, 0), (sum, 1));
        let sees = builder.sees_clouds();
        // Only a camera outside the air sees the outer side of this shell.
        let is_volume = builder.control(&shell.controls, shell.controls.space, None, "Clouds As Volume");
        let hidden = builder.number("MULTIPLY", &[sees.into(), is_volume.into()], "Volume Shows Instead");
        let hidden = if shell.air_gives_shadow {
            let passes = builder.passes_to_sun(shell, &line, path);
            builder.number("MAXIMUM", &[hidden.into(), passes.into()], "Lets Ray Through")
        } else {
            hidden
        };
        let clear = (builder.clear(""), 0);
        let in_cycles = builder.mix_shader(hidden, (sum, 0), clear, "Flat Clouds");
        self.cycles_output(&mut builder, in_cycles);
        self.surface_output(ptrs, &mut tree, (sum, 0), false, false);
        arrange(&mut tree);
        self.mark_used(&tree);
        tree
    }
}

impl Builder<'_> {
    /// The place on the sphere of `line` that belongs to this side of the shell: the one near the viewer on the
    /// outer side, the far one on the inner side.
    fn crossing(&mut self, line: &SightLine) -> SocketRef {
        let along = self.measure("DOT_PRODUCT", &[line.position.into(), line.sight.into()], "");
        let side = self.number("SIGN", &[along.into()], "");
        let way = self.number("MULTIPLY", &[side.into(), line.down.into()], "");
        let way = self.scaled(line.sight.into(), way.into(), "");
        self.vector("ADD", &[line.nearest_point.into(), way.into()], "Up At Clouds")
    }

    /// 1 for a ray to a lamp from a place in the air, while the clouds are on: the shell of the air has dimmed it by them.
    fn passes_to_sun(&mut self, shell: &CloudShell, line: &SightLine, path: usize) -> SocketRef {
        let [is_shadow, length] = ["Is Shadow Ray", "Ray Length"].map(|name| self.output(path, name));
        let length = self.number("MULTIPLY", &[length.into(), (1.0 / shell.radius).into()], "");
        let back = self.scaled(line.sight.into(), length.into(), "");
        let start = self.vector("SUBTRACT", &[line.position.into(), back.into()], "Start Of Ray");
        let radius = self.measure("LENGTH", &[start.into()], "");
        let in_air = self.number("GREATER_THAN", &[(shell.air.top * shell.air.ground_radius / shell.radius).into(), radius.into()], "Starts In Air");
        let is_on = self.control(&shell.controls, shell.controls.volume, None, "Clouds As Volume");
        let passes = self.number("MULTIPLY", &[in_air.into(), is_shadow.into()], "");
        self.number("MULTIPLY", &[passes.into(), is_on.into()], "Shaded By Air")
    }

    /// The length of a way through a shell, in thicknesses, where `up` is the cosine between the way and up.
    fn way_through(&mut self, up: SocketRef, thickness: f64, label: &str) -> SocketRef {
        let square = self.number("MULTIPLY_ADD", &[up.into(), up.into(), (thickness * (2.0 + thickness)).into()], "");
        let root = self.number("SQRT", &[square.into()], "");
        let sum = self.number("ADD", &[root.into(), up.into()], "");
        self.number("DIVIDE", &[(2.0 + thickness).into(), sum.into()], label)
    }

    /// `exp(-depth)`.
    pub(crate) fn lets_through(&mut self, depth: SocketRef, label: &str) -> SocketRef {
        let minus = self.scaled(depth.into(), (-1.0).into(), "");
        self.vector("POWER", &[[E; 3].into(), minus.into()], label)
    }

    /// `(1 - exp(-depth)) / depth`, the mean of what comes through from each depth. It is 0 for no cloud, whose light is 0.
    fn mean_through(&mut self, depth: SocketRef) -> SocketRef {
        let through = self.lets_through(depth, "");
        let taken = self.vector("SUBTRACT", &[[1.0; 3].into(), through.into()], "");
        self.vector("DIVIDE", &[taken.into(), depth.into()], "Mean Through")
    }

    /// The sunlight of all octaves. `sun` gives that of an octave without its phases, by its factor on the depth to the sun: for the
    /// backward part, and for what the forward part has on top.
    pub(crate) fn octaves(&mut self, phases: &CloudPhases, sight_to_sun: SocketRef, sun: &mut dyn FnMut(&mut Self, f64) -> [SocketRef; 2]) -> Operand {
        // How much of one part goes into the other one.
        let [into_backward, into_forward] = [1.0 - 2.0 * phases.preferred, 2.0 * phases.preferred - 1.0].map(|share| share.max(0.0));
        let mut sum = Operand::from([0.0; 3]);
        let mut last = None;
        for octave in 0..phases.octaves as i32 {
            let [attenuation, contribution, eccentricity] = [phases.attenuation, phases.contribution, phases.eccentricity].map(|factor| factor.powi(octave));
            let [forward, backward] = [phases.forward, phases.backward].map(|g| self.henyey_greenstein(sight_to_sun, g * eccentricity, contribution));
            let more = self.number("SUBTRACT", &[forward.into(), backward.into()], "");
            let backward = self.number("MULTIPLY_ADD", &[more.into(), into_backward.into(), backward.into()], "");
            let more = self.number("MULTIPLY", &[more.into(), (1.0 - into_forward - into_backward).into()], "");
            // With the attenuation 1 all octaves have the same light.
            let lit = match last {
                Some((of, lit)) if of == attenuation => lit,
                _ => sun(self, attenuation),
            };
            last = Some((attenuation, lit));
            for (light, phase) in lit.into_iter().zip([backward, more]) {
                let light = self.scaled(light.into(), phase.into(), "");
                sum = self.vector("ADD", &[sum, light.into()], "Octaves").into();
            }
        }
        sum
    }

    /// The sunlight in an octave without its phases: for the backward part, and for what the forward part has on top.
    fn sun_in_clouds(&mut self, phases: &CloudPhases, attenuation: f64, to_viewer: SocketRef, to_sun: SocketRef, sunlight: SocketRef) -> [SocketRef; 2] {
        let depth = self.vector("MULTIPLY_ADD", &[to_sun.into(), [attenuation; 3].into(), to_viewer.into()], "");
        let deeper = self.vector("ADD", &[depth.into(), to_sun.into()], "");
        let [backward, forward] = [(depth, attenuation), (deeper, attenuation + 1.0)].map(|(depth, depths)| {
            let mean = self.mean_through(depth);
            let sun = self.sun_of_octave(phases, depths, sunlight);
            self.vector("MULTIPLY", &[mean.into(), sun.into()], "")
        });
        [backward, self.vector("MULTIPLY", &[forward.into(), phases.forward_through.into()], "Forward Through Near Cloud")]
    }

    /// What the air lets through from the sun, for a part that has the depth of the cloud to the sun `depths` times.
    pub(crate) fn sun_of_octave(&mut self, phases: &CloudPhases, depths: f64, sunlight: SocketRef) -> SocketRef {
        if !phases.air_octaves || depths == 1.0 {
            return sunlight;
        }
        self.vector("POWER", &[sunlight.into(), [depths; 3].into()], "Sun Through Air Of Octave")
    }

    /// The phase times `factor`.
    fn henyey_greenstein(&mut self, cosine: SocketRef, g: f64, factor: f64) -> SocketRef {
        let base = self.number("MULTIPLY_ADD", &[cosine.into(), (-2.0 * g).into(), (1.0 + g * g).into()], "");
        let power = self.number("POWER", &[base.into(), (-1.5).into()], "");
        self.number("MULTIPLY", &[power.into(), (factor * (1.0 - g * g) / (4.0 * PI)).into()], "Cloud Phase")
    }

    /// 1 where this side of the shell shows clouds, else 0.
    fn shown(&mut self, line: &SightLine, is_shadow: SocketRef) -> SocketRef {
        let hits = self.number("GREATER_THAN", &[1.0.into(), line.nearest.into()], "Hits Clouds");
        let geometry = self.add("ShaderNodeNewGeometry");
        let is_back = self.output(geometry, "Backfacing");
        let is_front = self.number("SUBTRACT", &[1.0.into(), is_back.into()], "");
        let counts = self.number("MAXIMUM", &[is_front.into(), is_shadow.into()], "");
        self.number("MULTIPLY", &[hits.into(), counts.into()], "Shows Clouds")
    }
}

#[cfg(test)]
mod tests;
