//! The files of the export that a material, a fog volume or a hologram of `scene.blend` is made
//! from: [`PackageFiles`], and [`Package`] with the manifests of the package.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::Path;

use rustc_hash::FxHashMap;
use serde_json::{Map, Value};
use starbreaker_common::export_path;
use starbreaker_nodes::{FaceControls, TextureSlot};
use starbreaker_shadergraph::{parse_graph_value, ShaderGraph};

use super::scene_library_blend_path;
use crate::decomposed::ExistingAssetPaths;
use crate::pipeline::ExportedFile;
use crate::shader_graph::graph_path;
use crate::shader_graph::textures::{PALETTE_DECAL_TEXTURE, RENDER_TO_TEXTURE};

type Loader<'a> = &'a (dyn Fn(&str) -> Option<Vec<u8>> + Sync);

/// The files of the export that the materials are made from.
pub(super) struct PackageFiles<'a> {
    files: HashMap<&'a str, &'a ExportedFile>,
    /// The paths that are in the export root from an earlier export.
    existing: HashSet<&'a str>,
    loader: Option<Loader<'a>>,
    /// The export root. A graph or a texture that is there is not written again, also when the
    /// export overwrites its other files (`shader_graph`).
    root: Option<&'a Path>,
    /// The files that this export wrote to disk and does not hold in memory, and their root.
    streamed: Option<(&'a HashSet<String>, &'a Path)>,
}

impl<'a> PackageFiles<'a> {
    /// `files`: what this export writes. `existing`: the paths that it uses from the export
    /// root as they are, and `loader` reads one of them.
    pub(super) fn new(
        files: impl IntoIterator<Item = &'a ExportedFile>, existing: Option<&'a ExistingAssetPaths>, loader: Option<Loader<'a>>,
        root: Option<&'a Path>,
    ) -> Self {
        Self {
            files: files.into_iter().map(|file| (&*file.relative_path, file)).collect(),
            existing: existing.into_iter().flat_map(|paths| paths.values()).map(|path| &**path).collect(),
            loader,
            root,
            streamed: None,
        }
    }

    /// `paths`: `DecomposedExport::streamed_paths`. `root`: `ExportOptions::stream_output_root`.
    pub(super) fn with_streamed(self, paths: &'a HashSet<String>, root: Option<&'a Path>) -> Self {
        Self { streamed: root.map(|root| (paths, root)), ..self }
    }
}

pub(super) fn text<'r>(record: &'r Map<String, Value>, field: &str) -> Option<&'r str> {
    record.get(field).and_then(Value::as_str)
}

/// One material sidecar.
pub(super) struct Sidecar {
    /// `normalized_export_relative_path`, which the add-on uses as the sidecar's name.
    pub(super) path: String,
    /// The game's material file.
    pub(super) material: Option<String>,
    pub(super) records: Vec<Map<String, Value>>,
}

impl Sidecar {
    pub(super) fn record(&self, index: u32) -> Option<&Map<String, Value>> {
        self.records.iter().find(|record| record.get("index").and_then(Value::as_u64) == Some(u64::from(index)))
    }
}

impl PackageFiles<'_> {
    pub(super) fn bytes(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        if let Some((_, root)) = self.streamed.filter(|(paths, _)| paths.contains(path)) {
            return std::fs::read(root.join(path)).ok().map(Cow::Owned);
        }
        if let Some(file) = self.files.get(path) {
            return Some(Cow::Borrowed(&file.bytes));
        }
        let loaded = self.loader.and_then(|loader| loader(path));
        loaded.or_else(|| std::fs::read(export_path::file(self.root?, path, false).ok()?).ok()).map(Cow::Owned)
    }

    pub(super) fn json(&self, path: &str) -> Option<Value> {
        serde_json::from_slice(&self.bytes(path)?).ok()
    }

    pub(super) fn has(&self, path: &str) -> bool {
        self.files.contains_key(path) || self.existing.contains(path) || self.is_in_root(path)
    }

    fn is_in_root(&self, path: &str) -> bool {
        let file = self.root.and_then(|root| export_path::file(root, path, false).ok());
        file.is_some_and(|file| export_path::file_exists(&file).unwrap_or(false))
    }

    pub(super) fn sidecar(&self, path: &str) -> Option<Sidecar> {
        let Value::Object(mut root) = self.json(path)? else { return None };
        let canonical = text(&root, "normalized_export_relative_path").filter(|path| !path.is_empty()).unwrap_or(path).to_string();
        let material = text(&root, "source_material_path").map(str::to_string);
        let Some(Value::Array(records)) = root.remove("submaterials") else { return None };
        let records = records.into_iter().filter_map(|record| if let Value::Object(record) = record { Some(record) } else { None });
        Some(Sidecar { path: canonical, material, records: records.collect() })
    }
}

