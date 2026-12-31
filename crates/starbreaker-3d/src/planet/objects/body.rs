//! The rule for the objects of a body of either planet tech, with the ground that it reads: [`BodyObjects::load`].
//!
//! `plan` counts and places with it. It goes through the ground part by part ([`BodyObjects::parts`]), and each object is of one
//! [`Layer`].

use std::collections::HashMap;

use starbreaker_p4k::MappedP4k;

use super::cells::Cell;
use super::ground_cover::{Grid, Patch};
use super::{ObjectRules, ObjectRulesV5, gather, v5};
use crate::Error;
use crate::planet::{Area, Ground, GroundV5, PlacedObject, PlacedObjects, Planet, PlanetTech};

pub(super) enum BodyObjects {
    V4(Box<(ObjectRules, Ground)>),
    V5(Box<(ObjectRulesV5, GroundV5)>),
}

/// The ground cover is much denser than the large objects, so it can have a smaller square.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Layer {
    Large,
    Cover,
}

/// The square of each layer. `None`: the layer is left out.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Squares {
    pub large: Option<Area>,
    pub cover: Option<Area>,
}

/// A piece of ground with its objects.
pub(super) enum Part {
    Large(Cell),
    Cover((Grid, Patch)),
    /// It has both layers: each needs the other one.
    Both(v5::Cell),
}

impl BodyObjects {
    /// It fails for a body whose ground or objects are not known.
    pub(super) fn load(p4k: &MappedP4k, planet: &Planet) -> Result<Self, Error> {
        Ok(match planet.tech {
            PlanetTech::V4 => Self::V4(Box::new((ObjectRules::load(p4k, planet)?, Ground::load(p4k, planet)?))),
            PlanetTech::V5 => Self::V5(Box::new((ObjectRulesV5::load(p4k, planet)?, GroundV5::load(p4k, planet)?))),
        })
    }

    pub(super) fn has_cover(&self) -> bool {
        match self {
            Self::V4(body) => body.0.cover_grid.is_some(),
            Self::V5(body) => body.0.has_cover,
        }
    }

    /// The parts that can have an object in `squares`. Both have the same centre.
    pub(super) fn parts(&self, squares: &Squares) -> Vec<Part> {
        match self {
            Self::V4(body) => {
                let large = squares.large.iter().flat_map(|area| body.0.cells(area)).map(Part::Large);
                large.chain(squares.cover.iter().flat_map(|area| body.0.patches(area)).map(Part::Cover)).collect()
            }
            Self::V5(body) => {
                let widest = squares.large.iter().chain(&squares.cover).max_by(|one, other| one.width().total_cmp(&other.width()));
                widest.into_iter().flat_map(|area| body.0.cells(area)).map(Part::Both).collect()
            }
        }
    }

    /// Gives the objects of `part` that stand in the square of their layer to `add`.
    pub(super) fn fill(&self, squares: &Squares, part: &Part, add: &mut dyn FnMut(Layer, PlacedObject)) {
        match (self, part, squares) {
            (Self::V4(body), Part::Large(cell), Squares { large: Some(area), .. }) => body.0.fill(&body.1, area, cell, &mut |object| add(Layer::Large, object)),
            (Self::V4(body), Part::Cover(patch), Squares { cover: Some(area), .. }) => body.0.fill_patch(&body.1, area, patch, &mut |object| add(Layer::Cover, object)),
            (Self::V5(body), Part::Both(cell), _) => body.0.fill(&body.1, *cell, &mut |object| {
                let (layer, square) = if object.cover { (Layer::Cover, &squares.cover) } else { (Layer::Large, &squares.large) };
                if square.as_ref().is_some_and(|area| area.contains(object.position.normalize(), 0.0)) {
                    add(layer, object.into());
                }
            }),
            _ => unreachable!("a part comes from this body and from the square of its layer"),
        }
    }

    /// The objects that `fill` gives for each part, with their models.
    pub(super) fn collect(&self, parts: Vec<Part>, fill: impl Fn(&Part, &mut dyn FnMut(PlacedObject)) + Sync) -> PlacedObjects {
        match self {
            Self::V4(body) => body.0.collect(&body.1, parts, fill),
            Self::V5(body) => {
                let mut objects = gather(parts, fill);
                // Only the models that stand somewhere, in the order of the first object of each.
                let (mut models, mut numbers) = (Vec::new(), HashMap::new());
                for object in &mut objects {
                    object.model = *numbers.entry(object.model).or_insert_with(|| {
                        models.push(body.0.models()[object.model as usize].clone());
                        models.len() as u32 - 1
                    });
                }
                PlacedObjects { models, objects, soils: HashMap::new() }
            }
        }
    }
}
