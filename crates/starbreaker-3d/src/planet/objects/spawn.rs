//! Where the models of a group stand around their point: [`ObjectRules::spawn`]. There is no generator here: each model
//! takes its numbers from the table, at the seed of the point plus its number in the group.

use glam::{DMat3, DQuat, DVec3};

use super::ObjectRules;
use super::areas::{AreaKind, KeepOut};
use super::chance::{own_number, table};
use super::presets::{Brush, BrushSource, Group};
use crate::planet::{ObjectValues, PlacedObject, Season};

/// How far around the place of a model an area must be, in metres.
const ROOM: f64 = 2.0;

/// A point on the ground that a group has won.
#[derive(Debug, Clone, Copy)]
pub(super) struct Stand<'a> {
    pub up: DVec3,
    /// Metres from the centre of the body.
    pub distance: f64,
    pub normal: DVec3,
    /// 1 minus the upward part of the normal.
    pub slope: f64,
    pub mask: i32,
    /// Humidity and temperature of the tiles, 0 to 255.
    pub climate: [u8; 2],
    /// Humidity and temperature of the place, 0 to 65535. All its objects get them.
    pub place_climate: [u16; 2],
    /// The point is on the ice of the sea, which is flat.
    pub on_ice: bool,
    pub seed: u32,
    pub group_seed: u32,
    /// The areas near the point.
    pub keep_out: &'a [&'a KeepOut],
}

impl ObjectRules {
    /// Gives each model of `group` to `add`. `ground` is the height of the ground in a direction, over the radius.
    pub(super) fn spawn(&self, stand: &Stand, group: &Group, ground: impl Fn(DVec3) -> f64, mut add: impl FnMut(PlacedObject)) {
        let offsets = group.offsets.map(|list| &self.presets.offsets[&list]);
        // The numbers go on for the models that a test leaves out.
        let models = group.brushes.iter().flat_map(|brush| std::iter::repeat_n(brush, brush.source.count as usize));
        for (index, brush) in models.enumerate() {
            let source = &brush.source;
            let slope_fits = source.least_slope <= 0.01 && source.most_slope >= 0.33 || fits_slope(source, stand.slope);
            if source.far_stand_in || !slope_fits || !(brush.mask[0]..=brush.mask[1]).contains(&stand.mask) {
                continue;
            }
            let offset = offsets.map(|offsets| offsets[index % offsets.len()]);
            let numbers = Numbers { seed: stand.seed.wrapping_add(index as u32 + 1), group_seed: stand.group_seed };
            let Some((position, turn)) = self.stand_model(stand, group, brush, offset, &numbers, &ground) else { continue };
            add(PlacedObject {
                kind: brush.kind,
                model: brush.model,
                position,
                rotation: DQuat::from_mat3(&turn).normalize().as_quat(),
                size: size(source, stand.climate, numbers.at(0)),
                values: ObjectValues::V4 { climate: stand.place_climate, number: own_number(numbers.seed), season: Season::SINGLE },
            });
        }
    }

