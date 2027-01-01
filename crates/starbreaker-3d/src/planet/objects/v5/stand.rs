//! How an object of a tech v5 body stands at its point: its height, its turn, its size, and the values that its material reads.

use glam::{DMat3, DQuat, DVec2, DVec3};
use starbreaker_gfx::uimesh_look::srgb_to_linear;

use super::super::cells::on_face;
use super::choice::{Picked, Seat};
use super::points::{Cell, chance};
use super::rows::{Figure, RockRow};
use super::site::Site;
use super::{ObjectRulesV5, ScatteredObject};
use crate::planet::{GroundV5, SoilLook};

/// Metres that a rock lies lower in snow (`SNOW_ROCK_SINK_DEPTH`). No captured rock lies in snow, so only the program says it.
const SNOW_SINK: f64 = 0.1;
/// The season of a place against the calendar, in years: how much the soil, the height, the side of the slope and the distance
/// from the pole move it, and the heights where that starts and ends. They are defaults of the console, in no file.
const SEASON_SOIL: f64 = 0.3;
const SEASON_HEIGHT: f64 = 0.4;
const SEASON_HEIGHTS: [f64; 2] = [250.0, 4000.0];
const SEASON_ASPECT: f64 = 0.3;
const SEASON_LATITUDE: f64 = 0.7;
/// The game keeps the season in this many steps of this range.
const SEASON_STEPS: f64 = 31.0;
const SEASON_RANGE: f64 = 0.9;
/// The gloss of the ground and of the bedrock on each body of tech V5: a constant of the shader `Organic`.
const GLOSS: f32 = 0.5;

/// The place of an object: its direction from the centre of the body, and metres over the radius.
#[derive(Clone, Copy)]
pub(super) struct Place {
    pub cell: Cell,
    pub up: DVec3,
    pub height: f64,
    /// The number of an object there, 0 to 255.
    pub number: f64,
    /// sRGB.
    pub tint: [u8; 3],
}

fn mix([from, to]: [f64; 2], part: f64) -> f64 {
    from + (to - from) * part
}

impl ObjectRulesV5 {
    pub(super) fn stand_rock(&self, ground: &GroundV5, seat: &Seat, row: &RockRow, cover: bool, mut place: Place) -> ScatteredObject {
        let random = seat.point.random;
        let size = if cover {
            chance(random.wrapping_mul(328).wrapping_add(2))
        } else {
            let site = seat.site;
            // Only the soil over the limit where rock comes through can hide a rock.
            let bare = self.exposed_soil * self.most_soil;
            let deep = (site.soil_depth - bare).max(0.0) / (row.most_soil - bare).max(0.01);
            place.height += self.raise(seat, &row.figure) - deep * row.sink - if site.snow { SNOW_SINK } else { 0.0 };
            let stones = (site.ground.stones.max(0.01) - row.stones[0]).clamp(0.0, row.growth) / row.growth.max(0.001);
            mix([stones, chance(random.wrapping_add(8))], row.chance_part)
        };
        self.stand(ground, seat, &row.figure, cover, place, size, None)
    }

    pub(super) fn stand_plant(&self, ground: &GroundV5, seat: &Seat, plant: Picked, cover: bool, mut place: Place) -> ScatteredObject {
        let row = &self.rows.plants[plant.row];
        let model = &row.models[plant.model];
        let random = seat.point.random;
        let size = if cover {
            chance(random.wrapping_mul(31).wrapping_add(2))
        } else {
            place.height += self.raise(seat, &model.figure);
            (plant.health + chance(random.wrapping_add(51))) * 0.5
        };
        if model.on_sea && place.height < 0.0 && ground.has_sea() {
            place.height = 0.0;
        }
        let by_chance = chance(seat.point.number.wrapping_sub(23));
        self.stand(ground, seat, &model.figure, cover, place, size, Some(mix([by_chance, plant.health], row.climate.health_part)))
    }

    fn raise(&self, seat: &Seat, figure: &Figure) -> f64 {
        mix(figure.raise, chance(seat.point.random.wrapping_add(610)))
    }

    #[allow(clippy::too_many_arguments)]
    fn stand(&self, ground: &GroundV5, seat: &Seat, figure: &Figure, cover: bool, place: Place, size: f64, health: Option<f64>) -> ScatteredObject {
        let axes = axes(figure, self.along_side(place), place.up, seat.site.ground.normal);
        let rotation = DQuat::from_mat3(&(axes * own_turn(figure, cover, seat.point.random)));
        let group = self.surfaces.group(figure.model, seat.site);
        let soil = ground.object_color(place.up);
        let with_gloss = |[red, green, blue]: [f32; 3]| [red, green, blue, GLOSS];
        let bedrock = place.tint.map(|channel| srgb_to_linear(f32::from(channel) / 255.0));
        ScatteredObject {
            kind: figure.kind,
            cover,
            model: self.surfaces.covered(figure.model, group),
            position: place.up * (self.radius + place.height),
            rotation: rotation.as_quat(),
            size: mix(figure.scale, size) as f32,
            health: health.map(|health| health.clamp(0.0, 1.0) as f32),
            season: self.season(seat.site) as f32,
            ground_height: seat.site.ground.height as f32,
            number: place.number as f32,
            look: SoilLook { ground: with_gloss(soil), bedrock: with_gloss(bedrock), cover: self.surfaces.look(group, soil) },
        }
    }

