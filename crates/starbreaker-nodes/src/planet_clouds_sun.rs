//! How much cloud is between a point in the clouds and the sun, as nodes: [`Library::cloud_sun_depth`].
//!
//! The game keeps the sunlight along each ray of the sun in a map ([`CloudSunMap`]), as only 4 cosine waves over the way from the first cloud of the ray to the
//! ground or to the last cloud. So the light is smeared along the ray, and **a cloud behind a point darkens that point too**. With a low sun that is a large part: the exact
//! depth lets 1.2 to 1.4 times the light of the game through at 6 degrees (WOR-5097). The export contract has the rule ("Clouds as a volume").
//!
//! The nodes make the 4 waves for each point with one running sum, with no map:
//!
//! 1. [`STEPS_BEHIND`] steps behind the point, away from the sun. They give the end of the waves, and their clouds are kept.
//! 2. [`STEPS_BEFORE`] steps from the top of the layer to the point. The first one with cloud is the start of the waves. Then the kept ones.
//! 3. The value of the waves near the point, a little nearer to the sun, and a few real steps over that last part ([`NearSteps`]).
//!
//! The sum. `m` is the mean light in a part of the ray, and `F(x)` the sum of the waves from their start to the part `x` of their length, for the place where they are read. The
//! waves then have the value sum(`m` × (`F` at the end of the part − `F` at its start)). The same sum with the parts of the other factor is sum(`F` at the start × (`m` before − `m`)) + the
//! last `m`. So a step needs one `F`, and steps before the first cloud add nothing, whatever the start of the waves is.
//!
//! Lengths are kilometres of the game.

use std::f64::consts::{E, PI};

use starbreaker_blend::node_tree::{NodeGroup, SocketRef, SocketValue};

use crate::builder::{Builder, Operand};
use crate::layout::arrange;
use crate::library::Library;
use crate::planet_clouds::extinction_to_sun;
use crate::planet_clouds_density::{group_inputs, CloudView};
use crate::planet_clouds_volume::CloudVolume;

/// The steps from the sun to the point and behind it. Chosen, not game data.
const STEPS_BEFORE: usize = 32;
const STEPS_BEHIND: usize = 8;
/// The steps get longer with the distance from the point, by these powers. Chosen, not game data (WOR-5097).
const GROWTH_BEFORE: f64 = 1.75;
const GROWTH_BEHIND: f64 = 1.25;
/// The binary logarithm of the length between two pixels, for the noise of these steps. Chosen, not game data: with it the same rule in fine steps gives the numbers in the map of the game (WOR-5097).
const LEVEL: f64 = 1.0;
/// The game reads the map with the waves 0 to 3: `maxNumCoefficientsToEval` in `CreateCloudShadowMapLookupParams` of the shader `PlanetVolumetricClouds`.
const WAVES: usize = 3;
/// The waves fade in over this part of their length: `ReconstructionFadeInRange` of the shader `PlanetVolumetricCloudsShadows`.
const FADE_IN: f64 = 0.01;

/// How the game keeps the sunlight in the clouds. The names are those of `volCloudParams.Shadows`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CloudSunMap {
    /// `OpticalDensityWeight`: the map has the light of the depth divided by that.
    pub weight: f64,
    /// The most depth that the map gives: −ln(`FullShadowTransmittanceThreshold`).
    pub deepest: f64,
    /// The waves end at the ground, if the ray meets it: the low fog counts as cloud there. Without fog they end at the last cloud.
    pub to_ground: bool,
    /// `LocalShadows`, where they are on.
    pub near: Option<NearSteps>,
}

/// The real steps near the point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NearSteps {
    pub count: u32,
    /// `TotalDistance`: the map is read that much nearer to the sun.
    pub length: f64,
    /// `Nonlinearity`: the edges are at 2^(this × part) − 1, as a part of the last one.
    pub growth: f64,
}

impl NearSteps {
    /// The distance of each edge from the point.
    fn edges(&self) -> Vec<f64> {
        let place = |part: f64| (self.growth * part).exp2() - 1.0;
        (0..=self.count).map(|index| self.length * place(f64::from(index) / f64::from(self.count)) / place(1.0)).collect()
    }
}

/// What the running sum keeps, in the order of the sockets of [`PART_INPUTS`]: the depth up to here, the mean light of the last part, and the sum.
type Sum = [Operand; 3];
const PART_INPUTS: [&str; 8] = ["Start Of Part", "Depth Of Part", "First Cloud", "End Of Waves", "Read At", "Depth", "Light", "Sum"];
const PART_OUTPUTS: [&str; 4] = ["Depth", "Light", "Sum", "Place In Waves"];