    /// The place and the axes of one model, or `None` if it is not there.
    fn stand_model(
        &self, stand: &Stand, group: &Group, brush: &Brush, offset: Option<DVec3>, numbers: &Numbers, ground: impl Fn(DVec3) -> f64,
    ) -> Option<(DVec3, DMat3)> {
        let (source, up) = (&brush.source, stand.up);
        let number = |step: u32| f64::from(numbers.at(step));
        let of_group = f64::from(table(numbers.group_seed));
        let range = source.turn.to_radians();
        let quarter = |seed: u32| f64::from(seed & 3) * std::f64::consts::FRAC_PI_2;
        let (first_turn, second_turn) = match (source.quarter_turns, offset.is_some()) {
            (true, true) => (quarter(numbers.group_seed), quarter(numbers.group_seed)),
            (true, false) => (quarter(numbers.seed), quarter(numbers.seed)),
            (false, true) => (of_group * source.group_turn.to_radians(), numbers.other_turn() * range),
            (false, false) => (number(0) * range, numbers.other_turn() * range),
        };

        let lean = source.most_lean - source.least_lean;
        let axis = if lean > 0.0 {
            let angle = number(0) * std::f64::consts::TAU;
            let side = DVec3::new(up.z, -up.x, up.y);
            let side = side * angle.cos() + up.cross(side) * angle.sin();
            (up + (side - up) * (source.least_lean + numbers.lean() * lean)).normalize()
        } else if stand.on_ice {
            up
        } else {
            up + (stand.normal - up) * source.align_to_normal * (1.0 - source.align_to_slope)
        };
        let mut turn = upright(axis, if offset.is_some() { first_turn } else { second_turn });

        let mut position = up * stand.distance;
        let raised = |part: f64| turn.z_axis * (source.lowest + part * (source.highest - source.lowest));
        let mut raise = DVec3::ZERO;
        let z = raised(if offset.is_some() { of_group } else { number(0) });
        if let Some(offset) = offset {
            raise = z;
            position += turn * offset + raise;
            turn *= DMat3::from_rotation_z(second_turn);
        }
        if source.farthest > 0.0 || source.highest != 0.0 {
            // The game raises a model with an offset a second time.
            raise = z;
            let away = |part: f64| {
                let part = 2.0 * part - 1.0;
                let sign = if part == 0.0 { 0.0 } else { part.signum() };
                sign * source.nearest + part * (source.farthest - source.nearest)
            };
            position += turn.x_axis * away(number(0)) + turn.y_axis * away(number(3)) + raise;
        }
        if source.on_ground && !stand.on_ice {
            let up = position.normalize();
            let height = ground(up);
            let [lowest, highest] = group.elevation;
            if self.sea.is_some() && !(lowest..=highest).contains(&(height as f32)) {
                return None;
            }
            position = up * (self.radius + height) + raise;
        }
        let kept_out = |kind| matches!(kind, AreaKind::Hole | AreaKind::LargeObjects | AreaKind::AllObjects);
        if stand.keep_out.iter().any(|area| kept_out(area.kind) && area.touches(position, ROOM)) {
            return None;
        }

        let mut flip_turn = first_turn;
        if source.turns_on_all_axes {
            turn = DMat3::from_rotation_z(number(17) * range) * DMat3::from_rotation_y(number(7) * range) * DMat3::from_rotation_x(first_turn);
        } else if source.align_to_slope > 0.0 {
            flip_turn = stand.normal.dot(turn.y_axis).atan2(stand.normal.dot(turn.x_axis));
            turn = upright(up + (stand.normal - up) * source.align_to_normal, flip_turn);
        }
        if source.flips && numbers.seed & 1 == 1 {
            turn = upright(-turn.z_axis, flip_turn);
        }
        Some((position, turn))
    }
}

/// The numbers of one model.
struct Numbers {
    seed: u32,
    group_seed: u32,
}

impl Numbers {
    fn at(&self, step: u32) -> f32 {
        table(self.seed.wrapping_add(step))
    }

    fn other_turn(&self) -> f64 {
        table(self.seed.wrapping_mul(41).wrapping_neg()).into()
    }

    fn lean(&self) -> f64 {
        table((self.seed & 15) * 16).into()
    }
}

/// Whether a model stands on this slope. The limits of the game are not in one unit: the upper one is doubled.
fn fits_slope(source: &BrushSource, slope: f64) -> bool {
    let least = if source.least_slope < 0.01 { 0.0 } else { f64::from(source.least_slope) };
    least <= slope && slope <= 2.0 * f64::from(source.most_slope)
}

/// The axes of a model with the upward axis `axis`, turned around it. A short `axis` changes the turn a little, as in the
/// game.
pub(super) fn upright(axis: DVec3, turn: f64) -> DMat3 {
    let side = DVec3::new(axis.y, -axis.x, 0.0);
    let side = if side.length_squared() < f64::from(f32::EPSILON) { DVec3::X } else { side };
    let x = side * turn.cos() + axis.cross(side) * turn.sin();
    let (x, z) = (x.normalize(), axis.normalize());
    DMat3::from_cols(x, z.cross(x), z)
}

/// The size of a model. On dry or on wet ground the largest size is less, if the model says so.
fn size(source: &BrushSource, [humidity, temperature]: [u8; 2], number: f32) -> f32 {
    let (smallest, range, bias) = (source.smallest, source.largest - source.smallest, source.humidity_bias);
    let less = |part: f32| source.largest - (bias * 0.5).abs() * part * range;
    let largest = if bias < 0.0 {
        less(f32::from(temperature) / 255.0 * 2.0)
    } else if bias > 0.0 {
        less(2.0 - f32::from(humidity) / 255.0 * 2.0)
    } else {
        source.largest
    };
    size_between(smallest, largest, number)
}

pub(super) fn size_between(smallest: f32, largest: f32, number: f32) -> f32 {
    let size = smallest + number * (largest - smallest);
    if smallest > size { smallest } else { size.min(largest) }
}
