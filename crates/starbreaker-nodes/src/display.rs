//! The display of the game as a compositor tree: [`Library::display_tree`].
//!
//! The game measures the light of its picture, exposes the picture, gives bright and dark places an exposure of their own, puts the
//! result through a colour chart and bends the bright end of the scale (`docs/game-tone-map-and-exposure.md`). The group
//! [`GAME_DISPLAY`] does these steps in that order. What comes out is linear, and the view transform `Standard` of the scene gives it the
//! sRGB scale of a screen. Both the constants and the rules are those of the shaders of the game.
//!
//! The tree of the scene has one Switch node. Off, it shows the picture through AgX, the display of a new Blender file: an AgX node, and after it a
//! node that takes back what the view transform `Standard` will do. The switch is there so that nobody has to change a setting of the scene too.
//!
//! Lengths are in pixels of the picture. The compositor of Blender 5.1 has no node for the brightest pixel ([`Builder::brightest_part`]).

use starbreaker_blend::node_tree::{DriverVariable, NodeGroup, SocketRef, SocketValue, TreeKind};
use starbreaker_blend::PtrAlloc;

use crate::builder::{default_name, Builder, Constant, Operand, Setting};
use crate::layout::arrange;
use crate::library::{ImageKind, Library};
use crate::mesh_object::Follower;
use crate::planet::LINEAR;

/// The group with the display of the game, the tree of the scene and its switch.
pub const GAME_DISPLAY: &str = "Game Display";
pub const DISPLAY_TREE: &str = "Display";
pub const DISPLAY_SWITCH: &str = "Game Display or AgX";

/// The luminance of the meter and of the local exposure.
const LUMINANCE: [f64; 3] = [0.2126, 0.7152, 0.0722];
/// The grey that the meter wants to have in the middle.
const GREY: f64 = 0.18;
/// The meter counts a dark pixel as `2^DARKEST`, and no pixel that is `STOPS` stops darker than the brightest one.
const DARKEST: f64 = -14.0;
const STOPS: f64 = 10.0;
/// How many stops the light on the ground can move the exposure away from that of the picture, darker and brighter.
const FROM_PICTURE: [f64; 2] = [-1.5, 1.0];
/// From the log2 of a light to the exposure value (EV) of the game: `3 + log2(1000)`.
const TO_EV: f64 = 3.0 + 9.965_784_284_662_087;
/// The exposure compensation in stops at 0 EV, and the slopes up to each EV. The last one has no end.
const COMPENSATION: f64 = -4.0;
const COMPENSATION_SLOPES: [(f64, Option<f64>); 4] = [(0.25, Some(4.0)), (0.5, Some(8.0)), (0.125, Some(12.0)), (0.25, None)];
const EXPOSURES: [f64; 2] = [1e-4, 20.0];
/// The width of the blur of the local exposure, as a part of the height of the picture, and how the Blur node counts it: it
/// reaches three times as far.
const BLUR: f64 = 3.0 * 24.0 / 1080.0;
/// Colours on a side of the chart, and the light and the stops that it covers.
const SIDE: f64 = 32.0;
const CHART_LIGHT: f64 = 25.0;
const CHART_STOPS: f64 = 13.5;

/// What the display of a scene needs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Display<'a> {
    /// The colour chart, relative to the `.blend` file: 32 slices of 32 x 32 side by side, linear. Red goes to the right and green goes down.
    pub chart: &'a str,
    /// The mean luminance of the light at the place, in the unit of the picture: the other half of the meter.
    pub light_on_ground: f64,
    /// The same for each place of the sun lamp, from the lowest sun to the highest.
    pub by_sun: &'a [SunStep],
}

/// The light on the ground for a sun lamp of the strength 1 at one height. With `(x, y, height)` as the way to the sun, of the length 1, it is the sum of
/// the `parts` times 1, `x`, `y`, `x * x - y * y` and `2 * x * y`. Between two steps each part goes along a straight line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SunStep {
    pub height: f64,
    pub parts: [f64; 5],
}

/// The custom properties of the sun lamp with the parts of its [`SunStep`], and their paths.
const LAMP_PARTS: [(&str, &str); 5] = [
    ("meter_light", "[\"meter_light\"]"), ("meter_light_x", "[\"meter_light_x\"]"), ("meter_light_y", "[\"meter_light_y\"]"),
    ("meter_light_xx_yy", "[\"meter_light_xx_yy\"]"), ("meter_light_xy", "[\"meter_light_xy\"]"),
];
/// The way to the sun in the matrix of the lamp: a lamp shines along its -Z.
const LAMP_WAY: [&str; 3] = ["matrix_world[2][0]", "matrix_world[2][1]", "matrix_world[2][2]"];