/// The edges of `count` steps from 0 to 1, each longer than the one before.
fn edges(count: usize, growth: f64) -> impl Iterator<Item = [f64; 2]> {
    (0..count).map(move |index| [index, index + 1].map(|edge| (edge as f64 / count as f64).powf(growth)))
}

/// A socket that is ready only after `before`. It adds nothing, see [`Builder::after`].
fn held(builder: &mut Builder, before: impl Into<Operand>, value: impl Into<Operand>) -> SocketRef {
    builder.number("MULTIPLY_ADD", &[before.into(), 0.0.into(), value.into()], "Starts After")
}

impl Library {
    /// The depth of the clouds between `position` and the sun, as the game has it: with the extinction in it. Each step has its point at the part `jitter` of its length.
    pub(crate) fn cloud_sun_depth(&mut self, builder: &mut Builder, clouds: &CloudVolume, [position, to_sun, level, jitter]: [SocketRef; 4], view: CloudView) -> SocketRef {
        let group = self.sun_depth_group(builder, clouds);
        let inputs = [position, to_sun, level, jitter].map(Operand::from).into_iter().chain(view.operands());
        (self.group_with(builder, group, "Cloud To Sun", inputs), 0)
    }

    fn sun_depth_group(&mut self, outer: &mut Builder, clouds: &CloudVolume) -> usize {
        const NAME: &str = "SB Cloud To Sun";
        if let Some(group) = self.group(NAME) {
            return group;
        }
        let part = self.part_of_waves(outer, clouds.sun_map.weight);
        let inputs = group_inputs(&["Position", "To Sun", "Level", "Jitter"], &["Position", "To Sun"]);
        let mut group = NodeGroup::new(outer.ptrs, NAME, &inputs, &[("Depth", SocketValue::Float(0.0))]);
        let input = group.input_node(outer.ptrs, [0.0; 2]);
        let output = group.output_node(outer.ptrs, [0.0; 2]);
        let mut builder = Builder { ptrs: &mut *outer.ptrs, tree: &mut group.tree };
        let [position, to_sun, level, jitter] = std::array::from_fn(|index| (input, index));
        let view = CloudView::of_group(input, 4);
        let (map, extinction) = (&clouds.sun_map, extinction_to_sun(clouds.extinction));
        let ray = builder.sun_ray(clouds, position, to_sun);
        // The density at a length from the point, under 0 behind it, times the extinction.
        let cloud = |library: &mut Self, builder: &mut Builder, way: SocketRef, level: Operand| {
            let place = builder.scaled(to_sun.into(), way.into(), "");
            let place = builder.vector("ADD", &[position.into(), place.into()], "");
            let [density, _] = library.cloud_density(builder, &clouds.density, place, level, view);
            builder.number("MULTIPLY", &[density.into(), extinction.into()], "Extinction")
        };

        // The end of the last step behind the point with cloud, half a step after its point, as a part of the way through the layer.
        let mut last = Operand::from(0.0);
        let mut behind = Vec::with_capacity(STEPS_BEHIND);
        for [from, to] in edges(STEPS_BEHIND, GROWTH_BEHIND) {
            let jitter = builder.after(last, jitter);
            let place = builder.number("MULTIPLY_ADD", &[jitter.into(), (to - from).into(), from.into()], "");
            let way = builder.number("MULTIPLY", &[place.into(), ray.behind.into()], "");
            let way = builder.number("MULTIPLY", &[way.into(), (-1.0).into()], "Way Behind");
            let extinction = cloud(self, &mut builder, way, LEVEL.into());
            let size = builder.number("MULTIPLY", &[extinction.into(), (to - from).into()], "");
            behind.push((from, builder.number("MULTIPLY", &[size.into(), ray.behind.into()], "Depth Behind")));
            let end = builder.clamped("ADD", &[place.into(), ((to - from) / 2.0).into()], "");
            let has_cloud = builder.number("GREATER_THAN", &[extinction.into(), 0.0.into()], "");
            last = builder.between(last, end, has_cloud, "Last Cloud").into();
        }
        let mut end = builder.number("MULTIPLY", &[last, ray.behind.into()], "");
        if map.to_ground {
            end = builder.between(end, ray.ground, ray.meets_ground, "");
        }
        // Places on the ray count from the top of the layer.
        let end = builder.number("ADD", &[end.into(), ray.before.into()], "End Of Waves");
        let near = map.near.map_or(0.0, |near| near.length);
        let read_at = builder.number("SUBTRACT", &[ray.before.into(), near.into()], "Read At");

        let mut first = Operand::from(0.0);
        let mut sum: Sum = [0.0.into(), 1.0.into(), 0.0.into()];
        // The steps get shorter to the point.
        let steps: Vec<_> = edges(STEPS_BEFORE, GROWTH_BEFORE).map(|[near, far]| [1.0 - far, 1.0 - near]).collect();
        for [from, to] in steps.into_iter().rev() {
            let before = if matches!(sum[2], Operand::Socket(_)) { sum[2] } else { end.into() };
            let [jitter, length] = [jitter, ray.before].map(|value| held(&mut builder, before, value));
            let place = builder.number("MULTIPLY_ADD", &[jitter.into(), (from - to).into(), (1.0 - from).into()], "");
            let way = builder.number("MULTIPLY", &[place.into(), length.into()], "Way Before");
            let extinction = cloud(self, &mut builder, way, LEVEL.into());
            let size = builder.number("MULTIPLY", &[extinction.into(), (to - from).into()], "");
            let size = builder.number("MULTIPLY", &[size.into(), length.into()], "Depth Before");
            // Half a step before the point of the first step with cloud.
            let start = builder.clamped("MULTIPLY_ADD", &[jitter.into(), (to - from).into(), (from - (to - from) / 2.0).into()], "");
            let start = builder.number("MULTIPLY", &[start.into(), length.into()], "");
            let [has_cloud, had_cloud] = [extinction.into(), sum[0]].map(|depth| builder.number("GREATER_THAN", &[depth, 0.0.into()], ""));
            let is_first = builder.clamped("SUBTRACT", &[has_cloud.into(), had_cloud.into()], "Is First Cloud");
            first = builder.between(first, start, is_first, "First Cloud").into();
            let place = builder.number("MULTIPLY", &[length.into(), from.into()], "");
            sum = self.add_part(&mut builder, part, [place.into(), size.into(), first, end.into(), read_at.into()], sum).0;
        }
        // Waves that start behind the point have no shade for it.
        let is_shaded = builder.number("GREATER_THAN", &[sum[0], 0.0.into()], "Has Cloud Before");
        for (from, size) in behind {
            let length = held(&mut builder, sum[2], ray.behind);
            let place = builder.number("MULTIPLY_ADD", &[length.into(), from.into(), ray.before.into()], "");
            sum = self.add_part(&mut builder, part, [place.into(), size.into(), first, end.into(), read_at.into()], sum).0;
        }
        // From the last step to the end of the waves there is no cloud.
        let place = builder.number("ADD", &[ray.before.into(), ray.behind.into()], "");
        let ([_, light, sum], place) = self.add_part(&mut builder, part, [place.into(), 0.0.into(), first, end.into(), read_at.into()], sum);
        let taken = builder.number("ADD", &[sum, light], "");
        let taken = builder.number("SUBTRACT", &[taken.into(), 1.0.into()], "");
        let fade = builder.clamped("MULTIPLY", &[place.into(), (1.0 / FADE_IN).into()], "");
        let fade = builder.number("MULTIPLY", &[fade.into(), is_shaded.into()], "");
        let light = builder.number("MULTIPLY_ADD", &[taken.into(), fade.into(), 1.0.into()], "");
        let light = builder.number("MINIMUM", &[light.into(), 1.0.into()], "");
        let light = builder.number("MAXIMUM", &[light.into(), (-map.deepest / map.weight).exp().into()], "Light In Waves");
        let depth = builder.number("LOGARITHM", &[light.into(), E.into()], "");
        let mut depth = builder.number("MULTIPLY", &[depth.into(), (-map.weight).into()], "Depth In Waves");

        for edges in map.near.map(|near| near.edges()).unwrap_or_default().windows(2) {
            let way = held(&mut builder, depth, (edges[0] + edges[1]) / 2.0);
            let extinction = cloud(self, &mut builder, way, level.into());
            depth = builder.number("MULTIPLY_ADD", &[extinction.into(), (edges[1] - edges[0]).into(), depth.into()], "Depth");
        }
        builder.link(depth, (output, 0));
        arrange(&mut group.tree);
        self.insert(group, None)
    }

