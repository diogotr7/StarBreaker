//! The low fog of a planet in the air in front of a camera inside it (WOR-5030): [`GroundFog`].
//!
//! A map of the whole body says how high the fog goes and how much of it there is. From its top down it gets thicker over a fixed length, and under
//! that it is even ([`Library::fog_at`]). The fog does four things, as in the game:
//!
//! - It scatters and absorbs light as the other parts of the air do, with a Mie phase of its own.
//! - The light that is scattered many times gets weaker under it: `exp(-sqrt(3 a (a + s))) / (1 + 0.75 s)`, with `a` what the fog over the place absorbs and `s` what it
//!   scatters, less the part that goes on forward ([`Builder::fog_over`]).
//! - It dims the sun. The game draws the fog into the map of the shadow of the clouds, so that is only so on a body with clouds, and the rule is that of a cloud
//!   ([`crate::planet_air_shadow`]): the two depths are one sum ([`Builder::fog_to_sun`]).
//! - For that reason the ground under it has less sun, and on some bodies another light of the sky ([`crate::planet_air_fog_sky`]).
//!
//! All places and directions are in the axes of the body here, because of the map. Lengths are in radii of the ground of the air.

use std::f64::consts::{LN_2, TAU};

use starbreaker_blend::node_tree::{NodeGroup, SocketRef, SocketValue};
use starbreaker_blend::PtrAlloc;

use crate::builder::{Builder, Operand};
use crate::layout::arrange;
use crate::library::Library;
use crate::planet_air_shadow::DEEPEST;
use crate::planet_clouds::extinction_to_sun;
use crate::surface::TextureFile;

/// The game takes no lower sun for the way through the fog: `GetGroundFogAndRainVolumeIrradianceMod` of its shaders.
pub(crate) const LOWEST_SUN: f64 = 0.05;

/// A part of the fog.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FogPart {
    /// How far under the top of the fog it has its full density.
    pub length: f64,
    /// How often the density doubles on that way.
    pub doublings: f64,
    /// At the full density, for each ground radius of the way.
    pub scatter: [f64; 3],
    pub extinction: [f64; 3],
}

/// The sun takes some of the fog away: by day `scale` of the amount. The change is where `cosine + bias` is 0, with the cosine between up and a sun that stands
/// `turn` of a turn further around the body.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FogLoss {
    pub scale: f64,
    pub slope: f64,
    pub bias: f64,
    pub turn: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroundFog<'a> {
    /// The global map, relative to the `.blend` file (`//...`): red is the height of the top, green the amount.
    pub map: &'a str,
    /// The height of the top where red is 0, and how much higher it is where red is 1.
    pub bottom: f64,
    pub height: f64,
    pub rayleigh: Option<FogPart>,
    pub mie: Option<FogPart>,
    pub mie_g: f64,
    pub loss: Option<FogLoss>,
    /// The body has clouds.
    pub dims_sun: bool,
    /// The fog changes the light of the sky on all that is under it: the game has its extended light pass for the body. The number is the tint of that light, which is in the
    /// light of the sky already ([`crate::AirInside::sky`]) and not in that of the sun.
    pub sky_tint: Option<[f64; 3]>,
    /// The addresses of three empties on the axes of the body, as in [`crate::GroundAir`]. Only what has the axes of the shell of the air reads them.
    pub sun_axes: [u64; 3],
    /// The axes of the body in those of the scene, for the placed objects.
    pub body_axes: [[f64; 3]; 3],
}

impl GroundFog<'_> {
    /// The parts, in the order of [`FogAt`].
    pub(crate) fn parts(&self) -> [Option<FogPart>; 2] {
        [self.rayleigh, self.mie]
    }
}

/// The fog at a place: for the Rayleigh and the Mie part the density, the full density that gives the same as all fog straight over the place, and how much denser the fog gets
/// for each length on the way straight down. Over the fog that is the number at its top.
#[derive(Clone, Copy)]
pub(crate) struct FogAt {
    pub(crate) density: [SocketRef; 2],
    pub(crate) column: [SocketRef; 2],
    pub(crate) growth: [SocketRef; 2],
    /// How far the place is under the top of the fog: under 0 over it.
    pub(crate) under_top: SocketRef,
}