/// What the sun lamp of the scene needs, so that the light on the ground of [`Library::display_tree`] follows it.
pub fn lamp_followers(by_sun: &[SunStep]) -> Vec<Follower> {
    let curve = |part: usize| by_sun.iter().map(|step| [step.height, step.parts[part]].map(|value| value as f32)).collect();
    LAMP_PARTS.iter().enumerate().map(|(part, (name, path))| Follower { name, path, follows: LAMP_WAY[2], curve: curve(part) }).collect()
}

impl Library {
    /// The compositor tree of the scene at the address `scene`, with the display of the game on. `lamp` is the sun lamp, an object with the
    /// [`lamp_followers`]; without one the light on the ground stays as it is. Gives the address of the tree.
    pub fn display_tree(&mut self, ptrs: &mut PtrAlloc, scene: u64, lamp: Option<u64>, display: &Display) -> u64 {
        let game = self.game_display(ptrs, display.chart);
        let color = SocketValue::Color([0.0, 0.0, 0.0, 1.0]);
        let mut group = NodeGroup::new(ptrs, DISPLAY_TREE, &[], &[("Image", color)]);
        group.kind = TreeKind::Compositor;
        let end = group.output_node(ptrs, [0.0; 2]);
        let mut builder = Builder { ptrs: &mut *ptrs, tree: &mut group.tree };
        let render = builder.add("CompositorNodeRLayers");
        builder.tree.node_mut(render).id_ptr = scene;
        let image = builder.output(render, "Image");

        let shown = builder.tree.group_node(builder.ptrs, default_name("CompositorNodeGroup"), &self.groups[game], [0.0; 2]);
        builder.tree.node_mut(shown).label = GAME_DISPLAY.into();
        builder.link(image, (shown, 0));
        builder.set_input((shown, 1), Constant::Float(display.light_on_ground));
        if let Some(lamp) = lamp {
            // No function in the expression, so it also runs with scripts off.
            let [a, b, c, d, e] = LAMP_PARTS.map(|(_, path)| path);
            let variables = [("a", a), ("b", b), ("c", c), ("d", d), ("e", e), ("x", LAMP_WAY[0]), ("y", LAMP_WAY[1]), ("strength", "data.energy")]
                .map(|(name, path)| DriverVariable { name: name.into(), object: Some(lamp), data_path: path.into(), fallback: None });
            builder.tree.drive_input(builder.ptrs, (shown, 1), "(a + b * x + c * y + d * (x * x - y * y) + e * 2 * x * y) * strength", variables.into());
        }

        let agx = builder.view_transform(image, "AgX", false);
        let agx = builder.view_transform(agx, "Standard", true);
        let switch = builder.labelled("CompositorNodeSwitch", DISPLAY_SWITCH);
        let [on, without, with] = ["Switch", "Off", "On"].map(|name| builder.input(switch, name));
        builder.tree.set_input(on, SocketValue::Bool(true)).expect("the switch is a yes or no");
        builder.link(agx, without);
        builder.link((shown, 0), with);
        builder.link((switch, 0), (end, 0));
        arrange(&mut group.tree);
        self.mark_used(&group.tree);
        let index = self.insert(group, None);
        let ptr = self.groups[index].ptr();
        self.used.insert(ptr);
        ptr
    }

    /// The group [`GAME_DISPLAY`] with the chart of the file `chart`.
    fn game_display(&mut self, ptrs: &mut PtrAlloc, chart: &str) -> usize {
        let chart = self.image_file(ptrs, chart, LINEAR, ImageKind::Stored);
        let color = SocketValue::Color([0.0, 0.0, 0.0, 1.0]);
        let inputs = [("Image", color), ("Light On Ground", SocketValue::Float(1.0))];
        let mut group = NodeGroup::new(ptrs, GAME_DISPLAY, &inputs, &[("Image", color)]);
        group.kind = TreeKind::Compositor;
        let start = group.input_node(ptrs, [0.0; 2]);
        let end = group.output_node(ptrs, [0.0; 2]);
        let mut builder = Builder { ptrs, tree: &mut group.tree };
        let image = (start, 0);
        let luminance = builder.luminance(image, "Luminance");
        let exposure = builder.exposure(luminance, (start, 1));
        let exposed = builder.local_exposure(image, luminance, exposure);
        let graded = builder.graded(exposed, chart);
        let shown = builder.shoulder(graded);
        builder.link(shown, (end, 0));
        arrange(&mut group.tree);
        self.insert(group, None)
    }
}

