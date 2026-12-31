//! Which objects the package of an area gets, and whether they fit: [`plan_objects`].
//!
//! The rocks, trees and plants are three switches ([`ObjectChoice`]). The ground cover is much denser than the large
//! objects, so it can have a smaller square of its own. Inside its square every object is there: too many objects are an
//! error with the width that fits, and never a thinner forest.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use starbreaker_p4k::MappedP4k;

use super::body::{BodyObjects, Layer, Part, Squares};
use super::outward::{Counted, TooMany, count_outward};
use crate::Error;
use crate::planet::{Area, ObjectKind, PlacedObject, PlacedObjects, Planet, planet_error};

/// The most objects of a package. Cycles rendered 5 million small plants with 6.8 GB of main memory (WOR-4696), and that many
/// rocks need about 18 GB. A choice, not game data.
const MOST_OBJECTS: u64 = 5_000_000;
/// The widest square of ground cover, in metres. It has 180 million cells to look at, also where nothing grows. A choice, not
/// game data.
const WIDEST_GROUND_COVER: f64 = 50_000.0;
/// What a package with objects does not have, for the user. The command line and the app show it.
pub const OBJECTS_NOTE: &str = "Not in the package: objects along rivers and on cliffs and river banks, plants and minerals to harvest, creatures and decals.
Not compared with the game: coasts, places that the game keeps free (around outposts) and ice. On bodies of planet tech V4 also models with a random lean, on those of V5 also rocks in snow.";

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

/// How many objects a package would have. If they are blocked, the count stopped early: the numbers and the memory are those of the
/// objects until there, and there are more.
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
    /// too many, at least if they stand as close everywhere as near the centre, or there is no ground cover.
    pub largest_ground_cover_width: Option<f64>,
}

/// The objects of an area, counted but not placed.
pub struct ObjectPlan {
    /// The container of the body.
    container: String,
    choice: ObjectChoice,
    squares: Squares,
    body: BodyObjects,
    count: ObjectCount,
}

/// Counts the objects of `choice` in `area`. It fails for a body whose ground or objects are not known and for a ground cover that
/// does not fit the area. Too many objects are no error here: [`ObjectCount::blocked`] says so.
///
/// It looks at each point where an object can stand, from the centre outward, until more objects than fit are certain: a forest of 6 km takes
/// about a second, after the ground tiles are read, and a hundred kilometres with few objects take minutes. When `stop` is set, it ends
/// soon and fails.
pub fn plan_objects(p4k: &MappedP4k, planet: &Planet, area: &Area, choice: ObjectChoice, stop: &AtomicBool) -> Result<ObjectPlan, Error> {
    let body = BodyObjects::load(p4k, planet)?;
    let cover = if body.has_cover() { choice.ground_cover(area).map_err(|reason| planet_error(&planet.container, reason))? } else { None };
    let squares = Squares { large: Some(area.clone()), cover };
    let empty = ObjectCount { kinds: BTreeMap::new(), objects: 0, memory: 0, blocked: None, largest_width: None, largest_ground_cover_width: None };
    let mut plan = ObjectPlan { container: planet.container.clone(), choice, squares, body, count: empty };
    plan.count = plan.counted(area, MOST_OBJECTS, stop);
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

    /// The objects. It fails when they are over the limit.
    pub(in crate::planet) fn place(&self) -> Result<PlacedObjects, Error> {
        if let Some(reason) = &self.count.blocked {
            return Err(planet_error(&self.container, reason));
        }
        Ok(self.body.collect(self.body.parts(&self.squares), |part, add| self.fill(&self.squares, part, &mut |_, object| add(object))))
    }

    /// Gives the chosen objects of `part` to `add`.
    fn fill(&self, squares: &Squares, part: &Part, add: &mut dyn FnMut(Layer, PlacedObject)) {
        self.body.fill(squares, part, &mut |layer, object| if self.choice.has(object.kind) { add(layer, object) });
    }

    /// More than `most` objects are blocked. After `stop` is set, the parts that are left have no objects, so the numbers are too
    /// small.
    pub(super) fn counted(&self, area: &Area, most: u64, stop: &AtomicBool) -> ObjectCount {
        let large_only = Squares { cover: None, ..self.squares.clone() };
        let parts = self.body.parts(&self.squares).into_iter().map(|part| (self.body.least_width(area, &part), part)).collect();
        let Counted { numbers, too_many } = count_outward(most as usize, area.width(), parts, |part, cover, add| {
            if !stop.load(Ordering::Relaxed) {
                self.body.find(if cover { &self.squares } else { &large_only }, part, &mut |layer, kind, up| {
                    if self.choice.has(kind) {
                        add(layer, kind, area.width_to(up));
                    }
                });
            }
        });
        let kinds: BTreeMap<_, _> = ObjectKind::ALL.into_iter()
            .filter(|kind| self.choice.has(*kind))
            .map(|kind| (kind.plural(), [Layer::Large, Layer::Cover].iter().filter_map(|layer| numbers.get(&(*layer, kind))).sum()))
            .collect();
        ObjectCount {
            kinds,
            objects: numbers.values().sum(),
            memory: numbers.iter().map(|((_, kind), number)| number * memory_per_object(*kind)).sum(),
            blocked: too_many.map(|widths| reason(area.width(), most, widths)),
            largest_width: too_many.map(|widths| widths.width),
            largest_ground_cover_width: too_many.and_then(|widths| widths.cover_width),
        }
    }
}

/// Why an area `width` metres wide is refused.
fn reason(width: f64, most: u64, TooMany { width: fits, cover_width }: TooMany) -> String {
    let km = |metres: f64| metres / 1000.0;
    let cover = cover_width.map(|width| format!(". Or keep the area and take a ground cover at most {} km wide", km(width))).unwrap_or_default();
    format!("an area {} km wide has more than {} million objects, and no more fit. The largest width that fits is {} km{cover}", km(width), most as f64 / 1e6, km(fits))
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

    #[test]
    fn too_many_objects_say_what_fits() {
        assert_eq!(
            reason(10_000.0, MOST_OBJECTS, TooMany { width: 6420.0, cover_width: Some(4100.0) }),
            "an area 10 km wide has more than 5 million objects, and no more fit. The largest width that fits is 6.42 km. \
             Or keep the area and take a ground cover at most 4.1 km wide",
        );
        assert_eq!(
            reason(10_000.0, MOST_OBJECTS, TooMany { width: 9000.0, cover_width: None }),
            "an area 10 km wide has more than 5 million objects, and no more fit. The largest width that fits is 9 km",
        );
    }
}
