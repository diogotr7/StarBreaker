//! Which objects the package of an area gets, and whether they fit: [`plan_objects`].
//!
//! The rocks, trees and plants are three switches ([`ObjectChoice`]). The ground cover is much denser than the large
//! objects, so it can have a smaller square of its own. Inside its square every object is there: too many objects are an
//! error with the width that fits, and never a thinner forest.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use starbreaker_p4k::MappedP4k;

use super::ObjectRules;
use super::cells::Cell;
use super::ground_cover::{Grid, Patch};
use crate::Error;
use crate::planet::{Area, Ground, ObjectKind, PlacedObject, PlacedObjects, Planet, planet_error};

/// The most objects of a package. Cycles rendered 5 million small plants with 6.8 GB of main memory (WOR-4696), and that many
/// rocks need about 18 GB. A choice, not game data.
const MOST_OBJECTS: u64 = 5_000_000;
/// The widest square of ground cover, in metres. It has 180 million cells to look at, also where nothing grows. A choice, not
/// game data.
const WIDEST_GROUND_COVER: f64 = 50_000.0;
/// The width that fits is a multiple of this, in metres.
const WIDTH_STEP: f64 = 10.0;
/// The first square that is searched for the width that fits, in metres.
const FIRST_WIDTH: f64 = 1000.0;

/// What a package with objects does not have, for the user. The command line and the app show it.
pub const OBJECTS_NOTE: &str = "Not in the package: objects along rivers and on cliffs and river banks, plants and minerals to harvest, creatures and decals.
Not compared with the game: coasts, places that the game keeps free (around outposts), ice, and models with a random lean.";

/// The objects that a package gets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
pub struct ObjectChoice {
    /// Also what does not grow and is no rock ([`ObjectKind::Other`]): icebergs, piles of snow and junk.
    pub rocks: bool,
    pub trees: bool,
    pub plants: bool,
    /// The width in metres of the square with ground cover: grass, small stones and saplings. `None`: as wide as the area. 0:
    /// no ground cover.
    pub ground_cover_width: Option<f64>,
}

impl ObjectChoice {
    /// Whether all switches are off: the package has only the ground.
    pub fn is_empty(&self) -> bool {
        !(self.rocks || self.trees || self.plants)
    }

    pub fn has(&self, kind: ObjectKind) -> bool {
        match kind {
            ObjectKind::Rock | ObjectKind::Other => self.rocks,
            ObjectKind::Tree => self.trees,
            ObjectKind::Plant => self.plants,
        }
    }

    /// The square with the ground cover inside `area`.
    fn ground_cover(&self, area: &Area) -> Result<Option<Area>, String> {
        let width = self.ground_cover_width.unwrap_or(area.width());
        if !(0.0..=area.width()).contains(&width) {
            return Err(format!("a ground cover {} km wide does not fit: the width is at least 0 and at most the {} km of the area", width / 1000.0, area.width() / 1000.0));
        }
        if width > WIDEST_GROUND_COVER {
            return Err(format!("a ground cover {} km wide does not fit: give it a width of at most {} km", width / 1000.0, WIDEST_GROUND_COVER / 1000.0));
        }
        Ok((width > 0.0).then(|| area.with_width(width)))
    }
}

/// Bytes of main memory for one object of `kind` in a render with Cycles, measured with exports of 0.3 to 2 million objects
/// (WOR-4760). A rock needs more than a plant because of its mesh: with one small mesh for all models both need about 900.
fn memory_per_object(kind: ObjectKind) -> u64 {
    match kind {
        ObjectKind::Rock | ObjectKind::Other => 3600,
        ObjectKind::Tree | ObjectKind::Plant => 1500,
    }
}

/// How many objects a package would have.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ObjectCount {
    /// The number for each chosen kind, by [`ObjectKind::plural`].
    pub kinds: BTreeMap<&'static str, u64>,
    /// All of them.
    pub objects: u64,
    /// Bytes of main memory that Blender needs for them, with the ground not counted.
    pub memory: u64,
    /// Why they cannot be exported: they are over the limit.
    pub blocked: Option<String>,
    /// If blocked, the largest width of the area that fits, in metres. The ground cover is then at most as wide.
    pub largest_width: Option<f64>,
    /// If blocked, the largest width of the ground cover that fits in the area as it is. `None`: the large objects alone are
    /// too many, or there is no ground cover.
    pub largest_ground_cover_width: Option<f64>,
}