    /// Adds a part of the ray to the sum. `own` are the inputs of [`PART_INPUTS`] before the sum. Also gives where the waves are read, as a part of their length.
    fn add_part(&self, builder: &mut Builder, group: usize, own: [Operand; 5], sum: Sum) -> (Sum, SocketRef) {
        let node = self.group_with(builder, group, "Part Of Waves", own.into_iter().chain(sum));
        (std::array::from_fn(|index| (node, index).into()), (node, 3))
    }

    /// The group that adds one part of the ray to the sum of the waves.
    fn part_of_waves(&mut self, outer: &mut Builder, weight: f64) -> usize {
        const NAME: &str = "SB Cloud Sun Waves";
        if let Some(group) = self.group(NAME) {
            return group;
        }
        let float = SocketValue::Float(0.0);
        let mut group = NodeGroup::new(outer.ptrs, NAME, &PART_INPUTS.map(|name| (name, float)), &PART_OUTPUTS.map(|name| (name, float)));
        let input = group.input_node(outer.ptrs, [0.0; 2]);
        let output = group.output_node(outer.ptrs, [0.0; 2]);
        let mut builder = Builder { ptrs: &mut *outer.ptrs, tree: &mut group.tree };
        let [start, size, first, end, read_at, depth, light, sum] = std::array::from_fn(|index| (input, index));

        let length = builder.number("SUBTRACT", &[end.into(), first.into()], "");
        let [start, read_at] = [(start, "Start In Waves"), (read_at, "Place In Waves")].map(|(place, label)| {
            let place = builder.number("SUBTRACT", &[place.into(), first.into()], "");
            builder.clamped("DIVIDE", &[place.into(), length.into()], label)
        });
        // x + 2 × sum of cos(k pi n) sin(k pi x) / (k pi)
        let mut waves = start;
        for wave in 1..=WAVES {
            let turn = PI * wave as f64;
            let [cosine, sine] = [("COSINE", read_at), ("SINE", start)].map(|(operation, place)| {
                let angle = builder.number("MULTIPLY", &[place.into(), turn.into()], "");
                builder.number(operation, &[angle.into()], "")
            });
            let both = builder.number("MULTIPLY", &[cosine.into(), sine.into()], "");
            waves = builder.number("MULTIPLY_ADD", &[both.into(), (2.0 / turn).into(), waves.into()], "Waves To Start");
        }
        let middle = builder.number("MULTIPLY_ADD", &[size.into(), 0.5.into(), depth.into()], "");
        let power = builder.number("MULTIPLY", &[middle.into(), (-1.0 / weight).into()], "");
        let mean = builder.number("EXPONENT", &[power.into()], "Light Of Part");
        let less = builder.number("SUBTRACT", &[light.into(), mean.into()], "");
        let sum = builder.number("MULTIPLY_ADD", &[less.into(), waves.into(), sum.into()], "Sum After");
        let depth = builder.number("ADD", &[depth.into(), size.into()], "Depth After");
        for (index, value) in [depth, mean, sum, read_at].into_iter().enumerate() {
            builder.link(value, (output, index));
        }
        arrange(&mut group.tree);
        self.insert(group, None)
    }
}

