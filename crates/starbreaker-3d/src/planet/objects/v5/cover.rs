//! What lies on the objects of a tech v5 body: [`Surfaces::group`].
//!
//! Each image of the ground names a surface group (rock, gravel, sand, soil or snow), and the group says what covers the objects
//! there. The game takes the image at the point that spawned the object (`ComputeSpawnPointSurfaceGroup`): the group is that of 1,349
//! of 1,351 captured rocks on Nyx I, and the other two stand on the edge of bare rock (WOR-4877). Those rocks lie on gravel and on
//! bare rock. Sand, soil and snow come from the shader and the files alone.

use rayon::prelude::*;
use starbreaker_p4k::MappedP4k;

use super::super::surface::{Covers, Source};
use super::site::Site;
use crate::Error;
use crate::glass::has_flag;
use crate::pipeline::model_materials;
use crate::planet::ground::GroundImage;
use crate::planet::placed::CoverLook;
use crate::planet::{GroundV5Settings, ObjectModel, planet_error};
use crate::shader_graph::takes_cover;

/// The shader flag of a material that bends to the ground.
pub(super) const BENDS: &str = "CONFORM_TO_TERRAIN";
/// The group of an object that bends to the ground. The game has no place for the group of such an object, and its shader takes
/// the first one. No frame checks it.
const BENT_GROUP: usize = 0;

#[derive(Debug)]
pub(super) struct Surfaces {
    covers: Covers,
    /// The group of each ground image, by set.
    rocks: Vec<Vec<usize>>,
    soils: Vec<Vec<usize>>,
    snow: Option<usize>,
    /// For each model whether it bends to the ground.
    bends: Vec<bool>,
}

impl Surfaces {
    /// `file` is the planet data with `source`.
    pub(super) fn load(p4k: &MappedP4k, file: &str, source: Source, settings: &GroundV5Settings, models: &[ObjectModel]) -> Result<Self, Error> {
        let covers = Covers::load(p4k, file, source)?;
        let group = |name: &String| covers.place(name).ok_or_else(|| planet_error(file, format!("no surface group has the name {name} of a ground image")));
        let groups = |names: &[String]| names.iter().map(group).collect::<Result<Vec<_>, _>>();
        Ok(Self {
            rocks: settings.rock_sets.iter().map(|set| groups(&set.surface_groups)).collect::<Result<_, _>>()?,
            soils: settings.soil_sets.iter().map(|set| groups(&set.surface_groups)).collect::<Result<_, _>>()?,
            snow: settings.snow_group.as_ref().map(group).transpose()?,
            // Only a material that shows a cover reads the group. The other materials of a model can bend without it.
            bends: models.par_iter()
                .map(|model| model_materials(p4k, model).is_some_and(|set| set.materials.iter().any(|sub| takes_cover(sub) && has_flag(sub, BENDS))))
                .collect(),
            covers,
        })
    }

    /// Each of `models` under each cover, in the order of [`Self::covered`].
    pub(super) fn models(&self, models: &[ObjectModel]) -> Vec<ObjectModel> {
        models.iter()
            .flat_map(|model| self.covers.materials().map(|cover| ObjectModel { cover: Some(cover.to_owned()), ..model.clone() }))
            .collect()
    }

    /// The place of a model with the cover of `group` in [`Self::models`].
    pub(super) fn covered(&self, model: u32, group: usize) -> u32 {
        model * self.count() as u32 + group as u32
    }

    /// The surface group of an object.
    pub(super) fn group(&self, model: u32, site: &Site) -> usize {
        if self.bends[model as usize] {
            return BENT_GROUP;
        }
        match (site.snow, self.snow, site.ground.image) {
            (true, Some(snow), _) => snow,
            (_, _, GroundImage::Rock { set, image }) => self.rocks[set][image],
            (_, _, GroundImage::Soil { set, image }) => self.soils[set][image],
        }
    }

    /// How the cover of a group lies on an object. `ground` is the colour of the soil there.
    pub(super) fn look(&self, group: usize, ground: [f32; 3]) -> Option<CoverLook> {
        self.covers.look(group, ground).map(|(look, _)| look)
    }

    /// How many surface groups there are.
    pub(super) fn count(&self) -> usize {
        self.covers.materials().len()
    }
}