/// The objects of an area, counted but not placed.
pub struct ObjectPlan {
    /// The container of the body.
    container: String,
    choice: ObjectChoice,
    squares: Squares,
    rules: ObjectRules,
    ground: Ground,
    count: ObjectCount,
}

/// The square of each layer. `None`: the layer is left out.
#[derive(Debug, Clone, PartialEq)]
struct Squares {
    large: Option<Area>,
    cover: Option<Area>,
}

/// A piece of ground with the objects of one layer.
enum Part {
    Large(Cell),
    Cover((Grid, Patch)),
}

/// Counts the objects of `choice` in `area`. It fails for a body whose ground or objects are not known and for a ground cover that
/// does not fit the area. Too many objects are no error here: [`ObjectCount::blocked`] says so.
///
/// It looks at each point where an object can stand: a forest of 6 km takes about a second, after the ground tiles are read, and
/// an area of hundreds of kilometres takes minutes. When `stop` is set, it ends soon and fails.
pub fn plan_objects(p4k: &MappedP4k, planet: &Planet, area: &Area, choice: ObjectChoice, stop: &AtomicBool) -> Result<ObjectPlan, Error> {
    let rules = ObjectRules::load(p4k, planet)?;
    let cover = match rules.cover_grid {
        Some(_) => choice.ground_cover(area).map_err(|reason| planet_error(&planet.container, reason))?,
        None => None,
    };
    let squares = Squares { large: Some(area.clone()), cover };
    let empty = ObjectCount { kinds: BTreeMap::new(), objects: 0, memory: 0, blocked: None, largest_width: None, largest_ground_cover_width: None };
    let mut plan = ObjectPlan { container: planet.container.clone(), choice, squares, rules, ground: Ground::load(p4k, planet)?, count: empty };
    plan.count = plan.counted(area, stop);
    if stop.load(Ordering::Relaxed) {
        return Err(planet_error(&planet.container, "the count of its objects was stopped"));
    }
    Ok(plan)
}

impl ObjectPlan {
    pub fn count(&self) -> &ObjectCount {
        &self.count
    }

    /// The width of the square with ground cover, in metres. `None`: there is none.
    pub(in crate::planet) fn ground_cover_width(&self) -> Option<f64> {
        self.squares.cover.as_ref().map(Area::width)
    }

    pub(in crate::planet) fn is_of(&self, planet: &Planet, area: &Area) -> bool {
        self.container == planet.container && self.squares.large.as_ref() == Some(area)
    }

    /// The objects, those of the ground cover last. It fails when they are over the limit.
    pub(in crate::planet) fn place(&self) -> Result<PlacedObjects, Error> {
        if let Some(reason) = &self.count.blocked {
            return Err(planet_error(&self.container, reason));
        }
        Ok(self.rules.collect(&self.ground, self.parts(&self.squares), |part, add| self.fill(&self.squares, part, add)))
    }

    fn parts(&self, squares: &Squares) -> Vec<Part> {
        let large = squares.large.iter().flat_map(|area| self.rules.cells(area)).map(Part::Large);
        large.chain(squares.cover.iter().flat_map(|area| self.rules.patches(area)).map(Part::Cover)).collect()
    }

    /// Gives the chosen objects of `part` to `add`.
    fn fill(&self, squares: &Squares, part: &Part, add: &mut dyn FnMut(PlacedObject)) {
        let mut add = |object: PlacedObject| if self.choice.has(object.kind) { add(object) };
        match (part, squares) {
            (Part::Large(cell), Squares { large: Some(area), .. }) => self.rules.fill(&self.ground, area, cell, &mut add),
            (Part::Cover(patch), Squares { cover: Some(area), .. }) => self.rules.fill_patch(&self.ground, area, patch, &mut add),
            _ => unreachable!("a part comes from the square of its layer"),
        }
    }

