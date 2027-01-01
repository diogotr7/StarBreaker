//! The colour of the ground of a tech v5 body: [`GroundV5::color_of`].
//!
//! Two global maps have the colour of the soil and of the rock. The game bends the soil map along the flow of the ground and with
//! noise, and mixes both by the kind of the ground. This is the colour of its far patches (`GetAlbedo_V5` from 512 m on): from close
//! by the game puts an image of the ground on the colours of [`GroundV5::under_images`].
//!
//! The game bakes the ground without its bare rock ([`GroundV5::baked_color`]) and lays the rock over it when it draws the picture.
//!
//! The rocks that stand on the ground have a colour from the same two maps ([`GroundV5::rock_tint`]), and what stands there reads
//! the plain colour of the soil ([`GroundV5::object_color`]).

use glam::{DVec2, DVec3};
use starbreaker_gfx::uimesh_look::linear_to_srgb;

use super::GroundV5;
use super::relief::{Shape, from_above, random};
use super::rock::{Rock, Soil};
use super::scatter::ScatterSite;
use super::settings::{RockSet, VARIANTS};

/// `vSnowAlbedo`.
pub(super) const SNOW: f64 = 0.84;
/// Degrees Celsius that a metre of height takes away.
const COLDER: f64 = 0.003;
/// `fSnowDitherTempRange` in degrees, and how far away the game takes the random number for it.
const SNOW_DITHER: f64 = 0.1;
const SNOW_CELL: DVec2 = DVec2::new(37.0, 113.0);
/// `BedrockGradientHeightScale`: images of the bands in the rock for a metre of height.
const BANDS: f64 = 0.0005;

type Rgb = DVec3;

/// The colours under the images of the ground at a point, linear RGB.
pub(super) struct Under {
    /// The ground without the rock in its images and without snow.
    pub bare: Rgb,
    /// The loose rock.
    pub stone: Rgb,
    /// The part of rock in the image of the ground.
    rock: f64,
}

impl Under {
    /// The ground with the rock in its images.
    pub fn baked(&self) -> Rgb {
        mix(self.bare, self.stone, self.rock)
    }
}

/// The kind of the ground at a point, for its colour.
struct Look {
    /// The part of soil against rock, 0 to 1.
    organic: f64,
    /// The part of rock in the image of the ground.
    rock: f64,
}

fn mix(from: Rgb, to: Rgb, part: f64) -> Rgb {
    from + (to - from) * part
}

fn part(value: f64) -> f64 {
    value.clamp(0.0, 1.0)
}

fn each(a: Rgb, b: Rgb, blend: impl Fn(f64, f64) -> f64) -> Rgb {
    DVec3::new(blend(a.x, b.x), blend(a.y, b.y), blend(a.z, b.z))
}

/// `OverlayBlend`.
fn overlay(a: f64, b: f64) -> f64 {
    if a < 0.5 { 2.0 * a * b } else { 2.0 * a + 2.0 * b - 2.0 * a * b - 1.0 }
}

/// `OverlayBlendApprox`.
fn overlay_approx(a: f64, b: f64) -> f64 {
    // The square root of the linear value of the middle grey of sRGB.
    let middle = ((0.5_f64 + 0.055) / 1.055).powf(2.4).sqrt();
    let (a, b) = (a.sqrt(), b.sqrt());
    let rest = 1.0 / (1.0 - middle);
    let mixed = if a < middle { a * b / middle } else { rest * (a + b - a * b) - (rest - 1.0) };
    mixed * mixed
}

/// Hue, saturation and lightness, as the shader works them out.
fn to_hsl(color: Rgb) -> DVec3 {
    let (high, low) = (color.max_element(), color.min_element());
    let range = high - low;
    let hue = if range < 1e-12 {
        0.0
    } else if high == color.x {
        ((color.y - color.z) / range).rem_euclid(6.0)
    } else if high == color.y {
        (color.z - color.x) / range + 2.0
    } else {
        (color.x - color.y) / range + 4.0
    };
    let light = high - range * 0.5;
    DVec3::new(hue / 6.0, range / (1.0 - (light * 2.0 - 1.0).abs() + 1e-10), light)
}

fn from_hsl(hsl: DVec3) -> Rgb {
    let hue = hsl.x * 6.0;
    let pure = DVec3::new(part((hue - 3.0).abs() - 1.0), part(2.0 - (hue - 2.0).abs()), part(2.0 - (hue - 4.0).abs()));
    (pure - 0.5) * (1.0 - (2.0 * hsl.z - 1.0).abs()) * hsl.y + hsl.z
}

