//! The grass, small stones and saplings of a tech v4 body: [`ObjectRules::place_ground_cover`], and
//! [`ObjectRules::count_ground_cover`] for how many there are.
//!
//! The ground cover has points of its own. Each face of the cube around the body is a grid of flat patches ([`Grid`]),
//! and each patch has cells of about 3.75 m with one point in the middle. The first group of the preset that passes its
//! tests wins the point ([`ObjectRules::cover_group`]), and all of its models stand there, except on ground that is too
//! uneven for them ([`bend`]).
//!
//! The rule was read from the program (`CBiomeBuilder::BuildGroundLevelEcoSystem`, 0x1429bf240 in 5.0.205.33738) and
//! compared with two game frames on microTech, one by one (WOR-4746, WOR-4831). They have no coast, no area that
//! keeps objects away and nothing at the level of the sea, so those parts are only as the program says. The numbers have the 32 bits
//! of the program where it has them: they decide which cells and models exist.

use std::collections::HashMap;

use glam::{DMat3, DQuat, DVec3};

use super::areas::{AreaKind, KeepOut};
use super::cells::{FACES, on_face, span};
use super::chance::{Rolls, cover_seed, own_number, percent, table};
use super::presets::Group;
use super::spawn::{size_between, upright};
use super::{ObjectRules, TABLE_SIDE, tally};
use crate::planet::{Area, Ground, ObjectKind, ObjectValues, PlacedObject, PlacedObjects, Season};

/// Metres of ground for one cell. A patch has as many whole cells as fit, so its cells are a little larger. The game
/// also takes the normal and the bend of the ground from points this far away.
const CELL: f32 = 3.753_846_2;
/// The patches are those of the finest ground, which is this many steps finer than `iTessDepth`.
const FINEST_LEVEL: i32 = 9;
/// Metres. Wider patches have no ground cover.
const WIDEST_PATCH: f32 = 500.0;
/// How far around the middle of a cell an area must be, in metres.
const ROOM: f64 = 3.0;

/// The patches of a face, and the cells of a patch.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Grid {
    /// Metres on the face along one side of a patch.
    size: f32,
    /// Patches from the middle of a face to its side.
    half: i32,
    /// Cells along one side of a patch.
    cells: u32,
}

impl Grid {
    /// `depth` is `iTessDepth` of the body. `None` if the patches are too wide.
    pub(super) fn new(radius: f64, depth: u8) -> Option<Self> {
        let across = 2.0_f64.powi(i32::from(depth) + FINEST_LEVEL);
        let size = (2.0 * radius / across) as f32;
        (size <= WIDEST_PATCH).then_some(Self { size, half: (across / 2.0) as i32, cells: (size / CELL) as u32 })
    }

    /// Metres from the middle of a face to the middle of a patch.
    fn middle(&self, place: i32) -> f64 {
        f64::from(self.size) * (f64::from(place) + 0.5)
    }

    /// Metres from the middle of a face to the middle of a cell.
    fn cell(&self, place: i32, cell: u32) -> f64 {
        let part = (cell as f32 + 0.5) / self.cells as f32;
        f64::from((self.middle(place) - f64::from(self.size * 0.5) + f64::from(self.size * part)) as f32)
    }
}

/// A patch of a face. The first part of its place is along the columns.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Patch {
    face: usize,
    place: [i32; 2],
}

/// The middle of a cell, as the tests of the groups see it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Site {
    seed: u32,
    /// Places in the lists of the body.
    preset: usize,
    ground: Option<usize>,
    /// Metres over the radius of the body.
    height: f32,
    /// The same as a step of the sum with the radius.
    stepped_height: f32,
    slope: f32,
    mask: i32,
}

/// A point on the ground that a group has won.
#[derive(Debug, Clone, Copy)]
struct Stand {
    up: DVec3,
    /// Metres from the centre of the body.
    distance: f64,
    normal: DVec3,
    /// How far the ground around is from flat, in metres.
    bend: f32,
    /// The ground is over the sea.
    dry: bool,
    seed: u32,
    /// Humidity and temperature, 0 to 65535.
    climate: [u16; 2],
}

impl ObjectRules {
    /// The ground cover that stands in `area`, in the same order each time. `ground` is that of the same body. The
    /// layer is dense, so `area` can be a smaller one than for [`Self::place`]: inside it, every object is there.
    pub fn place_ground_cover(&self, ground: &Ground, area: &Area) -> PlacedObjects {
        self.collect(ground, self.patches(area), |patch, add| self.fill_patch(ground, area, patch, add))
    }