    /// After `stop` is set, the parts that are left have no objects, so the numbers are too small.
    fn counted(&self, area: &Area, stop: &AtomicBool) -> ObjectCount {
        let of = |squares: Squares| self.rules.tally(self.parts(&squares), |part, add| {
            if !stop.load(Ordering::Relaxed) {
                self.fill(&squares, part, add);
            }
        });
        let layers = [of(Squares { cover: None, ..self.squares.clone() }), of(Squares { large: None, ..self.squares.clone() })];
        let kinds: BTreeMap<_, _> = ObjectKind::ALL.into_iter()
            .filter(|kind| self.choice.has(*kind))
            .map(|kind| (kind.plural(), layers.iter().filter_map(|layer| layer.get(&kind)).sum()))
            .collect();
        let memory = layers.iter().flatten().map(|(kind, number)| number * memory_per_object(*kind)).sum();
        let [large, cover] = layers.map(|layer| layer.values().sum::<u64>());
        let objects = large + cover;
        let (mut blocked, mut largest_width, mut largest_ground_cover_width) = (None, None, None);
        if objects > MOST_OBJECTS {
            let widest_area = widest(MOST_OBJECTS as usize, area.width(), |width| {
                let cover = self.squares.cover.as_ref().map(|cover| cover.with_width(width.min(cover.width())));
                self.widths(area, &Squares { large: Some(area.with_width(width)), cover }, stop)
            });
            let square = self.squares.cover.as_ref().filter(|_| large < MOST_OBJECTS);
            largest_ground_cover_width = square.map(|cover| {
                widest((MOST_OBJECTS - large) as usize, cover.width(), |width| self.widths(area, &Squares { large: None, cover: Some(cover.with_width(width)) }, stop))
            });
            largest_width = Some(widest_area);
            let cover = self.ground_cover_width().map(|width| (cover, width));
            blocked = Some(too_many(large, area.width(), cover, widest_area, largest_ground_cover_width));
        }
        ObjectCount { kinds, objects, memory, blocked, largest_width, largest_ground_cover_width }
    }

    /// For each object of `squares` the width that a square around the centre of `area` needs to have it.
    fn widths(&self, area: &Area, squares: &Squares, stop: &AtomicBool) -> Vec<f64> {
        self.parts(squares).par_iter()
            .flat_map_iter(|part| {
                let mut widths = Vec::new();
                if !stop.load(Ordering::Relaxed) {
                    self.fill(squares, part, &mut |object| widths.push(area.width_to(object.position.normalize())));
                }
                widths
            })
            .collect()
    }
}

/// The largest width, a multiple of [`WIDTH_STEP`], at which a square has at most `most` objects. `widths_in` gives for each
/// object of a square of this width the width that it needs. The squares grow until one has too many, so the work and the memory do
/// not grow with `width`. If the square of `width` has not too many, the answer is `width`.
fn widest(most: usize, width: f64, widths_in: impl Fn(f64) -> Vec<f64>) -> f64 {
    let mut square = FIRST_WIDTH.min(width);
    loop {
        let mut widths = widths_in(square);
        if widths.len() > most {
            // The first object that is one too many must stay outside.
            let (_, too_many, _) = widths.select_nth_unstable_by(most, f64::total_cmp);
            return ((*too_many / WIDTH_STEP).ceil() - 1.0) * WIDTH_STEP;
        }
        if square >= width {
            return width;
        }
        square = (2.0 * square).min(width);
    }
}

/// Widths are in metres. `cover` has the number and the width of the ground cover.
fn too_many(large: u64, width: f64, cover: Option<(u64, f64)>, largest_width: f64, largest_cover: Option<f64>) -> String {
    let km = |metres: f64| metres / 1000.0;
    let (all, parts) = match cover {
        Some((cover, cover_width)) => (large + cover, format!(" ({large} large ones and {cover} of the ground cover, which is {} km wide)", km(cover_width))),
        None => (large, String::new()),
    };
    let area = largest_cover.map(|width| format!(". Or keep the area and take a ground cover at most {} km wide", km(width))).unwrap_or_default();
    format!(
        "an area {} km wide has {all} objects{parts}, and at most {} million fit. The largest width that fits is {} km{area}",
        km(width), MOST_OBJECTS / 1_000_000, km(largest_width),
    )
}