/// `GetScreeLevel`: how much loose rock is on the ground, 0 to 1. `random` is 0 to 1 too.
pub(super) fn loose_rock(set: &RockSet, soil: &Soil, slope: f64, random: f64) -> f64 {
    // It lies near the bare rock, and not on steep ground.
    let dither = 0.1 * (random - 0.5);
    let bare = (1.0 - soil.mask / f64::from(set.scree_spread)).clamp(-0.25, 1.0);
    let loose = (bare + (2.0 * (soil.size - 0.1)).min(0.75)).min(1.0 - dither.abs());
    (1.0 - part(3.0 * (slope - 0.3))) * part(loose + dither)
}

/// `GetSoilVariant`: the place in the images of a soil, from the least rock to the most. The game takes the nearest image of the two around it.
pub(super) fn soil_image(soil: &Soil, slope: f64, [first, second]: [f64; 2]) -> f64 {
    let (local, middle) = (soil.local - 0.5, soil.middle - 0.5);
    let worn = part(((slope + part(0.3 * middle)).max(0.001)).sqrt() * 4.0);
    let worn = part(worn - local * 2.0 + middle * 3.0);
    let variant = (worn * 3.0 + 0.05 * (first - 0.5)).clamp(0.0, 2.0).floor();
    (2.0 * variant + part(second)).min((VARIANTS - 1) as f64)
}

/// The part of rock at `at` in a list of ground images: 0 is the first of them, 1 the second.
fn content(list: &[f32; VARIANTS], at: f64) -> f64 {
    let lower = at.floor().clamp(0.0, (VARIANTS - 2) as f64);
    let [from, to] = [lower as usize, lower as usize + 1].map(|index| f64::from(list[index]));
    from + (to - from) * part(at - lower)
}

/// The noise in the bands of the rock (`BedrockGradientNoise`), 0 to 1. Its random numbers have the 32 bits of the shader.
fn band_noise(uv: DVec2) -> f64 {
    let hash = |cell: DVec2| {
        let value = cell.x as f32 * 17.0 + cell.y as f32 * 171.0;
        let fract = |value: f32| value - value.floor();
        let x = fract(value * 0.159_154_94) * 2.0 + 1.0;
        f64::from(fract((x - x * x.abs()) * 105_430.97))
    };
    let octave = |at: DVec2| {
        let cell = at.floor();
        let inside = at - cell;
        let inside = inside * inside * (3.0 - 2.0 * inside);
        let row = |down: f64| {
            let [left, right] = [0.0, 1.0].map(|right| hash(cell + DVec2::new(right, down)));
            left + (right - left) * inside.x
        };
        let [top, bottom] = [0.0, 1.0].map(row);
        top + (bottom - top) * inside.y
    };
    let place = uv * 1500.0;
    (octave(place * 5.0) + octave(place * 9.99) * 0.5) / 1.5
}

impl GroundV5 {
    /// The colour that one sees, linear RGB. `normal` and `rock` are those of the same point.
    pub(super) fn color_of(&self, up: DVec3, shape: &Shape, soil: &Soil, normal: DVec3, rock: Rock, step: f64) -> Rgb {
        match rock {
            Rock::Shown { image, uv } => self.rock_color_of(up, shape, (image, uv), step),
            Rock::None | Rock::Covered => self.baked_color(up, shape, soil, normal, self.cell_number(up), step),
        }
    }

    /// The colour of a rock that stands on the ground (`SampleGeologyTint`): sRGB in 8 bits a channel, as the game keeps it for
    /// each rock. `site` is that of the point that spawned it, and `random` the random number of that point, 0 to 1.
    pub(in crate::planet) fn rock_tint(&self, site: &ScatterSite, random: f64) -> [u8; 3] {
        let [soil, rock] = self.plain_colors(site.color_place, 0.0);
        let set = &self.settings.rock_sets[site.rock_set];
        let share = part(f64::from(set.gradient_middle) + (random - 0.5) * f64::from(set.gradient_range));
        mix(soil, rock, share).to_array().map(|channel| (linear_to_srgb(channel as f32) * 255.0 + 0.5) as u8)
    }

    /// The colour of the soil for the material of an object that stands at `up`, linear RGB. The shader `Organic` reads the map at
    /// its level 1, and without the shift of the other colours. It reads it at each vertex.
    pub(in crate::planet) fn object_color(&self, up: DVec3) -> [f32; 3] {
        self.soil_color.read(self.mapping.spot(up).global, 1.0).map(|channel| channel as f32)
    }

    /// The plain colours of the soil and of the rock at a place of the global maps.
    fn plain_colors(&self, uv: [f64; 2], step: f64) -> [Rgb; 2] {
        [&self.soil_color, &self.rock_color].map(|map| DVec3::from(map.read_average(uv, step / self.global_texel(map.rows()))))
    }