    /// How many objects of each kind [`Self::place_ground_cover`] gives. It does all of the work but keeps no object.
    pub fn count_ground_cover(&self, ground: &Ground, area: &Area) -> HashMap<ObjectKind, u64> {
        tally(self.patches(area), |patch, add| self.fill_patch(ground, area, patch, &mut |object| add(object.kind)))
    }

    /// The patches that can have objects in `area`, each with the grid.
    pub(super) fn patches(&self, area: &Area) -> Vec<(Grid, Patch)> {
        let Some(grid) = self.cover_grid else { return Vec::new() };
        let angle = area.corner() + (f64::from(CELL) + self.presets.cover_reach()) / self.radius;
        let patch = |part: f64| (part * self.radius / f64::from(grid.size)).floor() as i32;
        let range = |[low, high]: [f64; 2]| patch(low).max(-grid.half)..patch(high).min(grid.half - 1) + 1;
        (0..FACES.len())
            .filter_map(|face| span(face, area.centre().into(), angle).map(|spans| (face, spans.map(range))))
            .flat_map(|(face, [columns, rows])| {
                rows.flat_map(move |row| columns.clone().map(move |column| (grid, Patch { face, place: [column, row] })))
            })
            .collect()
    }

    /// The direction of the middle of a patch, and an angle from it that no object of it is beyond.
    pub(super) fn patch_circle(&self, (grid, patch): &(Grid, Patch)) -> (DVec3, f64) {
        let middle = on_face(self.radius, patch.face, patch.place.map(|place| grid.middle(place)));
        (middle, (f64::from(grid.size) * std::f64::consts::FRAC_1_SQRT_2 + f64::from(CELL) + self.presets.cover_reach()) / self.radius)
    }

    /// Gives the objects of a patch that stand in `area` to `add`.
    pub(super) fn fill_patch(&self, ground: &Ground, area: &Area, (grid, patch): &(Grid, Patch), add: &mut dyn FnMut(PlacedObject)) {
        let reach = self.presets.cover_reach();
        let middle = on_face(self.radius, patch.face, patch.place.map(|place| grid.middle(place)));
        let keep_out: Vec<&KeepOut> = self.keep_out.iter()
            .filter(|area| matches!(area.kind, AreaKind::Hole | AreaKind::AllObjects))
            .filter(|area| area.centre.angle_between(middle) * self.radius <= f64::from(grid.size) + 2.0 * (ROOM + area.reach()))
            .collect();
        let axes = plane_axes(self.radius, grid, patch);
        for row in 0..grid.cells {
            for column in 0..grid.cells {
                let up = on_face(self.radius, patch.face, [grid.cell(patch.place[0], column), grid.cell(patch.place[1], row)]);
                if !area.contains(up, reach) {
                    continue;
                }
                let seed = cover_seed(grid.size, patch.place[0], row * grid.cells + column);
                self.fill_cover_cell(ground, up, seed, axes, &keep_out, |object| {
                    if area.contains(object.position.normalize(), 0.0) {
                        add(object);
                    }
                });
            }
        }
    }

    fn fill_cover_cell(&self, ground: &Ground, up: DVec3, seed: u32, axes: [DVec3; 2], keep_out: &[&KeepOut], add: impl FnMut(PlacedObject)) {
        let elevation = ground.object_elevation(up);
        let height = ground.object_height(up);
        let distance = self.radius + height;
        if keep_out.iter().any(|area| area.touches(up * distance, ROOM)) {
            return;
        }
        let soil = ground.object_soil(up);
        let normal = ground.object_normal(up, height, f64::from(CELL));
        let slope = 1.0 - dot(normal, up);
        let [column, row] = soil.entry;
        let (preset, kind) = self.entries[row * TABLE_SIDE + column];

        let site = Site { seed, preset, ground: kind, height: elevation, stepped_height: height as f32, slope, mask: soil.mask };
        let Some(group) = self.cover_group(&site) else { return };
        if ground.object_bedrock(f64::from(slope), group.bedrock_offset, &soil) != group.on_bedrock {
            return;
        }
        let height_of = |up| ground.object_height(up);
        let bend = bend(up * distance, normal, axes, |up| self.radius + height_of(up));
        let radius = self.radius as f32;
        let dry = elevation + (radius - (radius + self.sea_level)) > 0.0;
        self.cover(&Stand { up, distance, normal, bend, dry, seed, climate: soil.place_climate }, group, height_of, add);
    }