#[cfg(test)]
mod tests {
    use glam::DVec3;

    use super::*;

    fn area(width: f64) -> Area {
        Area::around(1e6, DVec3::new(1.0, 0.6, 0.3), width, 100.0).unwrap()
    }

    #[test]
    fn three_switches_have_all_four_kinds() {
        let chosen = |choice: ObjectChoice| ObjectKind::ALL.map(|kind| choice.has(kind));
        assert_eq!(chosen(ObjectChoice::default()), [false; 4]);
        assert_eq!(chosen(ObjectChoice { rocks: true, ..Default::default() }), [true, false, false, true]);
        assert_eq!(chosen(ObjectChoice { trees: true, ..Default::default() }), [false, true, false, false]);
        assert_eq!(chosen(ObjectChoice { plants: true, ..Default::default() }), [false, false, true, false]);
        assert!(ObjectChoice { ground_cover_width: Some(1000.0), ..Default::default() }.is_empty());
        for choice in [ObjectChoice { rocks: true, ..Default::default() }, ObjectChoice { trees: true, ..Default::default() }, ObjectChoice { plants: true, ..Default::default() }] {
            assert!(!choice.is_empty(), "{choice:?}");
        }
    }

    #[test]
    fn the_ground_cover_is_a_square_inside_the_area() {
        let width = |area_width: f64, ground_cover_width| {
            ObjectChoice { ground_cover_width, ..Default::default() }.ground_cover(&area(area_width)).map(|cover| cover.map(|cover| cover.width()))
        };
        assert_eq!(width(8000.0, None), Ok(Some(8000.0)));
        assert_eq!(width(8000.0, Some(1000.0)), Ok(Some(1000.0)));
        assert_eq!(width(8000.0, Some(0.0)), Ok(None));
        for wrong in [-1.0, 8000.1, f64::NAN] {
            assert!(width(8000.0, Some(wrong)).unwrap_err().contains("at most the 8 km of the area"), "{wrong}");
        }
        assert!(width(60_000.0, None).unwrap_err().contains("at most 50 km"));
        assert_eq!(width(60_000.0, Some(50_000.0)), Ok(Some(50_000.0)));
    }

    /// One object needs each multiple of 7 m.
    #[test]
    fn the_widest_square_has_the_most_objects_that_fit() {
        let squares = std::cell::RefCell::new(Vec::new());
        let widths_in = |width: f64| {
            squares.borrow_mut().push(width);
            (1_u32..).map(|number| f64::from(number) * 7.0).take_while(|needed| *needed <= width).collect::<Vec<_>>()
        };
        // Object 301 needs 2107 m.
        assert_eq!(widest(300, 1e6, widths_in), 2100.0);
        assert_eq!(squares.take(), [1000.0, 2000.0, 4000.0]);
        // Object 310 needs 2170 m, so a square of 2170 m has one too many.
        assert_eq!(widest(309, 1e6, widths_in), 2160.0);
        assert_eq!(widest(300, 2050.0, widths_in), 2050.0);
        assert_eq!(widest(10, 500.0, widths_in), 70.0);
    }

    #[test]
    fn too_many_objects_say_how_many_and_what_fits() {
        assert_eq!(
            too_many(3_000_000, 10_000.0, Some((9_000_000, 9000.0)), 6420.0, Some(4100.0)),
            "an area 10 km wide has 12000000 objects (3000000 large ones and 9000000 of the ground cover, which is 9 km wide), and at most 5 million fit. \
             The largest width that fits is 6.42 km. Or keep the area and take a ground cover at most 4.1 km wide",
        );
        assert_eq!(too_many(6_000_000, 10_000.0, None, 9000.0, None), "an area 10 km wide has 6000000 objects, and at most 5 million fit. The largest width that fits is 9 km");
    }
}
