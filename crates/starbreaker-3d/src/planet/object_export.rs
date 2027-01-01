//! The rocks, trees and plants in the package of an area: [`ObjectFiles::of`].
//!
//! The models are a package of their own in the folder of the area, which `scene.blend` links. So each model is stored one
//! time, however many objects show it. After the full models come their simpler levels ([`Detail`]).

use std::collections::HashMap;
use std::path::Path;

use glam::DVec3;
use serde_json::{Value as Json, json};
use starbreaker_datacore::database::Database;
use starbreaker_p4k::MappedP4k;

use super::{Area, Detail, ObjectPlan, PlacedObjects, Planet, planet_error};
use crate::Error;
use crate::pipeline::blend_assembly::{Place, PlacedScene};
use crate::pipeline::{DecomposedExport, ExportFormat, ExportKind, ExportOptions, ModelLibrary, ObjectAir, export_models};

/// The objects of a package and the files with their models.
pub(super) struct ObjectFiles<'a> {
    plan: &'a ObjectPlan,
    placed: PlacedObjects,
    detail: Detail,
    /// `None`: no object stands in the area.
    models: Option<(DecomposedExport, ModelLibrary)>,
}

impl<'a> ObjectFiles<'a> {
    /// `package` is the folder of the area below `Packages/`. The objects come with the export root. `air` is what their
    /// materials have in front of them.
    pub(super) fn of(
        p4k: &MappedP4k, db: &Database, planet: &Planet, area: &Area, package: &str, (plan, root): (&'a ObjectPlan, &Path), air: ObjectAir,
    ) -> Result<Self, Error> {
        if !plan.is_of(planet, area) {
            return Err(planet_error(&planet.container, "the objects were counted for another area"));
        }
        let placed = plan.place()?;
        let detail = Detail::of(p4k, &placed.models)?;
        let options = ExportOptions {
            kind: ExportKind::Decomposed,
            format: ExportFormat::Blend,
            lod_level: 0,
            // Full size: the shader cuts the leaves at the alpha of a texture, and a smaller one makes a far tree a smooth blob.
            texture_mip: 0,
            shader_graphs: true,
            decomposed_package_subdir: Some(package.to_owned()),
            decomposed_output_root: Some(root.to_owned()),
            object_air: Some(air),
            ..ExportOptions::default()
        };
        let models = (!placed.models.is_empty()).then(|| export_models(db, p4k, "models", &detail.models, &options)).transpose()?;
        Ok(Self { plan, placed, detail, models })
    }

    /// `origin` is the origin of the scene, in metres from the centre of the body and in its axes. `place` has the turn of
    /// these axes in the scene.
    pub(super) fn scene(&self, origin: DVec3, place: Place) -> Option<PlacedScene<'_>> {
        self.models.as_ref().map(|(_, library)| PlacedScene { placed: &self.placed, library, levels: &self.detail.levels, origin, place })
    }

    /// The record `planet.objects`.
    pub(super) fn record(&self) -> Json {
        let mut counts = vec![0_u64; self.placed.models.len()];
        for object in &self.placed.objects {
            counts[object.model as usize] += 1;
        }
        let models: Vec<Json> = self.placed.models.iter().zip(counts).enumerate()
            .map(|(number, (model, objects))| json!({
                "geometry": model.geometry, "material": model.material, "cover": model.cover, "objects": objects, "levels": self.detail.record(number),
            }))
            .collect();
        json!({
            "kinds": self.plan.count().kinds,
            "ground_cover_width": self.plan.ground_cover_width(),
            "models_file": self.models.as_ref().map(|(_, library)| &library.blend),
            "models": models,
        })
    }

    /// `export` with the files of the models. Both can have the same file of the game.
    pub(super) fn add_to(self, mut export: DecomposedExport) -> Result<DecomposedExport, Error> {
        let Some((models, _)) = self.models else { return Ok(export) };
        let places: HashMap<String, usize> = export.files.iter().enumerate().map(|(place, file)| (file.relative_path.to_lowercase(), place)).collect();
        for file in models.files {
            match places.get(&file.relative_path.to_lowercase()) {
                None => export.files.push(file),
                Some(place) if export.files[*place].bytes == file.bytes => {}
                Some(_) => return Err(Error::Other(format!("the planet and the models of its objects have two different files {}", file.relative_path))),
            }
        }
        export.streamed_paths.extend(models.streamed_paths);
        Ok(export)
    }
}
