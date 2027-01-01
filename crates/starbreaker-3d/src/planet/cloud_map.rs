//! The clouds of a body as one flat layer: [`CloudMap::of`].
//!
//! From orbit the noise in the clouds is almost even, and what counts is how much cloud is over a place. So the
//! exporter goes straight down through the cloud layer at each texel of a longitude and latitude map and keeps three
//! sums, that the nodes turn into light (`starbreaker_nodes`, `planet_clouds.rs`):
//!
//! - the density times the length of the way,
//! - the absorption at the edge of the clouds times the length,
//! - the occlusion of the light of the sky, as it is seen from above.
//!
//! What the cloud around a point takes from the forward light needs the density there. The mean over the body stands for
//! it: on microTech the light of the clouds is the same within 0.5 % with one number for each texel (WOR-4770).
//!
//! The layer has two heights, both means over the body with the opacity as weight: where the cloud is, and where
//! the light that leaves it comes from. The first is the radius of the layer, the second says how much air is above it.

use std::f64::consts::{PI, TAU};

use glam::DVec3;
use rayon::prelude::*;
use starbreaker_nodes::extinction_to_sun;

use super::air::GAME_RADIUS;
use super::clouds::{CloudEdge, CloudRule, Map};

/// The steps through the layer.
const STEPS: usize = 32;
/// `DensityThreshold`: the game skips a thinner cloud.
const THINNEST: f64 = 1e-4;

/// The clouds without their depth.
#[derive(Debug)]
pub(super) struct CloudMap {
    pub size: [usize; 2],
    /// Density and edge absorption in kilometres of the game, and occlusion, row by row from the north.
    pub sums: Vec<[f32; 3]>,
    /// The colour of the clouds at the same places, for a body with a tint gradient.
    pub tints: Option<Vec<[f32; 3]>>,
    /// The part of the forward light that the cloud around a point lets through.
    pub forward_through: [f64; 3],
    /// In radii of the body.
    pub radius: f64,
    pub seen_radius: f64,
}

/// What is in the layer straight below a point.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Column {
    density: f64,
    edge: f64,
    occlusion: f64,
    /// How much light the column takes from straight above, for the mean of the three colours.
    opacity: f64,
    /// Mean heights over the ground: of the density, and of the light that leaves it.
    height: f64,
    seen_height: f64,
    /// The light of a sun straight above that leaves the column with one scatter, and the same after the cloud around each point.
    forward: f64,
    forward_through: DVec3,
}

/// The direction of a place on a map.
fn up_at([u, v]: [f64; 2]) -> DVec3 {
    let (turn, latitude) = (TAU * (u - 0.5), PI * (0.5 - v));
    DVec3::new(-turn.cos() * latitude.cos(), -turn.sin() * latitude.cos(), latitude.sin())
}

/// The length between two texels of a map with this size, on a sphere with this radius.
pub(super) fn texel_length([width, height]: [usize; 2], radius: f64) -> f64 {
    radius * (TAU / width as f64 * PI / height as f64).sqrt()
}

fn column(rule: &CloudRule, uv: [f64; 2], extinctions: DVec3) -> Column {
    let [extinction, to_sun] = [extinctions.element_sum() / 3.0, extinction_to_sun(extinctions.to_array())];
    let (place, up) = (rule.place(uv), up_at(uv));
    let [bottom, top] = rule.layer;
    let step = (top - bottom) / STEPS as f64;
    let (mut sum, mut through) = (Column::default(), 1.0);
    for index in 0..STEPS {
        let radius = top - (index as f64 + 0.5) * step;
        let [density, occlusion] = rule.density(&place, up, radius);
        if density < THINNEST {
            continue;
        }
        let edge = edge(&rule.clouds.scattering.edge, density, occlusion, sum.density * to_sun);
        let taken = through * -(-(extinction * density + edge) * step).exp_m1();
        through -= taken;
        let forward = taken * (-sum.density * to_sun).exp();
        sum.forward += forward;
        sum.forward_through += forward * (-(extinctions * density + edge) * rule.local_length).exp();
        sum.density += density * step;
        sum.edge += edge * step;
        sum.occlusion += taken * occlusion;
        sum.height += density * step * (radius - GAME_RADIUS);
        sum.seen_height += taken * (radius - GAME_RADIUS);
    }
    sum.opacity = 1.0 - through;
    if sum.density == 0.0 {
        // It is mixed with the texels beside it.
        return Column { occlusion: 1.0, ..sum };
    }
    Column { occlusion: sum.occlusion / sum.opacity, height: sum.height / sum.density, seen_height: sum.seen_height / sum.opacity, ..sum }
}

