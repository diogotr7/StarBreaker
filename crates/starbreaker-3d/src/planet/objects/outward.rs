//! Counts the objects of an area from its centre outward: [`count_outward`].
//!
//! It stops as soon as more objects than fit are certain. So a refusal takes as long as the area that fits, however large the area
//! is. An object counts with the width that a square around the centre needs to have it, and a piece of ground with the least width of
//! its objects.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use rayon::prelude::*;

use super::body::Layer;
use crate::planet::ObjectKind;

/// The widths that fit are multiples of this, in metres.
const WIDTH_STEP: f64 = 10.0;

pub(super) struct Counted {
    /// The objects that were counted: all of them, if they fit.
    pub numbers: HashMap<(Layer, ObjectKind), u64>,
    pub too_many: Option<TooMany>,
}

/// The largest widths at which at most the limit of objects is there, in metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct TooMany {
    pub width: f64,
    /// Of the ground cover alone, with all of the large objects. `None`: they are too many without it, or would be if they stood
    /// as close everywhere as in `width`.
    pub cover_width: Option<f64>,
}

/// The objects that were counted, with the width that each needs.
#[derive(Default)]
struct Tally {
    numbers: HashMap<(Layer, ObjectKind), u64>,
    large: Vec<f64>,
    cover: Vec<f64>,
}

impl Tally {
    fn add(&mut self, layer: Layer, kind: ObjectKind, width: f64) {
        *self.numbers.entry((layer, kind)).or_default() += 1;
        match layer {
            Layer::Large => self.large.push(width),
            Layer::Cover => self.cover.push(width),
        }
    }

    fn join(mut self, mut other: Self) -> Self {
        for (key, number) in other.numbers {
            *self.numbers.entry(key).or_default() += number;
        }
        self.large.append(&mut other.large);
        self.cover.append(&mut other.cover);
        self
    }

    fn objects(&self) -> usize {
        self.large.len() + self.cover.len()
    }

    /// The width of the first object that is one too many.
    fn limit(&self, most: usize) -> Option<f64> {
        (self.objects() > most).then(|| nth([&self.large[..], &self.cover[..]].concat(), most))
    }
}

fn nth(mut widths: Vec<f64>, place: usize) -> f64 {
    *widths.select_nth_unstable_by(place, f64::total_cmp).1
}

/// The largest width that leaves an object outside that needs `width`.
fn below(width: f64) -> f64 {
    ((width / WIDTH_STEP).ceil() - 1.0) * WIDTH_STEP
}