    /// The colour of the ground under the layer of bare rock, linear RGB. `cell` is the number of the small cell of the point.
    pub(super) fn baked_color(&self, up: DVec3, shape: &Shape, soil: &Soil, normal: DVec3, cell: DVec2, step: f64) -> Rgb {
        if self.has_snow(shape, soil, cell, step) {
            return DVec3::splat(SNOW);
        }
        self.under_images(up, shape, soil, normal, cell, step).baked()
    }

    /// The colours that the images of the ground change.
    pub(super) fn under_images(&self, up: DVec3, shape: &Shape, soil: &Soil, normal: DVec3, cell: DVec2, step: f64) -> Under {
        let uv = self.color_place(shape);
        let [plain_soil, plain_rock] = self.plain_colors(uv, step);
        let look = self.look(shape, soil, 1.0 - normal.z, random(cell));
        let mut color = self.soil_color_of(up, shape, soil, uv, step);
        if shape.beach > 0.001 {
            color = beach(color, plain_rock, shape.beach, soil.local);
        }
        let set = &self.settings.rock_sets[self.rock_set(shape)];
        let stone = mix(plain_soil, plain_rock, set.gradient_middle.into());
        Under { bare: mix(stone, color, look.organic), stone, rock: look.rock }
    }

    /// `GetSnow`: the temperature of the place is under a limit that depends on the soil.
    pub(super) fn has_snow(&self, shape: &Shape, soil: &Soil, cell: DVec2, step: f64) -> bool {
        if self.settings.snow_group.is_none() || (self.has_sea && shape.height <= 0.0) || soil.mask <= -0.1 {
            return false;
        }
        let [_, warmth] = self.climate.read_average(self.color_place(shape), step / self.global_texel(self.climate.rows()));
        let [coldest, warmest] = self.settings.temperature_range.map(f64::from);
        let range = warmest - coldest;
        let height = (-shape.height.max(0.0) * COLDER / range).clamp(-1.0, 1.0);
        let warmth = part(warmth + height + f64::from(self.settings.sphere.tile_temperature) * (0.5 - soil.tile));
        let dither = (random(cell + SNOW_CELL)[0] - 0.5) * SNOW_DITHER;
        coldest + warmth * range + dither < 3.0 * (soil.local - 0.5) - 0.5 * soil.size
    }

    /// `GetSurfaceProperties`: how much soil and how much loose rock is on the ground.
    fn look(&self, shape: &Shape, soil: &Soil, slope: f64, [first, second]: [f64; 2]) -> Look {
        let set = &self.settings.rock_sets[self.rock_set(shape)];
        let loose = loose_rock(set, soil, slope, first);
        let variant = soil_image(soil, slope, [first, second]);
        let from_rocks = if loose > 0.0 { content(&set.rock_content, loose * (VARIANTS - 1) as f64) } else { 0.0 };

        let soils = &self.settings.soils;
        let from_soil = content(&self.settings.soil_sets[soils[soil.number % soils.len()].set].rock_content, variant);

        let size = part((soil.size - 0.2) / 0.6);
        let covered = part((soil.mask - 0.5) / f64::from(set.spread)) - 0.3 * size * size * (3.0 - 2.0 * size);
        Look { organic: 1.0 - part((1.0 - covered) * f64::from(set.bleed)), rock: from_rocks.max(from_soil) }
    }

    /// The soil map, bent along the flow of the ground and with noise, and changed by the amount of soil.
    fn soil_color_of(&self, up: DVec3, shape: &Shape, soil: &Soil, uv: [f64; 2], step: f64) -> Rgb {
        let uv = DVec2::from(uv);
        let pole_part = shape.base.spot.pole_part;
        let texels = |rows: usize| step / self.global_texel(rows);
        let noise = |scale: f64| {
            let read = |uv: DVec2| DVec2::from(self.noise.read_average((uv * scale).to_array(), texels(self.noise.rows()) * scale));
            read(uv).lerp(read(from_above(up)), pole_part) - 0.5
        };
        let (coarse, fine) = (noise(50.0), noise(150.0));
        let [flow_y, flow_x] = self.flow.read_average(uv.to_array(), texels(self.flow.rows()));
        let flow = DVec2::new(flow_x, flow_y);
        let more = soil.local - 0.75;
        let shift = (coarse.element_sum() + fine.element_sum()) * 0.0005 + more * 0.0025;
        let read = |along: f64| to_hsl(DVec3::from(self.soil_color.read_average((uv + flow * along + shift).to_array(), texels(self.soil_color.rows()))));

        let spread = (1..=4).map(|step| read(0.0015 * f64::from(step)) - coarse.x * 0.05 * DVec3::new(0.0, 1.0, 1.0)).sum::<DVec3>() / 4.0;
        let strength = more * f64::from(self.settings.colors.soil_variance);
        let spread = DVec3::new(part(spread.x + strength * 0.1), part(spread.y - strength * 0.25), part(spread.z + strength * 0.25) * 0.9 + 0.05);
        let bent = read(coarse.x * 0.001);
        let color = from_hsl(DVec3::new(spread.x.max(bent.x), spread.y.min(bent.y), spread.z.min(bent.z) * 1.1));

        let tile = DVec3::splat((soil.local - 0.25).max(0.0));
        let color = mix(color, each(color, tile, overlay), self.settings.colors.tile_soil_strength.into());
        let middle = (shape.middle[0] - 0.5) * f64::from(self.settings.colors.middle_strength) + 0.5;
        each(DVec3::splat(middle), color, overlay)
    }