/// What scatters light in the air at a place: how much, its phase to the sun, and its part of a light from all sides.
#[derive(Clone, Copy)]
pub(crate) struct Scatters {
    pub(crate) scatter: SocketRef,
    pub(crate) phase: Operand,
    pub(crate) even: Operand,
}

/// The light that air with fog in it scatters to the camera.
pub(crate) struct LightInFog {
    pub(crate) source: SocketRef,
    /// As [`Builder::scattered`], for what the shadow of the clouds changes.
    pub(crate) scattered: [SocketRef; 2],
}

impl Library {
    /// `height` is that of the place over the ground of the air, not under 0, and `loss_sun` is [`Builder::loss_sun`].
    pub(crate) fn fog_at(&mut self, builder: &mut Builder, fog: &GroundFog, place: SocketRef, height: SocketRef, loss_sun: Operand) -> FogAt {
        let group = self.fog_group(builder.ptrs, fog);
        let node = self.group_with(builder, group, "Ground Fog", [place.into(), height.into(), loss_sun]);
        FogAt { density: [(node, 0), (node, 1)], column: [(node, 2), (node, 3)], growth: [(node, 4), (node, 5)], under_top: (node, 6) }
    }

    fn fog_group(&mut self, ptrs: &mut PtrAlloc, fog: &GroundFog) -> usize {
        const NAME: &str = "SB Ground Fog";
        if let Some(group) = self.group(NAME) {
            return group;
        }
        let (vector, float) = (SocketValue::Vector([0.0; 3]), SocketValue::Float(0.0));
        let outputs = ["Rayleigh Density", "Mie Density", "Rayleigh Column", "Mie Column", "Rayleigh Growth", "Mie Growth", "Under Top"].map(|name| (name, float));
        let mut group = NodeGroup::new(ptrs, NAME, &[("Position", vector), ("Height", float), ("Loss Sun", vector)], &outputs);
        let input = group.input_node(ptrs, [0.0; 2]);
        let output = group.output_node(ptrs, [0.0; 2]);
        let mut builder = Builder { ptrs, tree: &mut group.tree };
        let [position, height, loss_sun] = std::array::from_fn(|index| (input, index));

        let up = builder.vector("NORMALIZE", &[position.into()], "Up");
        let uv = builder.map_uv_of(up);
        let map = self.planet_image(&mut builder, &TextureFile::data(fog.map.to_string()), uv, "Ground Fog Map", "REPEAT");
        let [top, mut amount, _] = builder.split("ShaderNodeSeparateColor", map);
        let top = builder.number("MULTIPLY_ADD", &[top.into(), fog.height.into(), fog.bottom.into()], "Top Of Fog");
        let under = builder.number("SUBTRACT", &[top.into(), height.into()], "Under Top");
        builder.link(under, (output, 6));
        if let Some(FogLoss { scale, slope, bias, .. }) = fog.loss {
            // scale * 2^-(2^(-slope (cosine + bias)))
            let cosine = builder.measure("DOT_PRODUCT", &[up.into(), loss_sun.into()], "");
            let night = builder.number("MULTIPLY_ADD", &[cosine.into(), (-slope * LN_2).into(), (-slope * bias * LN_2).into()], "");
            let night = builder.number("EXPONENT", &[night.into()], "");
            let day = builder.number("MULTIPLY", &[night.into(), (-LN_2).into()], "");
            let day = builder.number("EXPONENT", &[day.into()], "Day");
            amount = builder.clamped("MULTIPLY_ADD", &[day.into(), (-scale).into(), amount.into()], "Amount");
        }
        for (index, part) in fog.parts().into_iter().enumerate() {
            let Some(FogPart { length, doublings, .. }) = part else { continue };
            let (rate, share) = (doublings * LN_2, 1.0 / (doublings.exp2() - 1.0));
            // (2^(doublings * grown) - 1) / (2^doublings - 1), and its integral up to the top.
            let grown = builder.clamped("MULTIPLY", &[under.into(), (1.0 / length).into()], "");
            let density = builder.number("MULTIPLY", &[grown.into(), rate.into()], "");
            let power = builder.number("EXPONENT", &[density.into()], "");
            let density = builder.number("MULTIPLY_ADD", &[power.into(), share.into(), (-share).into()], "");
            let grows = builder.number("LESS_THAN", &[under.into(), length.into()], "");
            let growth = builder.number("MULTIPLY", &[power.into(), (share * rate / length).into()], "");
            let growth = builder.number("MULTIPLY", &[growth.into(), grows.into()], "");
            let deeper = builder.number("SUBTRACT", &[under.into(), length.into()], "");
            let deeper = builder.number("MAXIMUM", &[deeper.into(), 0.0.into()], "");
            let column = builder.number("MULTIPLY_ADD", &[grown.into(), (-share * length).into(), deeper.into()], "");
            let column = builder.number("MULTIPLY_ADD", &[density.into(), (length / rate).into(), column.into()], "");
            for (output_index, value) in [(index, density), (2 + index, column), (4 + index, growth)] {
                let value = builder.number("MULTIPLY", &[value.into(), amount.into()], outputs[output_index].0);
                builder.link(value, (output, output_index));
            }
        }
        arrange(&mut group.tree);
        self.insert(group, None)
    }
}

