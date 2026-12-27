//! Which faces of a relief stamp would close a hole with a host clone: a port of the add-on's
//! `relief_pom_host_foreign_hole.py` at the tag `last-material-builder`, where the rule and its
//! reasons are written.
//!
//! [`mounted_on`] gives the objects of the items mounted on the item of a stamp (only a part of
//! those can be in a hole), [`hole_faces`] the faces that must take no clone.

use std::collections::{BTreeSet, HashMap};
use std::hash::Hash;

use super::arithmetic::sum;

/// A part of the relief that shows: its face, its area, and how far (metres) under the stored
/// stamp its host is (negative: above; infinite: no host), with the object and material of that host.
#[derive(Debug, Clone, Copy)]
pub(super) struct Sample {
    pub(super) face: u32,
    pub(super) area: f64,
    pub(super) depth: f64,
    pub(super) host: Option<(u32, u32)>,
}

/// Sums by key, in the order in which the keys came first, as a `dict` keeps them.
struct Sums<K> {
    places: HashMap<K, usize>,
    sums: Vec<(K, f64)>,
}

impl<K: Copy + Eq + Hash> Sums<K> {
    fn new() -> Self {
        Self { places: HashMap::new(), sums: Vec::new() }
    }

    fn add(&mut self, key: K, value: f64) {
        let place = *self.places.entry(key).or_insert_with(|| {
            self.sums.push((key, 0.0));
            self.sums.len() - 1
        });
        self.sums[place].1 += value;
    }

    fn get(&self, key: K) -> f64 {
        self.places.get(&key).map_or(0.0, |&place| self.sums[place].1)
    }

    fn total(&self) -> f64 {
        sum(self.sums.iter().map(|(_, value)| *value))
    }
}

/// The numbers of the objects whose item is mounted, directly or not, on the item of object
/// `number`. `items`: per object its own item, then the item that one is mounted on, and so on.
pub(super) fn mounted_on<'a>(items: impl Iterator<Item = &'a [u32]>, own: &[u32]) -> BTreeSet<u32> {
    (0..).zip(items).filter(|(_, chain)| chain.len() > own.len() && chain.ends_with(own)).map(|(n, _)| n).collect()
}

/// The faces of one stamp that would close a hole. `lift`: how far above its stored faces the
/// stamp is drawn. `share`: the smallest part of the relief that counts, of the stamp or of a face.
pub(super) fn hole_faces(
    samples: impl Iterator<Item = Sample>,
    mounted: &BTreeSet<u32>,
    lift: f64,
    largest_lift: f64,
    share: f64,
) -> BTreeSet<u32> {
    let (mut faces, mut on_object, mut on_material) = (Sums::new(), Sums::new(), Sums::new());
    let (mut deep, mut deep_material) = (Sums::new(), Sums::new());
    for Sample { face, area, depth, host } in samples {
        faces.add(face, area);
        let Some((object, material)) = host else { continue };
        if largest_lift < depth && depth < f64::INFINITY {
            deep.add((face, object, material), area);
            deep_material.add(material, area);
        } else if -lift <= depth && depth <= largest_lift {
            on_object.add(object, area);
            on_material.add(material, area);
        }
    }
    if on_object.total() <= deep_material.total() {
        return BTreeSet::new();
    }
    let closed = share * faces.total();
    let mut hole = Sums::new();
    for &((face, object, material), area) in &deep.sums {
        if mounted.contains(&object)
            && on_object.get(object) < closed
            && on_material.get(material) < deep_material.get(material)
        {
            hole.add(face, area);
        }
    }
    hole.sums.iter().filter(|&&(face, area)| area >= share * faces.get(face)).map(|&(face, _)| face).collect()
}