    /// The group that wins the middle of a cell. The groups share one roll.
    fn cover_group(&self, site: &Site) -> Option<&Group> {
        let first = site.ground.map_or(site.preset, |ground| self.pick(ground, site.preset, site.seed).preset);
        let (first, second) = match self.cover_coast(site) {
            // Low ground has the preset of the coast only.
            Some(coast) if site.height <= self.coast.highest => (coast, None),
            coast => (first, coast),
        };
        let groups: Vec<&Group> = [Some(first), second].into_iter().flatten().flat_map(|preset| &self.presets.presets[preset].groups).collect();
        let roll = percent(Rolls::new(site.seed).next()?);
        (0..groups.len() as u32).map(|index| groups[site.seed.wrapping_add(index) as usize % groups.len()]).find(|group| {
            let [lowest, highest] = group.elevation;
            let [least, most] = group.cover_slope;
            !group.ground_cover.is_empty()
                && roll < group.chance
                // A body with no sea has no such limits.
                && (self.sea.is_none() || (lowest..=highest).contains(&site.stepped_height))
                && (group.mask[0]..=group.mask[1]).contains(&site.mask)
                && (least..=most).contains(&site.slope)
        })
    }

    /// The preset of the coast, if the point is low enough for it.
    fn cover_coast(&self, site: &Site) -> Option<usize> {
        let near = site.height > self.coast.lowest && (site.height < self.coast.highest || site.height < self.coast.blend);
        self.ground_kinds[site.ground?].coast.filter(|_| self.sea.is_some() && near)
    }

    /// Gives each model of `group` to `add`. `ground` is the height of the ground in a direction, over the radius.
    fn cover(&self, stand: &Stand, group: &Group, ground: impl Fn(DVec3) -> f64, mut add: impl FnMut(PlacedObject)) {
        let Stand { up, normal, .. } = *stand;
        let Some(roll) = Rolls::new(stand.seed).next() else { return };
        let mut rolls = Rolls::new(stand.seed);
        let side = DVec3::new(normal.z, -normal.x, normal.y);
        let x = (side - normal * side.dot(normal)).normalize();
        let y = x.cross(normal);
        for index in 0..group.ground_cover.len() as u32 {
            let model = &group.ground_cover[roll.wrapping_add(index) as usize % group.ground_cover.len()];
            let source = &model.source;
            // A model that is left out takes no rolls.
            if stand.bend > source.most_bend {
                continue;
            }
            for roll in rolls.by_ref().take(source.count as usize) {
                if group.on_sea && stand.dry {
                    continue;
                }
                let number = |step: u32| f64::from(table(roll.wrapping_add(step)));
                let away = |part: f64| (2.0 * part - 1.0) * source.farthest;
                let yaw = number(0) * std::f64::consts::TAU;
                let turn = if source.align_to_ground && !group.on_sea {
                    let x = x * yaw.cos() + normal.cross(x) * yaw.sin();
                    DMat3::from_cols(x, normal.cross(x), normal)
                } else {
                    upright(up, yaw)
                };
                let up = (up * stand.distance + x * away(number(0)) + y * away(number(3))).normalize();
                let mut position = up * (self.radius + ground(up)) + turn.z_axis * source.raise;
                if group.on_sea {
                    position = position.normalize() * f64::from(self.radius as f32 + self.sea_level);
                }
                add(PlacedObject {
                    kind: model.kind,
                    model: model.model,
                    position,
                    rotation: DQuat::from_mat3(&turn).normalize().as_quat(),
                    size: size_between(source.smallest, source.largest, table(roll)),
                    values: ObjectValues::V4 { climate: stand.climate, number: own_number(roll), season: Season::GROUND_COVER },
                });
            }
        }
    }
}

/// The product in 32 bits, in the order of the program.
fn dot(a: DVec3, b: DVec3) -> f32 {
    let (a, b) = (a.as_vec3(), b.as_vec3());
    (b.y * a.y + b.x * a.x) + b.z * a.z
}