/// The absorption per kilometre that thin cloud has on top. `depth` is the cloud above it: the way to a sun in the zenith.
fn edge(edge: &CloudEdge, density: f64, occlusion: f64, depth: f64) -> f64 {
    let [amplitude, ramp, density_falloff, depth_falloff, influence] =
        [edge.amplitude, edge.density_ramp, edge.density_falloff, edge.depth_falloff, edge.occlusion].map(f64::from);
    amplitude
        * (density * ramp + 1.0 - ramp).clamp(0.0, 1.0)
        * (-(density_falloff * density + depth_falloff * depth)).exp()
        * (occlusion * influence + 1.0 - influence).clamp(0.0, 1.0)
}

impl CloudMap {
    /// The map with the texels of the property map. `tint` is the tint gradient with linear colours: its first row counts.
    pub(super) fn of(rule: &CloudRule, tint: Option<&Map>) -> Result<Self, String> {
        let [scatter, extinction] = rule.clouds.scattering.coefficients()?;
        if scatter.min_element() <= 0.0 || extinction.min_element() <= 0.0 {
            return Err(format!("the clouds scatter {scatter} and take {extinction}"));
        }
        let size = rule.property.size;
        let [width, height] = size;
        let uv = |texel: usize| [(texel % width) as f64 + 0.5, (texel / width) as f64 + 0.5];
        let uv = |texel: usize| std::array::from_fn(|axis| uv(texel)[axis] / size[axis] as f64);
        let columns: Vec<Column> = (0..width * height).into_par_iter().map(|texel| column(rule, uv(texel), extinction)).collect();

        let (mut weights, mut place, mut seen, mut forward, mut forward_through) = (0.0, 0.0, 0.0, 0.0, DVec3::ZERO);
        for (texel, column) in columns.iter().enumerate() {
            let area = (PI * (0.5 - uv(texel)[1])).cos();
            forward += area * column.forward;
            forward_through += area * column.forward_through;
            let weight = column.opacity * area;
            weights += weight;
            place += weight * column.height;
            seen += weight * column.seen_height;
        }
        if weights == 0.0 {
            return Err("the clouds are on, and there is no cloud on the body".into());
        }
        let color = |texel: usize| tint.map(|tint| tint.at([rule.place(uv(texel)).tint, 0.0]));
        let tints = (0..columns.len()).into_par_iter().map(|texel| color(texel).map(|[red, green, blue, _]| [red, green, blue].map(|channel| channel as f32)));
        Ok(Self {
            size,
            tints: tints.collect(),
            sums: columns.iter().map(|column| [column.density, column.edge, column.occlusion].map(|sum| sum as f32)).collect(),
            forward_through: (forward_through / forward).to_array(),
            radius: 1.0 + place / weights / GAME_RADIUS,
            seen_radius: 1.0 + seen / weights / GAME_RADIUS,
        })
    }

    /// The part of the body that the clouds hide from straight above, for the mean of the three colours.
    pub(super) fn cover(&self, extinction: f64) -> f64 {
        let [width, height] = self.size;
        let rows = self.sums.chunks_exact(width).enumerate().map(|(row, sums)| {
            let area = (PI * (0.5 - (row as f64 + 0.5) / height as f64)).cos();
            let hidden: f64 = sums.iter().map(|[density, edge, _]| -(-(extinction * f64::from(*density) + f64::from(*edge))).exp_m1()).sum();
            [area * hidden / width as f64, area]
        });
        let [hidden, area] = rows.fold([0.0; 2], |sum, row| [sum[0] + row[0], sum[1] + row[1]]);
        hidden / area
    }
}

#[cfg(test)]
mod tests;