impl Builder<'_> {
    /// The picture as the view transform `view` shows it, or `inverted` the picture that the transform shows so.
    fn view_transform(&mut self, image: SocketRef, view: &str, inverted: bool) -> SocketRef {
        let node = self.labelled("CompositorNodeConvertToDisplay", &format!("{view}{}", if inverted { " Taken Back" } else { "" }));
        self.tree.node_mut(node).storage_mut().expect("the node has view settings").text("view_settings.view_transform", view);
        let invert = self.input(node, "Invert");
        self.tree.set_input(invert, SocketValue::Bool(inverted)).expect("a yes or no");
        self.link(image, (node, 0));
        (node, 0)
    }

    fn luminance(&mut self, color: SocketRef, label: &str) -> SocketRef {
        let node = self.vector_math("DOT_PRODUCT", 2, label);
        self.use_sockets(node, &[0, 1], &[1]);
        self.link(color, (node, 0));
        self.set_input((node, 1), Constant::Vector(LUMINANCE));
        (node, 1)
    }

    fn lesser(&mut self, a: impl Into<Operand>, b: impl Into<Operand>) -> SocketRef {
        self.number("MINIMUM", &[a.into(), b.into()], "")
    }

    fn greater(&mut self, a: impl Into<Operand>, b: impl Into<Operand>) -> SocketRef {
        self.number("MAXIMUM", &[a.into(), b.into()], "")
    }

    fn within(&mut self, value: SocketRef, low: f64, high: f64) -> SocketRef {
        let value = self.greater(value, low);
        self.lesser(value, high)
    }

    fn log2(&mut self, value: SocketRef, label: &str) -> SocketRef {
        self.number("LOGARITHM", &[value.into(), 2.0.into()], label)
    }

    /// The factor on the picture, the same for all pixels: half of the meter is the picture, the other half the light on the ground.
    fn exposure(&mut self, luminance: SocketRef, light_on_ground: SocketRef) -> SocketRef {
        let darkest = DARKEST.exp2();
        let light = self.greater(luminance, darkest);
        let light = self.log2(light, "Light Of Pixel");
        let counted = self.brightest_part(light);
        let counted_light = self.number("MULTIPLY", &[light.into(), counted.into()], "");
        let [sum, count] = [(counted_light, "Counted Light"), (counted, "Counted Pixels")].map(|(value, label)| self.levels(value, label)[0]);
        let picture = self.number("DIVIDE", &[sum.into(), count.into()], "Light Of Picture");

        let ground = self.number("MULTIPLY", &[light_on_ground.into(), GREY.into()], "");
        let ground = self.greater(ground, darkest);
        let ground = self.log2(ground, "Light On Ground");
        let both = self.number("ADD", &[picture.into(), ground.into()], "");
        let middle = self.number("MULTIPLY", &[both.into(), 0.5.into()], "");
        let [low, high] = FROM_PICTURE.map(|stops| self.number("ADD", &[picture.into(), stops.into()], ""));
        let middle = self.greater(middle, low);
        let metered = self.number("MINIMUM", &[middle.into(), high.into()], "Metered Light");

        let ev = self.number("ADD", &[metered.into(), TO_EV.into()], "EV");
        let mut compensation: Operand = COMPENSATION.into();
        let mut start = None;
        for (slope, end) in COMPENSATION_SLOPES {
            let mut part = ev;
            if let Some(start) = start {
                part = self.greater(part, start);
            }
            if let Some(end) = end {
                part = self.lesser(part, end);
            }
            let part = self.number("SUBTRACT", &[part.into(), start.unwrap_or(0.0).into()], "");
            compensation = self.number("MULTIPLY_ADD", &[part.into(), slope.into(), compensation], "Compensation").into();
            start = end;
        }
        let stops = self.number("SUBTRACT", &[compensation, metered.into()], "");
        let factor = self.number("POWER", &[2.0.into(), stops.into()], "");
        let factor = self.number("MULTIPLY", &[factor.into(), GREY.into()], "");
        let factor = self.within(factor, EXPOSURES[0], EXPOSURES[1]);
        self.tree.node_mut(factor.0).label = "Exposure".into();
        factor
    }

    /// 1 for a pixel that is less than [`STOPS`] stops darker than the brightest one, else 0. `light` is the log2 of the pixels. A Normalize node gives
    /// `(light - least) / (most - least)`, and the two deviations say how many stops that division was.
    fn brightest_part(&mut self, light: SocketRef) -> SocketRef {
        let normalize = self.labelled("CompositorNodeNormalize", "From Darkest To Brightest");
        self.link(light, (normalize, 0));
        let [[_, stops], [_, part]] = [(light, "Light"), ((normalize, 0), "Normalized Light")].map(|(value, label)| self.levels(value, label));
        let range = self.number("DIVIDE", &[stops.into(), part.into()], "Stops In Picture");
        let under = self.number("SUBTRACT", &[1.0.into(), (normalize, 0).into()], "");
        let under = self.number("MULTIPLY", &[under.into(), range.into()], "Stops Under Brightest");
        self.number("LESS_THAN", &[under.into(), STOPS.into()], "Is Counted")
    }

    /// The mean and the standard deviation of a number over the picture.
    fn levels(&mut self, value: SocketRef, label: &str) -> [SocketRef; 2] {
        let node = self.labelled("CompositorNodeLevels", label);
        self.link(value, (node, 0));
        ["Mean", "Standard Deviation"].map(|name| self.output(node, name))
    }

    /// The exposed picture. A pixel in a bright place gets less exposure, a pixel that is brighter than its place gets some more light, and a darker
    /// one gets some of the light around it.
    fn local_exposure(&mut self, image: SocketRef, luminance: SocketRef, exposure: SocketRef) -> SocketRef {
        let info = self.add("CompositorNodeImageInfo");
        self.link(image, (info, 0));
        let size = self.output(info, "Dimensions");
        let [_, height, _] = self.split("ShaderNodeSeparateXYZ", size);
        let width = self.number("MULTIPLY", &[height.into(), BLUR.into()], "Blur Width");
        let width = self.combine(width, width, "");
        let blur = self.labelled("CompositorNodeBlur", "Light Around");
        self.link(image, (blur, 0));
        let size = self.input(blur, "Size");
        self.link(width, size);
        let around = (blur, 0);
        let light_around = self.luminance(around, "Luminance Around");

        let difference = self.number("SUBTRACT", &[light_around.into(), luminance.into()], "");
        let sum = self.number("ADD", &[light_around.into(), luminance.into()], "");
        let sum = self.greater(sum, 1e-4);
        let contrast = self.number("DIVIDE", &[difference.into(), sum.into()], "Contrast To Place");
        let darker = self.within(contrast, 0.0, 1.0);
        let from_place = self.number("MULTIPLY", &[darker.into(), 0.1.into()], "");
        let way = self.vector("SUBTRACT", &[around.into(), image.into()], "");
        let way = self.scaled(way.into(), from_place.into(), "");
        let color = self.vector("ADD", &[image.into(), way.into()], "With Light Around");

        let brighter = self.number("MULTIPLY", &[contrast.into(), (-1.0).into()], "");
        let brighter = self.within(brighter, 0.0, 1.0);
        let over = self.number("SUBTRACT", &[luminance.into(), light_around.into()], "");
        let light = self.greater(luminance, 1e-4);
        let over = self.number("DIVIDE", &[over.into(), light.into()], "");
        let more = self.number("MULTIPLY_ADD", &[brighter.into(), over.into(), 1.0.into()], "");
        let more = self.greater(more, 0.0);

        let place = self.number("MULTIPLY", &[light_around.into(), exposure.into()], "");
        let place = self.greater(place, 1e-4);
        let place = self.number("DIVIDE", &[place.into(), GREY.into()], "");
        let place = self.log2(place, "");
        let bright = self.greater(place, 0.0);
        self.tree.node_mut(bright.0).label = "Stops Over Grey".into();
        let less = self.number("MULTIPLY", &[bright.into(), (-0.3).into()], "");
        let rest = self.number("SUBTRACT", &[1.0.into(), darker.into()], "");
        let less = self.number("MULTIPLY", &[less.into(), rest.into()], "");
        let less = self.number("POWER", &[2.0.into(), less.into()], "");
        let factor = self.number("MULTIPLY", &[exposure.into(), less.into()], "");
        let factor = self.number("MULTIPLY", &[factor.into(), more.into()], "Exposure Of Place");
        self.scaled(color.into(), factor.into(), "Exposed")
    }

    /// The colour of the chart, between its 8 nearest entries. A Map UV node mixes the 4 of one slice.
    fn graded(&mut self, color: SocketRef, chart: u64) -> SocketRef {
        let places = self.split("ShaderNodeSeparateXYZ", color).map(|channel| {
            let light = self.number("DIVIDE", &[channel.into(), CHART_LIGHT.into()], "");
            let light = self.within(light, 0.0, 1.0);
            let light = self.number("ADD", &[light.into(), (-CHART_STOPS).exp2().into()], "");
            let stops = self.log2(light, "");
            let place = self.number("MULTIPLY_ADD", &[stops.into(), ((SIDE - 1.0) / CHART_STOPS).into(), (SIDE - 1.0).into()], "");
            self.within(place, 0.0, SIDE - 1.0)
        });
        let [red, green, blue] = places;
        let slice = self.number("FLOOR", &[blue.into()], "");
        let slice = self.lesser(slice, SIDE - 2.0);
        let part = self.number("SUBTRACT", &[blue.into(), slice.into()], "");
        // The centre of a texel is at half a texel, and the rows go down while V goes up.
        let v = self.number("MULTIPLY_ADD", &[green.into(), (-1.0 / SIDE).into(), ((SIDE - 0.5) / SIDE).into()], "Chart V");
        let [first, second] = [(0.0, "Chart"), (1.0, "Chart, Next Slice")].map(|(next, label)| {
            let texel = self.number("MULTIPLY_ADD", &[slice.into(), SIDE.into(), red.into()], "");
            let u = self.number("MULTIPLY_ADD", &[texel.into(), (1.0 / (SIDE * SIDE)).into(), ((next * SIDE + 0.5) / (SIDE * SIDE)).into()], "");
            let uv = self.combine(u, v, label);
            // The third part is the opacity of the texel.
            self.set_input((uv.0, 2), Constant::Float(1.0));
            let image = self.add("CompositorNodeImage");
            self.tree.node_mut(image).id_ptr = chart;
            let node = self.labelled("CompositorNodeMapUV", label);
            let [from, place] = ["Image", "UV"].map(|name| self.input(node, name));
            let texels = self.output(image, "Image");
            self.link(texels, from);
            self.link(uv, place);
            (node, 0)
        });
        let way = self.vector("SUBTRACT", &[second.into(), first.into()], "");
        let way = self.scaled(way.into(), part.into(), "");
        self.vector("ADD", &[first.into(), way.into()], "Graded")
    }

    /// The curve `HuePreservingShoulder` for a screen of 80 nits: straight up to one half, then it bends to 1. The colour goes towards white on the way,
    /// and a warm or a cold colour does it at another speed in red and in green.
    fn shoulder(&mut self, color: SocketRef) -> SocketRef {
        let channels = self.split("ShaderNodeSeparateXYZ", color);
        let [red, green, blue] = channels;
        let most = self.greater(red, green);
        let most = self.greater(most, blue);
        let most = self.greater(most, 1e-6);
        let hue = channels.map(|channel| self.number("DIVIDE", &[channel.into(), most.into()], "Hue"));

        let over = self.number("MULTIPLY_ADD", &[most.into(), (-2.0).into(), 1.0.into()], "");
        let bent = self.number("EXPONENT", &[over.into()], "");
        let bent = self.number("MULTIPLY_ADD", &[bent.into(), (-0.5).into(), 1.0.into()], "Bent");
        let is_bent = self.number("GREATER_THAN", &[most.into(), 0.5.into()], "");
        let value = self.between(most, bent, is_bent, "Value");

        let warm = self.greater(hue[0], hue[1]);
        let blue_times_3 = self.number("MULTIPLY", &[hue[2].into(), 3.0.into()], "");
        let warm = self.number("SUBTRACT", &[warm.into(), blue_times_3.into()], "");
        let warm = self.within(warm, 0.0, 1.0);
        let red_times_3 = self.number("MULTIPLY", &[hue[0].into(), 3.0.into()], "");
        let cold = self.greater(red_times_3, hue[1]);
        let cold = self.number("SUBTRACT", &[hue[2].into(), cold.into()], "");
        let cold = self.within(cold, 0.0, 1.0);

        let sum = self.number("ADD", &[red.into(), green.into()], "");
        let sum = self.number("ADD", &[sum.into(), blue.into()], "");
        let mean = self.number("DIVIDE", &[sum.into(), 3.0.into()], "");
        let mean = self.greater(mean, 0.0);
        let half = self.number("ADD", &[mean.into(), 0.8.into()], "");
        let to_white = self.number("DIVIDE", &[mean.into(), half.into()], "To White");

        let node = self.labelled("ShaderNodeCombineXYZ", "On Screen");
        // The speed of the channel, the one of a warm colour and the one of a cold colour.
        for (channel, [plain, in_warm, in_cold]) in [[3.0, 2.0, 5.0], [3.0, 2.2, 2.0], [3.0, 3.0, 3.0]].into_iter().enumerate() {
            let mut speed: Operand = plain.into();
            if channel < 2 {
                let of_warm = self.between(speed, in_warm, warm, "");
                speed = self.between(of_warm, in_cold, cold, "").into();
            }
            let white = self.number("POWER", &[to_white.into(), speed], "");
            let mixed = self.between(hue[channel], 1.0, white, "");
            let shown = self.number("MULTIPLY", &[mixed.into(), value.into()], "");
            self.set(shown.0, "use_clamp", Setting::Bool(true));
            self.link(shown, (node, channel));
        }
        (node, 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::planet::tests::{assert_near, Picture, Reader};
    use starbreaker_blend::node_tree::{Node, NodeTree};

    const CHART: &str = "//../../Data/x/c.chart.exr";

    fn library() -> Library {
        let mut library = Library::default();
        library.display_tree(&mut PtrAlloc::new(0x1000), 0x77, Some(0x88), &Display { chart: CHART, light_on_ground: 9.0, by_sun: &[] });
        library
    }

    /// A chart that is the function `grade` of the light.
    fn chart(grade: impl Fn([f64; 3]) -> [f64; 3]) -> Picture {
        let light = |index: usize| 25.0 * ((13.5 * index as f64 / 31.0 - 13.5).exp2() - (-13.5f64).exp2());
        let texels = (0..32).flat_map(|green| (0..1024).map(move |x| [x % 32, green, x / 32])).map(|place| grade(place.map(light))).collect();
        Picture { size: [1024, 32], texels }
    }

    /// The group on a picture with some pixels: what its nodes that need the whole picture give comes from here.
    struct Shown<'a> {
        tree: &'a NodeTree,
        pixels: &'a [[f64; 3]],
        around: [f64; 3],
        ground: f64,
        chart: &'a Picture,
    }

    impl Shown<'_> {
        /// The input `index` of the node `label` for each pixel, with these nodes of the whole picture known.
        fn inputs(&self, label: &str, index: usize, known: &[(&str, Vec<[f64; 3]>)]) -> Vec<[f64; 3]> {
            let pictures = [("Chart", self.chart), ("Chart, Next Slice", self.chart)];
            (0..self.pixels.len()).map(|pixel| {
                let values: Vec<_> = known.iter().map(|(label, values)| (*label, values[pixel])).chain([("Light Around", self.around)]).collect();
                let mut reader = Reader::of_body(self.tree, [0.0; 3], &pictures);
                reader.instance = &values;
                reader.group_inputs = vec![self.pixels[pixel], [self.ground; 3]];
                reader.input(reader.node(label), index)
            }).collect()
        }

        fn known(&self) -> Vec<(&'static str, Vec<[f64; 3]>)> {
            let mut known: Vec<(&'static str, Vec<[f64; 3]>)> = Vec::new();
            let count = self.pixels.len() as f64;
            let numbers = |known: &[(&str, Vec<[f64; 3]>)], label| self.inputs(label, 0, known).iter().map(|value| value[0]).collect::<Vec<_>>();
            let light = numbers(&known, "From Darkest To Brightest");
            let (least, most) = light.iter().fold((f64::MAX, f64::MIN), |(least, most), value| (least.min(*value), most.max(*value)));
            known.push(("From Darkest To Brightest", light.iter().map(|value| [if most > least { (value - least) / (most - least) } else { 0.0 }; 3]).collect()));
            for label in ["Light", "Normalized Light", "Counted Light", "Counted Pixels"] {
                let values = numbers(&known, label);
                let mean = values.iter().sum::<f64>() / count;
                let deviation = (values.iter().map(|value| (value - mean).powi(2)).sum::<f64>() / count).sqrt();
                known.push((label, vec![[mean, deviation, f64::NAN]; values.len()]));
            }
            known
        }

        fn exposure(&self) -> f64 {
            let known = self.known();
            let factor = self.inputs("Exposure Of Place", 0, &known)[0][0];
            // The factor has the exposure of the place in it; with no light around there is none.
            assert_eq!(self.around, [0.0; 3]);
            factor
        }

        /// The linear picture on the screen.
        fn picture(&self) -> Vec<[f64; 3]> {
            let end = self.tree.nodes().iter().position(|node| node.idname() == "NodeGroupOutput").unwrap();
            let (from, _) = self.tree.source((end, 0)).unwrap();
            let label = self.tree.node_ref(from).label.to_string();
            let known = self.known();
            let channels: [Vec<[f64; 3]>; 3] = std::array::from_fn(|channel| self.inputs(&label, channel, &known));
            (0..self.pixels.len()).map(|pixel| std::array::from_fn(|channel| channels[channel][pixel][0])).collect()
        }
    }

    fn game(library: &Library) -> &NodeTree {
        &library.groups.iter().find(|group| group.name() == GAME_DISPLAY).unwrap().tree
    }

    /// The exposure rule of the game by hand, for the mean log2 of the picture and the light on the ground.
    fn exposure_by_hand(picture: f64, ground: f64) -> f64 {
        let metered = ((picture + (0.18 * ground).log2()) / 2.0).clamp(picture - 1.5, picture + 1.0);
        let ev = metered + 3.0 + 1000f64.log2();
        let points = [(0.0, -4.0), (4.0, -3.0), (8.0, -1.0), (12.0, -0.5), (16.0, 0.5)];
        let pair = points.windows(2).find(|pair| ev < pair[1].0).unwrap_or(&points[3..]);
        let compensation = pair[0].1 + (ev - pair[0].0) * (pair[1].1 - pair[0].1) / (pair[1].0 - pair[0].0);
        (0.18 * (compensation - metered).exp2()).clamp(1e-4, 20.0)
    }

    #[test]
    fn the_meter_is_the_rule_of_the_game() {
        let (library, plain) = (library(), chart(|light| light));
        let exposure = |pixels: &[[f64; 3]], ground| Shown { tree: game(&library), pixels, around: [0.0; 3], ground, chart: &plain }.exposure();
        let near = |got: f64, wanted: f64| assert!((got / wanted - 1.0).abs() < 1e-5, "{got} {wanted}");
        // Ground of each EV range, and a light on the ground that is too far from the picture on both sides.
        for (light, ground) in [(0.001, 0.005), (0.02, 0.1), (0.5, 3.0), (4.0, 20.0), (0.5, 500.0), (4.0, 0.01), (1e-5, 1e-9)] {
            near(exposure(&[[light; 3]; 2], ground), exposure_by_hand(f64::max(light, 2f64.powi(-14)).log2(), ground));
        }
        // 2^3, 2^-1, 2^-6.9 and the black sky, which is more than 10 stops under the first.
        let pixels = [3.0, -1.0, -6.9, -20.0].map(|stops: f64| [stops.exp2(); 3]);
        near(exposure(&pixels, 9.0), exposure_by_hand((3.0 - 1.0 - 6.9) / 3.0, 9.0));
        // The `AdaptedState` of two frames of the game, on `nyx1` and on `stanton4`: log2 of the picture, log2 of the light on the ground and the exposure.
        for (picture, ground, wanted) in [(0.792_807_5, 1.053_775, 0.093_108_19), (-1.727_937, -3.777_077_7, 0.734_730_9)] {
            let got = exposure(&[[f64::exp2(picture); 3]; 2], f64::exp2(ground) / 0.18);
            assert!((got / wanted - 1.0).abs() < 1e-4, "{got} {wanted}");
        }
    }

    /// The curve by hand, for a colour with no warm or cold hue.
    fn shoulder(color: [f64; 3]) -> [f64; 3] {
        let most = color.into_iter().fold(1e-6, f64::max);
        let value = if most < 0.5 { most } else { 0.5 + 0.5 * (1.0 - (-2.0 * (most - 0.5)).exp()) };
        let mean = color.iter().sum::<f64>() / 3.0;
        let white = (mean / (mean + 0.8)).powi(3);
        color.map(|channel| (value * (channel / most + (1.0 - channel / most) * white)).clamp(0.0, 1.0))
    }

    #[test]
    fn a_flat_picture_goes_through_exposure_chart_and_curve() {
        let library = library();
        // Another factor on each channel shows a channel that is in the place of another.
        let graded_chart = chart(|[red, green, blue]| [red * 0.8, green, blue * 0.6]);
        let color = [0.4, 0.5, 0.45];
        let shown = Shown { tree: game(&library), pixels: &[color; 2], around: color, ground: 2.0, chart: &graded_chart };
        let light: f64 = color.iter().zip(LUMINANCE).map(|(channel, weight)| channel * weight).sum();
        let exposure = exposure_by_hand(light.log2(), 2.0);
        let over = (light * exposure / 0.18).log2().max(0.0);
        let exposed = color.map(|channel| channel * exposure * (-0.3 * over).exp2());
        // Straight between two entries of the chart.
        let graded = |channel: f64| {
            let place = 31.0 * (1.0 + (channel / 25.0 + (-13.5f64).exp2()).log2() / 13.5);
            let entry = |index: f64| 25.0 * ((13.5 * index / 31.0 - 13.5).exp2() - (-13.5f64).exp2());
            entry(place.floor()) + (entry(place.floor() + 1.0) - entry(place.floor())) * place.fract()
        };
        let [red, green, blue] = exposed.map(graded);
        let wanted = shoulder([red * 0.8, green, blue * 0.6]);
        let got = shown.picture()[0];
        // The nodes have 32-bit constants, and the chart multiplies their rounding by 31.
        assert!(got.iter().zip(wanted).all(|(got, wanted)| (got - wanted).abs() < 1e-5), "{got:?} {wanted:?}");
    }

    #[test]
    fn a_pixel_takes_light_from_its_place_or_keeps_its_own() {
        let (library, plain) = (library(), chart(|light| light));
        let factor = |around: f64| {
            let shown = Shown { tree: game(&library), pixels: &[[0.5; 3]; 2], around: [around; 3], ground: 2.0, chart: &plain };
            let known = shown.known();
            // The colour before the exposure, and the exposure of the place.
            let color = shown.inputs("Exposed", 0, &known)[0][0];
            (color, shown.inputs("Exposed", 3, &known)[0][0])
        };
        let exposure = exposure_by_hand(-1.0, 2.0);
        // A place that is 3 times as bright: contrast 0.5, and its stops over grey count half.
        let (color, place) = factor(1.5);
        let over = (1.5 * exposure / 0.18).log2().max(0.0);
        assert!((color - (0.5 + 1.0 * 0.05)).abs() < 1e-6, "{color}");
        assert!((place / (exposure * (-0.3 * over * 0.5).exp2()) - 1.0).abs() < 1e-5, "{place}");
        // A black place: the pixel gets twice the light.
        let (color, place) = factor(0.0);
        assert!((color - 0.5).abs() < 1e-6 && (place / (2.0 * exposure) - 1.0).abs() < 1e-5, "{color} {place}");
    }

    #[test]
    fn a_colour_goes_to_white_at_the_speed_of_its_hue() {
        let (library, plain) = (library(), chart(|light| light));
        let tree = game(&library);
        // What the chart gives is known here, so the curve has exact numbers.
        let on_screen = |color: [f64; 3]| {
            let one = Picture::one(color);
            let pictures = [("Chart", &one), ("Chart, Next Slice", &one)];
            let shown = Shown { tree, pixels: &[[0.5; 3]; 2], around: [0.5; 3], ground: 2.0, chart: &plain };
            let values: Vec<_> = shown.known().into_iter().map(|(label, values)| (label, values[0])).chain([("Light Around", [0.5; 3])]).collect();
            let mut reader = Reader::of_body(tree, [0.0; 3], &pictures);
            reader.instance = &values;
            reader.group_inputs = vec![[0.5; 3], [2.0; 3]];
            let node = reader.node("On Screen");
            [0, 1, 2].map(|channel| reader.input(node, channel)[0])
        };
        assert_near(on_screen([0.2, 0.3, 0.25]), shoulder([0.2, 0.3, 0.25]));
        assert_near(on_screen([3.0, 2.5, 2.0]), shoulder([3.0, 2.5, 2.0]));
        // Full red is warm: red goes at speed 2 and green at 2.2. Full blue is cold: 5 and 2.
        let (value, white) = (0.5 + 0.5 * (1.0 - (-3.0f64).exp()), (2.0 / 3.0) / (2.0 / 3.0 + 0.8));
        let at = |speed: f64| value * f64::powf(white, speed);
        assert_near(on_screen([2.0, 0.0, 0.0]), [value, at(2.2), at(3.0)]);
        assert_near(on_screen([0.0, 0.0, 2.0]), [at(5.0), at(2.0), value]);
    }

    #[test]
    fn the_scene_has_one_switch_between_the_two_displays() {
        let library = library();
        let tree = &library.groups.iter().find(|group| group.name() == DISPLAY_TREE).unwrap().tree;
        let by = |label: &str| tree.nodes().iter().position(|node| node.label == label).unwrap();
        let switch = by(DISPLAY_SWITCH);
        let value = |node: usize, index: usize| tree.node_ref(node).inputs().nth(index).unwrap().value;
        assert_eq!(value(switch, 0), SocketValue::Bool(true), "the display of the game");
        let (game, standard, agx) = (by(GAME_DISPLAY), by("Standard Taken Back"), by("AgX"));
        assert_eq!([1, 2].map(|index| tree.source((switch, index)).unwrap()), [(standard, 0), (game, 0)]);
        assert_eq!(tree.source((standard, 0)), Some((agx, 0)));
        assert_eq!([agx, standard].map(|node| value(node, 1)), [SocketValue::Bool(false), SocketValue::Bool(true)]);
        let view = |node: &Node| node.storage().unwrap().text_value("view_settings.view_transform").to_owned();
        assert_eq!([agx, standard].map(|node| view(tree.node_ref(node))), ["AgX", "Standard"]);
        let render = tree.source((agx, 0)).unwrap();
        assert_eq!((tree.source((game, 0)), tree.node_ref(render.0).id_ptr), (Some(render), 0x77));
        assert_eq!(value(game, 1), SocketValue::Float(9.0));
        assert_eq!((library.groups().count(), library.images().next().unwrap().path.as_str()), (2, CHART));
    }
}