/// Two directions along the ground of a patch, at right angles: the first is along the columns. Rows and columns are not
/// at right angles on the ground, so the second is not quite along the rows.
fn plane_axes(radius: f64, grid: &Grid, patch: &Patch) -> [DVec3; 2] {
    // The patch has a border of a twentieth (0x140731980).
    let size = f64::from(grid.size);
    let half = f64::from((size * 0.05 + size) as f32 * 0.5);
    let corner = |column: f64, row: f64| {
        let [x, y] = patch.place.map(|place| grid.middle(place));
        on_face(radius, patch.face, [x + column * half, y + row * half]).as_vec3().as_dvec3() * radius
    };
    let first = corner(-1.0, -1.0);
    let [columns, rows] = [corner(1.0, -1.0), corner(-1.0, 1.0)].map(|corner| (corner - first).normalize());
    let across = columns.cross(rows).normalize().cross(columns).normalize();
    [columns, across].map(|axis| axis.as_vec3().as_dvec3().normalize())
}

/// How far the ground around `at` is from the plane through `at`, in metres: the farthest of four points. `distance`
/// gives the ground in a direction, from the centre of the body.
fn bend(at: DVec3, normal: DVec3, axes: [DVec3; 2], distance: impl Fn(DVec3) -> f64) -> f32 {
    let plane = -dot(at, normal);
    axes.into_iter().flat_map(|axis| [axis, -axis])
        .map(|axis| {
            let up = (at + axis * f64::from(CELL)).normalize();
            (dot(up * distance(up), normal) + plane).abs()
        })
        .fold(0.0, f32::max)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::tests::{RADIUS, cover, group, rules};
    use super::*;
    use crate::planet::objects::presets::Cover;

    const SITE: Site = Site { seed: 0, preset: 0, ground: Some(0), height: 100.0, stepped_height: 100.0, slope: 0.0, mask: 100 };
    const STAND: Stand = Stand { up: DVec3::Z, distance: RADIUS, normal: DVec3::Z, bend: 0.1, dry: true, seed: 10, climate: [7, 8] };

    fn grass(chance: f32, covers: Vec<Cover>) -> Group {
        Group { ground_cover: covers, brushes: Vec::new(), ..group(chance) }
    }

    fn plain(chance: f32) -> Group {
        grass(chance, vec![cover(|_| {})])
    }

    /// The names of the groups are their chances.
    fn won(rules: &ObjectRules, site: Site) -> Option<f32> {
        rules.cover_group(&site).map(|group| group.chance)
    }

    fn covered(stand: Stand, group: &Group, height: f64) -> Vec<PlacedObject> {
        let mut objects = Vec::new();
        ObjectRules { sea_level: -2.0, ..rules(&[], &[]) }.cover(&stand, group, |_| height, |object| objects.push(object));
        objects
    }

    #[track_caller]
    fn assert_near(found: DVec3, wanted: DVec3) {
        assert!(found.distance(wanted) < 1e-6, "{found} is not {wanted}");
    }

    #[test]
    fn the_depth_of_the_body_gives_the_patches() {
        assert_eq!(Grid::new(1_000_000.0, 4), Some(Grid { size: 244.140_63, half: 4096, cells: 65 }));
        assert_eq!(Grid::new(250_000.0, 4), Some(Grid { size: 61.035_156, half: 4096, cells: 16 }));
        assert_eq!(Grid::new(256_000.0, 1), Some(Grid { size: 500.0, half: 512, cells: 133 }));
        assert_eq!(Grid::new(256_001.0, 1), None);
    }

    #[test]
    fn the_cells_fill_the_patches_of_a_face() {
        let grid = Grid::new(250_000.0, 4).unwrap();
        let side = f64::from(grid.size) / 16.0;
        assert!((grid.cell(0, 0) - side / 2.0).abs() < 1e-2 && (grid.cell(0, 15) - 15.5 * side).abs() < 1e-2);
        assert!((grid.cell(-1, 15) + side / 2.0).abs() < 1e-2 && (grid.cell(4095, 15) - (250_000.0 - side / 2.0)).abs() < 0.03);
    }

    #[test]
    fn the_seed_picks_the_first_group_and_all_share_one_roll() {
        let three = rules(&[&[plain(100.5), group(101.5), plain(102.5)]], &[]);
        // The second group is none of the ground cover.
        assert_eq!([0, 1, 2, 3, u32::MAX].map(|seed| won(&three, Site { seed, ..SITE })), [100.5, 102.5, 102.5, 100.5, 100.5].map(Some));
        let roll = percent(Rolls::new(0).next().unwrap());
        let two = rules(&[&[plain(roll), plain(roll + 0.001)]], &[]);
        assert_eq!(won(&two, SITE), Some(roll + 0.001));
        assert_eq!(won(&rules(&[&[plain(roll)]], &[]), SITE), None);
        assert_eq!(won(&rules(&[&[]], &[]), SITE), None);
    }

    #[test]
    fn a_group_has_limits_that_count_as_inside() {
        let limits = Group { elevation: [5.0, 9.0], mask: [10, 20], cover_slope: [0.1, 0.2], ..plain(101.0) };
        let mut rules = rules(&[&[limits]], &[]);
        rules.ground_kinds[0].coast = None;
        let at = |stepped_height, mask, slope| Site { stepped_height, mask, slope, ..SITE };
        for site in [at(5.0, 10, 0.1), at(9.0, 20, 0.2)] {
            assert_eq!(won(&rules, site), Some(101.0), "{site:?}");
        }
        for site in [at(4.9, 10, 0.1), at(9.1, 10, 0.1), at(5.0, 9, 0.1), at(5.0, 21, 0.1), at(5.0, 10, 0.09), at(5.0, 10, 0.21)] {
            assert_eq!(won(&rules, site), None, "{site:?}");
        }
        rules.sea = None;
        assert_eq!(won(&rules, at(500.0, 10, 0.1)), Some(101.0));
    }

    /// The coast of the test body goes from -10 to 5 m, and mixes up to 20 m.
    #[test]
    fn low_ground_has_the_coast_in_place_of_its_preset() {
        let mut rules = rules(&[&[plain(101.0)], &[plain(102.0)]], &[]);
        let at = |rules: &ObjectRules, height, seed| won(rules, Site { seed, height, stepped_height: height, ..SITE });
        assert_eq!([-10.0, -9.0, 5.0, 6.0, 20.0].map(|height| at(&rules, height, 0)), [101.0, 102.0, 102.0, 101.0, 101.0].map(Some));
        assert_eq!([-9.0, 6.0, 20.0].map(|height| at(&rules, height, 1)), [102.0, 102.0, 101.0].map(Some));
        rules.sea = None;
        assert_eq!(at(&rules, 0.0, 0), Some(101.0));
    }

    #[test]
    fn an_entry_with_no_kind_of_ground_keeps_its_preset() {
        // The list exchanges the preset 2 for the first one, and the coast is the second one.
        let rules = rules(&[&[plain(101.0)], &[plain(102.0)], &[plain(103.0)]], &[&[(0, 2), (9, 0)]]);
        let at = |ground, height| won(&rules, Site { seed: 1, preset: 2, ground, height, stepped_height: height, ..SITE });
        assert_eq!((at(Some(0), 100.0), at(None, 100.0), at(None, 0.0)), (Some(101.0), Some(103.0), Some(103.0)));
    }

    #[test]
    fn a_model_is_moved_by_its_roll_and_back_onto_the_ground() {
        let group = grass(100.0, vec![cover(|source| {
            source["nInstances"] = json!(2);
            source["fXYOffset"] = json!(3.0);
            source["fZOffset"] = json!(-0.5);
            source["fMaxScale"] = json!(3.0);
        })]);
        let found = covered(STAND, &group, 9.0);
        assert_eq!(found.len(), 2);
        for (object, roll) in found.iter().zip(Rolls::new(STAND.seed)) {
            let away = |step: u32| (2.0 * f64::from(table(roll.wrapping_add(step))) - 1.0) * 3.0;
            // On flat ground at the pole the first axis is x and the second one is -y.
            let side = DVec3::X * away(0) - DVec3::Y * away(3);
            assert_near(object.position, (DVec3::Z * RADIUS + side).normalize() * (RADIUS + 9.0) - DVec3::Z * 0.5);
            assert!((object.size - (1.0 + 2.0 * table(roll))).abs() < 1e-6);
            assert_eq!(object.values, ObjectValues::V4 { climate: STAND.climate, number: own_number(roll), season: Season::GROUND_COVER });
        }
    }

    #[test]
    fn a_model_follows_the_ground_only_if_it_says_so() {
        let normal = DVec3::new(0.6, 0.0, 0.8);
        let upward = |align: bool| {
            let group = grass(100.0, vec![cover(|source| source["bAlignToSurface"] = json!(align))]);
            (covered(Stand { normal, ..STAND }, &group, 0.0)[0].rotation * glam::Vec3::Z).as_dvec3()
        };
        assert_near(upward(true), normal);
        assert_near(upward(false), DVec3::Z);
    }

    /// The first roll picks the first model, and one that is left out takes no roll.
    #[test]
    fn uneven_ground_leaves_out_the_models_that_need_it_flat() {
        let models = |limits: [f32; 2]| {
            let limited = |limit: f32| cover(|source| source["fPlaneMaxDistError"] = json!(limit));
            let covers = (0..).zip(limits).map(|(model, limit)| Cover { model, ..limited(limit) }).collect();
            covered(STAND, &grass(100.0, covers), 0.0)
        };
        let first = Rolls::new(STAND.seed).next().unwrap() % 2;
        let both = models([0.2, 0.2]);
        assert_eq!(both.iter().map(|object| object.model).collect::<Vec<_>>(), [first, 1 - first]);
        let mut limits = [0.2, 0.2];
        limits[first as usize] = 0.05;
        let [left] = models(limits)[..] else { panic!() };
        assert_eq!((left.model, left.rotation), (1 - first, both[0].rotation));
    }

    #[test]
    fn what_floats_is_at_the_level_of_the_sea_and_not_on_land() {
        let group = Group { on_sea: true, ..grass(100.0, vec![cover(|source| source["bAlignToSurface"] = json!(true))]) };
        assert_eq!(covered(STAND, &group, 9.0), []);
        let [object] = covered(Stand { dry: false, normal: DVec3::new(0.6, 0.0, 0.8), ..STAND }, &group, -30.0)[..] else { panic!() };
        assert_near(object.position, DVec3::Z * (RADIUS - 2.0));
        assert_near((object.rotation * glam::Vec3::Z).as_dvec3(), DVec3::Z);
    }

    #[test]
    fn the_bend_is_the_farthest_point_from_the_plane() {
        let at = DVec3::Z * RADIUS;
        let found = |step: f64| bend(at, DVec3::Z, [DVec3::X, DVec3::Y], |up| RADIUS + if up.y > 1e-7 { step } else { 0.0 });
        // The distances have steps of 1/16 m at this radius.
        assert_eq!([found(0.0), found(0.5), found(-2.0)], [0.0, 0.5, 2.0]);
    }

    #[test]
    fn the_axes_of_a_patch_are_at_right_angles() {
        let grid = Grid::new(RADIUS, 4).unwrap();
        let [first, second] = plane_axes(RADIUS, &grid, &Patch { face: 0, place: [3000, 3000] });
        let up = on_face(RADIUS, 0, [grid.middle(3000); 2]);
        assert!(first.dot(second).abs() < 1e-6 && first.dot(up).abs() < 1e-3 && second.dot(up).abs() < 1e-3);
        // The rows of the grid are far from that so close to a corner of the cube.
        let along = |place| on_face(RADIUS, 0, [grid.middle(3000), grid.middle(place)]);
        assert!((along(3001) - along(3000)).normalize().dot(first).abs() > 0.2);
    }

    #[test]
    fn the_patches_around_an_area_have_all_its_cells() {
        let mut rules = rules(&[], &[]);
        let area = Area::around(RADIUS, DVec3::new(1.0, 0.998, 0.2), 6000.0, 6000.0).unwrap();
        assert_eq!(rules.patches(&area), []);
        rules.cover_grid = Grid::new(RADIUS, 4);
        let patches = rules.patches(&area);
        let grid = rules.cover_grid.unwrap();
        // The area goes over the edge between two faces.
        let faces: std::collections::BTreeSet<usize> = patches.iter().map(|(_, patch)| patch.face).collect();
        assert_eq!(faces.len(), 2);
        for face in 0..FACES.len() {
            for column in (-grid.half..grid.half).step_by(7) {
                for row in (-grid.half..grid.half).step_by(7) {
                    let patch = Patch { face, place: [column, row] };
                    if area.contains(on_face(RADIUS, face, patch.place.map(|place| grid.middle(place))), 0.0) {
                        assert!(patches.contains(&(grid, patch)), "{patch:?}");
                    }
                }
            }
        }
    }
}