    /// The direction on the ground in which the columns of the side of the cube go.
    fn along_side(&self, place: Place) -> DVec3 {
        let at = place.cell.on_side(self.radius, place.up) + DVec2::X;
        let beside = on_face(self.radius, place.cell.side, at.to_array()) - place.up;
        (beside - place.up * beside.dot(place.up)).normalize()
    }

    /// `CalculateSeasonOffset`.
    pub(super) fn season(&self, site: &Site) -> f64 {
        let [low, high] = SEASON_HEIGHTS;
        let height = ((site.ground.height - low) / (high - low)).clamp(0.0, 1.0);
        let from_equator = site.up.z.abs().min(1.0).asin() * std::f64::consts::FRAC_2_PI;
        let season = SEASON_SOIL * (site.soil_depth / self.most_soil - 0.5) + SEASON_HEIGHT * height * height * (3.0 - 2.0 * height)
            - SEASON_ASPECT * (1.0 - site.aspect) - SEASON_LATITUDE * (1.0 - 2.0 * from_equator);
        let step = ((season / SEASON_RANGE + 0.5) * SEASON_STEPS + 0.5).clamp(0.0, SEASON_STEPS).floor();
        (step / SEASON_STEPS - 0.5) * SEASON_RANGE
    }
}

/// The turn of a model on its place, by chance. The ground cover turns only around its third axis.
fn own_turn(figure: &Figure, cover: bool, random: u32) -> DMat3 {
    let [least, most, step] = figure.turn;
    let turn = |axis: usize, factor: u32, shift: u32| {
        let angle = mix([least[axis], most[axis]], chance(random.wrapping_mul(factor).wrapping_add(shift)));
        if step[axis] == 0.0 { angle } else { (angle / step[axis]).trunc() * step[axis] }
    };
    let lean = if cover { DMat3::IDENTITY } else { DMat3::from_rotation_y(turn(1, 10, 34)) * DMat3::from_rotation_x(turn(0, 25, 2)) };
    lean * DMat3::from_rotation_z(turn(2, 14, 19))
}

/// The axes of a model before its own turn, as columns. `along` is the first one for a model that stands up.
fn axes(figure: &Figure, along: DVec3, up: DVec3, normal: DVec3) -> DMat3 {
    let third = if figure.upright { up } else { normal };
    let across = up.cross(along);
    let down = (normal - up * normal.dot(up)).try_normalize().unwrap_or(across);
    let second = across + (down - across) * figure.along_slope;
    let first = second.cross(third);
    // The ground is a wall along the second axis.
    let first = if first.length_squared() < 1e-6 { along.cross(third) } else { first }.normalize();
    DMat3::from_cols(first, third.cross(first).normalize(), third)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::planet::placed::ObjectKind;

    fn figure(upright: bool, along_slope: f64) -> Figure {
        Figure { model: 0, kind: ObjectKind::Rock, upright, along_slope, turn: [DVec3::ZERO; 3], scale: [1.0; 2], raise: [0.0; 2] }
    }

    #[test]
    fn the_ground_cover_does_not_lean() {
        let figure = Figure { turn: [DVec3::splat(0.5), DVec3::splat(1.0), DVec3::ZERO], ..figure(true, 0.0) };
        let [large, cover] = [false, true].map(|cover| own_turn(&figure, cover, 7));
        assert!(large.z_axis.z < 0.95 && cover.z_axis == DVec3::Z);
        assert!(cover.x_axis.y > 0.4, "{cover}");
    }

    #[test]
    fn a_model_stands_up_or_on_the_slope() {
        let (along, up) = (DVec3::X, DVec3::Z);
        let normal = DVec3::new(0.0, 0.6, 0.8);
        assert!((axes(&figure(true, 0.0), along, up, normal) - DMat3::IDENTITY).to_cols_array().iter().all(|part| part.abs() < 1e-12));
        let leaning = axes(&figure(false, 0.0), along, up, normal);
        assert!((leaning.z_axis - normal).length() < 1e-12 && (leaning.determinant() - 1.0).abs() < 1e-12);
        // Its second axis goes down the slope.
        let turned = axes(&figure(true, 1.0), along, up, DVec3::new(0.6, 0.0, 0.8));
        assert!((turned.y_axis - DVec3::X).length() < 1e-12 && (turned.determinant() - 1.0).abs() < 1e-12);
    }
}