/// The ray of the sun through a point in the layer. Lengths from that point.
struct SunRay {
    /// To the top of the layer towards the sun.
    before: SocketRef,
    /// Through the layer on the other side: to its bottom if the ray meets the ground, and if not to its top, maybe with a piece under the layer between.
    behind: SocketRef,
    /// 1 if the ray meets the ground behind the point, and the way to it.
    meets_ground: SocketRef,
    ground: SocketRef,
}

impl Builder<'_> {
    fn sun_ray(&mut self, clouds: &CloudVolume, position: SocketRef, to_sun: SocketRef) -> SunRay {
        let along = self.measure("DOT_PRODUCT", &[position.into(), to_sun.into()], "Along");
        let radius = self.measure("LENGTH", &[position.into()], "Radius");
        let [bottom, top] = clouds.density.layer;
        // The square of half the way through each sphere.
        let [ground, bottom, top] = [clouds.density.ground, bottom, top].map(|sphere| {
            // Not the difference of two squares: a 32-bit number has no room for them.
            let [less, more] = ["SUBTRACT", "ADD"].map(|operation| self.number(operation, &[radius.into(), sphere.into()], ""));
            let over = self.number("MULTIPLY", &[less.into(), more.into()], "");
            let square = self.number("MULTIPLY", &[along.into(), along.into()], "");
            self.number("SUBTRACT", &[square.into(), over.into()], "")
        });
        let [to_ground, to_bottom, to_top] = [ground, bottom, top].map(|square| self.number("SQRT", &[square.into()], ""));
        // A planet between the point and the sun is not behind the point.
        let [is_met, is_behind] = [ground, along].map(|length| self.number("GREATER_THAN", &[length.into(), 0.0.into()], ""));
        let meets_ground = self.number("MULTIPLY", &[is_met.into(), is_behind.into()], "Meets Ground");
        let before = self.number("SUBTRACT", &[to_top.into(), along.into()], "Way To Sun");
        let out = self.number("ADD", &[along.into(), to_top.into()], "");
        let down = self.number("SUBTRACT", &[along.into(), to_bottom.into()], "");
        let behind = self.between(out, down, meets_ground, "Way Behind Point");
        let ground = self.number("SUBTRACT", &[along.into(), to_ground.into()], "Way To Ground");
        SunRay { before, behind, meets_ground, ground }
    }
}

#[cfg(test)]
mod tests;