    /// The colour of rock that shows (`ComputeTriplanarAlbedo`): bands by the height between the two colours of the maps.
    pub(super) fn rock_color_of(&self, up: DVec3, shape: &Shape, (image, place): (usize, [f64; 2]), step: f64) -> Rgb {
        let uv = self.color_place(shape);
        let [soil, rock] = self.plain_colors(uv, step);
        let index = self.rock_set(shape);
        let (set, colors) = (&self.settings.rock_sets[index], &self.settings.colors);
        let mask = &self.rock_images[index][image].mask;
        let repeats = step / self.repeat(up, self.settings.projection.scale.into());
        let [shift, light] = mask.read_average(place, repeats * mask.rows() as f64);
        let band = shape.height * BANDS + (band_noise(DVec2::from(uv)) - 0.5) * f64::from(colors.cliff_noise_shift) + (shift - 0.5) * f64::from(colors.cliff_mask_shift);
        let [band] = self.gradient.read_average([0.0, band], step * BANDS * self.gradient.rows() as f64);
        let share = part(f64::from(set.gradient_middle) + (part(band) * 2.0 - 1.0) * f64::from(set.gradient_range));
        each(DVec3::splat(light), mix(soil, rock, share), overlay_approx)
    }
}

/// The sand of a beach over the colour of its soil. The numbers are those of the shader.
fn beach(soil: Rgb, rock: Rgb, beach: f64, local_soil: f64) -> Rgb {
    let weights = DVec3::new(0.299, 0.587, 0.114);
    let lift = |from: f64, to: f64, at: f64| from + (to - from) * at;
    let whole = |color: Rgb| color.clamp(DVec3::ZERO, DVec3::ONE);

    let parent = mix(soil, rock, 0.45);
    let light = parent.dot(weights);
    let sand = whole(mix(parent, DVec3::splat(light), 0.5) * lift(1.2, 1.8, part(light) * part(light)));
    let sand_light = DVec3::splat(sand.dot(weights));
    let sand = whole(sand_light + (sand - sand_light) * lift(1.0, 1.35, part(light)));

    let near = part(beach / 8.0);
    // Eight bands that the water left, every second one lighter.
    let band = (part(1.0 - near + (local_soil - 0.5) * 0.03) * 8.0).floor();
    let tone = lift(0.7, 1.0, band / 7.0);
    let tone = part(if band as i64 % 2 == 1 { tone * 1.15 } else { tone });
    let shown = part(near / 0.05);
    mix(soil, sand, part(near * 1.6)) * lift(1.0, tone, shown * shown * (3.0 - 2.0 * shown))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colour_comes_back_from_hue_and_lightness() {
        for color in [[0.2, 0.5, 0.1], [0.7, 0.1, 0.3], [0.05, 0.06, 0.4], [0.3, 0.3, 0.3], [0.6, 0.6, 0.1]] {
            let color = DVec3::from(color);
            assert!((from_hsl(to_hsl(color)) - color).length() < 1e-6, "{color}");
        }
    }

    #[test]
    fn a_middle_grey_changes_no_colour() {
        let middle = ((0.5_f64 + 0.055) / 1.055).powf(2.4);
        for color in [0.02, 0.3, 0.9] {
            assert!((overlay(0.5, color) - color).abs() < 1e-12 && (overlay_approx(middle, color) - color).abs() < 1e-9);
        }
        assert!(overlay_approx(0.05, 0.3) < 0.3 && overlay_approx(0.6, 0.3) > 0.3);
    }

    #[test]
    fn the_part_of_rock_lies_between_two_images() {
        let list = [0.1, 0.2, 0.4, 0.6, 0.8];
        assert!([(0.0, 0.1), (0.5, 0.15), (3.5, 0.7), (4.0, 0.8), (4.8, 0.8)].iter().all(|(at, wanted)| (content(&list, *at) - wanted).abs() < 1e-6));
    }
}