/// `area_width` is that of the area. Each part comes with a width that none of its objects is below. `find` gives the objects of the chosen layers of a part, each with
/// the width that it needs; without `cover` only the large ones are asked for.
pub(super) fn count_outward<T: Send + Sync>(
    most: usize, area_width: f64, mut parts: Vec<(f64, T)>, find: impl Fn(&T, bool, &mut dyn FnMut(Layer, ObjectKind, f64)) + Sync,
) -> Counted {
    // They come from a circle around the area, so some lie outside it.
    parts.retain(|(least, _)| *least <= area_width);
    parts.sort_by(|(one, _), (other, _)| one.total_cmp(other));
    // The threads take the parts in their order until more than `enough` objects are there. No thread waits for another one. The number
    // is how many parts they took.
    let count = |parts: &[(f64, T)], enough: usize, cover: bool| {
        let (next, objects) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let workers = (0..rayon::current_num_threads()).into_par_iter().with_max_len(1);
        let tally = workers.map(|_| {
            let mut tally = Tally::default();
            while objects.load(Ordering::Relaxed) <= enough {
                let Some((_, part)) = parts.get(next.fetch_add(1, Ordering::Relaxed)) else { break };
                let before = tally.objects();
                find(part, cover, &mut |layer, kind, width| tally.add(layer, kind, width));
                objects.fetch_add(tally.objects() - before, Ordering::Relaxed);
            }
            tally
        }).reduce(Tally::default, Tally::join);
        (tally, next.into_inner().min(parts.len()))
    };

    let (mut tally, taken) = count(&parts, most, true);
    let mut rest = &parts[taken..];
    let limit = tally.limit(most).map(|limit| {
        // The objects of the parts from here on need at least as much, so only those before can still lower the limit.
        let (nearer, others) = rest.split_at(rest.partition_point(|(least, _)| *least < limit));
        tally = std::mem::take(&mut tally).join(count(nearer, usize::MAX, true).0);
        rest = others;
        tally.limit(most).unwrap_or(limit)
    });
    let too_many = limit.map(|limit| {
        // The ground cover that fits beside all of the large objects is not wider than the limit, so only the large ones are missing.
        // To count them can take longer than all until here, so an estimate comes first.
        let within = tally.large.iter().filter(|width| **width <= limit).count();
        let mut large = tally.large.len().max((within as f64 * (area_width / limit).powi(2)) as usize);
        if large < most {
            large = tally.large.len() + count(rest, most - tally.large.len(), false).0.large.len();
        }
        let cover_width = (large < most).then(|| below(nth(std::mem::take(&mut tally.cover), most - large)));
        TooMany { width: below(limit), cover_width }
    });
    Counted { numbers: tally.numbers, too_many }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The objects between two widths that are 100 m apart: as many as a square has there if they stand equally close everywhere. One
    /// of 10 is large.
    fn ring(part: u32) -> impl Iterator<Item = (Layer, f64)> {
        let number = 10 * (2 * part + 1);
        (0..number).map(move |at| (if at % 10 == 5 { Layer::Large } else { Layer::Cover }, 100.0 * (f64::from(part) + (f64::from(at) + 0.5) / f64::from(number))))
    }

    /// Counts the objects in a square of `width` metres, with no ground cover beyond `most_cover`. The second number is how many parts it
    /// looked at.
    fn count(most: usize, width: u32, most_cover: f64) -> (Counted, usize) {
        let seen = AtomicUsize::new(0);
        let parts = (0..width / 100).rev().map(|part| (f64::from(part * 100), part)).collect();
        let counted = count_outward(most, width.into(), parts, |part, cover, add| {
            seen.fetch_add(1, Ordering::Relaxed);
            for (layer, at) in ring(*part) {
                match layer {
                    Layer::Large => add(layer, ObjectKind::Tree, at),
                    Layer::Cover if cover && at < most_cover => add(layer, ObjectKind::Plant, at),
                    Layer::Cover => {}
                }
            }
        });
        (counted, seen.into_inner())
    }

    fn fits(width: f64, cover_width: f64) -> usize {
        let square = |layer: Layer| if layer == Layer::Large { width } else { cover_width };
        (0..(width / 100.0).ceil() as u32).flat_map(ring).filter(|(layer, at)| *at <= square(*layer)).count()
    }

    #[test]
    fn objects_that_fit_are_all_counted() {
        let (Counted { numbers, too_many }, _) = count(1000, 1000, f64::INFINITY);
        assert_eq!((numbers[&(Layer::Large, ObjectKind::Tree)], numbers[&(Layer::Cover, ObjectKind::Plant)], too_many), (100, 900, None));
    }

    #[test]
    fn the_widths_are_the_largest_that_fit() {
        for (most, width) in [(999, 1000), (5000, 5000), (2345, 4000), (3, 1000)] {
            let found = count(most, width, f64::INFINITY).0.too_many.unwrap();
            assert!(fits(found.width, found.width) <= most && fits(found.width + 10.0, found.width + 10.0) > most, "{most}: {found:?}");
            match found.cover_width {
                Some(cover) => assert!(fits(width.into(), cover) <= most && fits(width.into(), cover + 10.0) > most, "{most}: {found:?}"),
                None => assert!(fits(width.into(), 0.0) >= most, "{most}"),
            }
        }
        // The ground cover ends at 500 m: 225 of it, then only large objects.
        assert_eq!(count(600, 3000, 500.0).0.too_many.map(|widths| widths.cover_width), Some(None));
    }

    /// The bug: the parts come from a circle around the square, so some lie outside it. The estimate took their width for that of the
    /// area, and the ground cover that fits was missing.
    #[test]
    fn parts_outside_the_area_do_not_make_it_larger() {
        let counted = |parts: u32| {
            let parts = (0..parts).map(|part| (f64::from(part * 100), part)).collect();
            count_outward(600, 1000.0, parts, |part, cover, add| {
                for (layer, at) in ring(*part).filter(|(layer, at)| *at <= 1000.0 && (cover || *layer == Layer::Large)) {
                    add(layer, ObjectKind::Rock, at);
                }
            }).too_many.unwrap()
        };
        assert!(counted(10).cover_width.is_some_and(|cover| fits(1000.0, cover) <= 600 && fits(1000.0, cover + 10.0) > 600));
        assert_eq!(counted(30), counted(10));
    }

    /// The bug: the count of a large area went on over all of it.
    #[test]
    fn a_larger_area_is_refused_with_the_same_work() {
        let together = 2 * rayon::current_num_threads();
        // 5000 objects need 2236 m. There are 500 large ones in it, and 5000 in 7071 m.
        for width in [20_000, 100_000] {
            let (counted, seen) = count(5000, width, f64::INFINITY);
            assert!(seen <= 23 + together && counted.too_many.is_some_and(|widths| widths.cover_width.is_none()), "{width}: {seen}");
        }
    }
}