/// The manifests of a package.
pub(super) struct Package<'a> {
    pub(super) name: &'a str,
    pub(super) files: &'a PackageFiles<'a>,
    /// `scene.json`.
    pub(super) scene: Value,
    root_palette: Option<String>,
    /// Palette ID -> role, in the order of `palettes.json`.
    palettes: Vec<(String, Option<String>)>,
    /// The face controls of a character.
    pub(super) face: Option<FaceControls>,
}

impl<'a> Package<'a> {
    /// `None`: the package has no manifest, or is a character with controls that cannot be written.
    pub(super) fn read(name: &'a str, files: &'a PackageFiles<'a>) -> Option<Self> {
        let manifest = |file: &str| files.json(&format!("Packages/{name}/{file}"));
        let scene = manifest("scene.json")?;
        let root = scene.get("root_entity")?;
        let face = match root.get("character").and_then(Value::as_object).map(|character| FaceControls::parse(name, character)) {
            Some(Err(reason)) => {
                log::warn!("[blend] the add-on builds the materials of {name}: {reason}");
                return None;
            }
            face => face.and_then(Result::ok),
        };
        let palettes = manifest("palettes.json")?;
        let palettes = palettes.get("palettes")?.as_array()?.iter();
        let palettes = palettes.filter_map(|palette| {
            let field = |name: &str| palette.get(name).and_then(Value::as_str).map(str::to_string);
            Some((field("id")?, field("role")))
        });
        let root_palette = root.get("palette_id").and_then(Value::as_str).map(str::to_string);
        Some(Self { name, files, scene, root_palette, palettes: palettes.collect(), face })
    }

    /// The palette of a surface that asks for `request` (`resolved_palette_id` in the
    /// add-on's `palette.py`). The search for a palette with a similar name is not here.
    pub(super) fn palette(&self, request: Option<&str>) -> Result<Option<&str>, String> {
        let find = |id: &str| self.palettes.iter().find(|(palette, _)| palette == id);
        let requests = [request, self.root_palette.as_deref()];
        if let Some(request) = requests.into_iter().flatten().find(|id| !id.is_empty()) {
            return find(request).map(|(id, _)| Some(&**id)).ok_or_else(|| format!("palette {request} is found by a similar name"));
        }
        let default = self.palettes.iter().find(|(_, role)| role.as_deref() == Some("no_palette_default"));
        Ok(default.map(|(id, _)| &**id))
    }

    /// The graph of the variant, if `refusal` has nothing against it.
    pub(super) fn graph(&self, variant: &str, refusal: fn(&ShaderGraph) -> Option<String>) -> Result<ShaderGraph, String> {
        let path = graph_path(variant);
        let graph = self.files.json(&path).ok_or_else(|| format!("{path} is not in the export"))?;
        let graph = parse_graph_value(graph).map_err(|error| format!("{path}: {error}"))?;
        if graph.variant_key != variant {
            return Err(format!("{path} is for another variant"));
        }
        match refusal(&graph) {
            Some(reason) => Err(reason),
            None => Ok(graph),
        }
    }

    /// The texture slot of each texture that the face choices of a character can fill.
    pub(super) fn texture_slots<'t>(&self, translation: &'t Map<String, Value>) -> FxHashMap<&'t str, TextureSlot<'t>> {
        let entries = translation.get("slot_defaults").and_then(Value::as_object).into_iter().flatten();
        let slots = entries.filter_map(|(input, entry)| {
            let field = |name: &str| entry.get(name).and_then(Value::as_str).filter(|text| !text.is_empty());
            let default = field("image").filter(|path| self.files.has(path));
            Some((&**input, TextureSlot { name: field("slot")?, default: default.map(|path| scene_library_blend_path(self.name, path)) }))
        });
        slots.collect()
    }

    /// The path of each texture, as the images of `scene.blend` name it.
    pub(super) fn textures<'t>(&self, translation: &'t Map<String, Value>) -> Result<FxHashMap<&'t str, String>, String> {
        let textures = translation.get("textures").and_then(Value::as_object).into_iter().flatten();
        textures
            .map(|(input, path)| {
                let path = path.as_str().unwrap_or_default();
                match path {
                    PALETTE_DECAL_TEXTURE => return Err(format!("palette: texture `{input}` is its decal")),
                    RENDER_TO_TEXTURE => return Err(format!("screen: texture `{input}` is the UI of the object")),
                    _ if !self.files.has(path) => return Err(format!("texture `{input}`: no file {path}")),
                    _ => {}
                }
                Ok((&**input, scene_library_blend_path(self.name, path)))
            })
            .collect()
    }
}