impl Builder<'_> {
    /// The sun of [`FogLoss`], in the axes of the body. Without a loss no node reads it.
    pub(crate) fn loss_sun(&mut self, fog: &GroundFog, to_sun: SocketRef) -> Operand {
        let Some(loss) = fog.loss else { return [0.0; 3].into() };
        let (sine, cosine) = (TAU * loss.turn).sin_cos();
        let node = self.labelled("ShaderNodeCombineXYZ", "Sun Of The Loss");
        for (index, axis) in [[cosine, -sine, 0.0], [sine, cosine, 0.0], [0.0, 0.0, 1.0]].into_iter().enumerate() {
            let part = self.measure("DOT_PRODUCT", &[to_sun.into(), axis.into()], "");
            self.link(part, (node, index));
        }
        (node, 0).into()
    }

    /// What the fog over a place leaves of the light that the air scatters many times, and of that light with no scatter in the fog.
    pub(crate) fn fog_over(&mut self, fog: &GroundFog, here: &FogAt) -> [Operand; 2] {
        let scattered = self.scattered_over(fog, here, 1.0 - fog.mie_g, "Scattered Aside Over Place");
        let even = self.vector("MULTIPLY_ADD", &[scattered.into(), [0.75; 3].into(), [1.0; 3].into()], "");
        let through = match self.absorbed_over(fog, here) {
            Some(absorbed) => {
                let depth = self.depth_of_even_light(absorbed, scattered);
                self.lets_through(depth, "Not Absorbed").into()
            }
            None => Operand::from([1.0; 3]),
        };
        [self.vector("DIVIDE", &[through, even.into()], "Many Under Fog").into(), through]
    }

    /// What the fog straight over a place scatters, with this share of its Mie part.
    pub(crate) fn scattered_over(&mut self, fog: &GroundFog, here: &FogAt, of_mie: f64, label: &str) -> SocketRef {
        let parts = fog.parts().into_iter().zip([1.0, of_mie]).zip(here.column);
        let parts: Vec<(Operand, Operand)> = parts.filter_map(|((part, share), column)| Some((part?.scatter.map(|scatter| scatter * share).into(), column.into()))).collect();
        self.sum_of(&parts, label)
    }

    /// What it absorbs. Only the Mie part does.
    pub(crate) fn absorbed_over(&mut self, fog: &GroundFog, here: &FogAt) -> Option<SocketRef> {
        let part = fog.mie?;
        let absorbs: [f64; 3] = std::array::from_fn(|channel| part.extinction[channel] - part.scatter[channel]);
        Some(self.scaled(absorbs.into(), here.column[1].into(), "Absorbed Over Place"))
    }

    /// The depth of a layer for light from all sides: `sqrt(3 a (a + s))`.
    pub(crate) fn depth_of_even_light(&mut self, absorbed: SocketRef, scattered: SocketRef) -> SocketRef {
        let both = self.vector("ADD", &[absorbed.into(), scattered.into()], "");
        let square = self.vector("MULTIPLY", &[absorbed.into(), both.into()], "");
        let square = self.scaled(square.into(), 3.0.into(), "");
        self.vector("POWER", &[square.into(), [0.5; 3].into()], "")
    }

    /// What `parts` scatter of the light of the sun, and of a light from all sides.
    pub(crate) fn scattered(&mut self, parts: &[Scatters]) -> [SocketRef; 2] {
        [|part: &Scatters| part.phase, |part: &Scatters| part.even].map(|factor| {
            let parts = parts.iter().map(|part| (part.scatter.into(), factor(part))).collect::<Vec<_>>();
            self.sum_of(&parts, "")
        })
    }

    /// The light from a place with fog, where `parts` are all that scatters: first the Rayleigh part of the air, which alone has the light of the night. The lights are
    /// the three of [`Library::light_inside`].
    pub(crate) fn light_in_fog(&mut self, fog: &GroundFog, here: &FogAt, parts: &[Scatters], [rayleigh, mie, many]: [SocketRef; 3], sun_height: SocketRef) -> LightInFog {
        let [direct, even] = self.scattered(parts);
        let [many_left, not_absorbed] = self.fog_over(fog, here);
        let night = self.vector("SUBTRACT", &[rayleigh.into(), mie.into()], "Light Of The Night");
        let (mut sun, mut from_all) = (mie, self.vector("MULTIPLY", &[many.into(), many_left], ""));
        if fog.dims_sun {
            let depth = self.fog_to_sun(fog, here, sun_height);
            let over_horizon = self.clamped("ADD", &[sun_height.into(), 0.0.into()], "Sun Over Horizon");
            let [lost, more] = self.under_clouds(depth, over_horizon);
            let more = self.scaled(not_absorbed, more.into(), "");
            from_all = self.vector("MULTIPLY_ADD", &[mie.into(), more.into(), from_all.into()], "Even Light");
            let left = self.number("ADD", &[lost.into(), 1.0.into()], "");
            sun = self.scaled(mie.into(), left.into(), "Sun Through Fog");
        }
        let source = self.scaled(night.into(), parts[0].phase, "");
        let source = self.vector("MULTIPLY", &[source.into(), parts[0].scatter.into()], "");
        let source = self.vector("MULTIPLY_ADD", &[even.into(), from_all.into(), source.into()], "");
        let source = self.vector("MULTIPLY_ADD", &[direct.into(), sun.into(), source.into()], "Scattered Light");
        LightInFog { source, scattered: [direct, self.vector("MULTIPLY", &[even.into(), not_absorbed], "")] }
    }

    /// The depth of the fog between a place and the sun, as one number for all colours.
    pub(crate) fn fog_to_sun(&mut self, fog: &GroundFog, here: &FogAt, sun_height: SocketRef) -> SocketRef {
        let mut depth = Operand::from(0.0);
        for (part, column) in fog.parts().into_iter().zip(here.column) {
            if let Some(part) = part {
                depth = self.number("MULTIPLY_ADD", &[column.into(), extinction_to_sun(part.extinction).into(), depth], "").into();
            }
        }
        let slant = self.number("MAXIMUM", &[sun_height.into(), LOWEST_SUN.into()], "");
        let depth = self.number("DIVIDE", &[depth, slant.into()], "");
        self.number("MINIMUM", &[depth.into(), DEEPEST.into()], "Fog To Sun")
    }

    /// The sum of vectors times numbers.
    pub(crate) fn sum_of(&mut self, parts: &[(Operand, Operand)], label: &str) -> SocketRef {
        let parts: Vec<SocketRef> = parts.iter().map(|(vector, factor)| self.scaled(*vector, *factor, "")).collect();
        let sum = parts.into_iter().reduce(|sum, part| self.vector("ADD", &[sum.into(), part.into()], label));
        sum.expect("a fog has a part")
    }
}

#[cfg(test)]
pub(crate) mod tests;
