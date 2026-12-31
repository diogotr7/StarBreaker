//! The files of the export that a material, a fog volume or a hologram of `scene.blend` is made
//! from: [`PackageFiles`], and [`Package`] with the manifests and palettes of the package.
//! [`ReadFiles`] keeps the sidecars and graphs that are read.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::Path;

use rustc_hash::FxHashMap;
use serde_json::{Map, Value};
use starbreaker_common::export_path;
use starbreaker_nodes::{refusal, type_scatters, FaceControls, TextureSlot};
use starbreaker_shadergraph::{parse_graph_value, ShaderGraph};

use super::holo_volumes::PngImage;
use super::{scene_library_blend_path, sidecar_default_palette_id};
use super::scene_palettes::Palettes;
use crate::decomposed::ExistingAssetPaths;
use crate::pipeline::{ExportedFile, ObjectAir};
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
    /// `ExportOptions::object_air`.
    pub(super) object_air: Option<&'a ObjectAir>,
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
            object_air: None,
        }
    }

    /// `paths`: `DecomposedExport::streamed_paths`. `root`: `ExportOptions::stream_output_root`.
    pub(super) fn with_streamed(self, paths: &'a HashSet<String>, root: Option<&'a Path>) -> Self {
        Self { streamed: root.map(|root| (paths, root)), ..self }
    }

    pub(super) fn with_object_air(self, object_air: Option<&'a ObjectAir>) -> Self {
        Self { object_air, ..self }
    }
}

pub(super) fn text<'r>(record: &'r Map<String, Value>, field: &str) -> Option<&'r str> {
    record.get(field).and_then(Value::as_str)
}

/// Variant -> its graph, with the reason if no material of it can be written; or why it has none.
type Graphs = HashMap<String, Result<(ShaderGraph, Option<String>), String>>;

/// The files that the materials share, each read one time.
#[derive(Default)]
pub(super) struct ReadFiles {
    pub(super) sidecars: HashMap<String, Option<Sidecar>>,
    pub(super) graphs: Graphs,
}

impl ReadFiles {
    pub(super) fn sidecar<'s>(sidecars: &'s mut HashMap<String, Option<Sidecar>>, files: &PackageFiles, path: &str) -> Option<&'s Sidecar> {
        if !sidecars.contains_key(path) {
            sidecars.insert(path.to_string(), files.sidecar(path));
        }
        sidecars[path].as_ref()
    }

    pub(super) fn graph<'s>(graphs: &'s mut Graphs, package: &Package, variant: &str) -> &'s Result<(ShaderGraph, Option<String>), String> {
        graphs.entry(variant.to_string()).or_insert_with(|| {
            let graph = package.graph(variant)?;
            let reason = refusal(&graph);
            Ok((graph, reason))
        })
    }

    /// The material of this record scatters light by random walk. `None`: it has no graph that can
    /// be read.
    pub(super) fn scatters(&mut self, package: &Package, path: &str, source_id: u32) -> Option<bool> {
        let record = Self::sidecar(&mut self.sidecars, package.files, path)?.record(source_id)?;
        let translation = record.get("shader_graph").filter(|_| !record.contains_key("missing_data"))?.as_object()?;
        let (graph, _) = Self::graph(&mut self.graphs, package, text(translation, "variant_key")?).as_ref().ok()?;
        Some(type_scatters(graph.outputs.lighting_type))
    }
}

/// One material sidecar.
pub(super) struct Sidecar {
    /// `normalized_export_relative_path`: the sidecar's name.
    pub(super) path: String,
    /// The game's material file.
    pub(super) material: Option<String>,
    /// The palette ID of its `DefaultPalette`.
    pub(super) default_palette: Option<String>,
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
        let root = self.json(path)?;
        let default_palette = sidecar_default_palette_id(&root);
        let Value::Object(mut root) = root else { return None };
        let canonical = text(&root, "normalized_export_relative_path").filter(|path| !path.is_empty()).unwrap_or(path).to_string();
        let material = text(&root, "source_material_path").map(str::to_string);
        let Some(Value::Array(records)) = root.remove("submaterials") else { return None };
        let records = records.into_iter().filter_map(|record| if let Value::Object(record) = record { Some(record) } else { None });
        Some(Sidecar { path: canonical, material, default_palette, records: records.collect() })
    }
}

/// The manifests of a package.
pub(super) struct Package<'a> {
    /// Its folder below `Packages/`, which can be in a folder of its own (`<tag>/<ship>`).
    pub(super) name: &'a str,
    pub(super) files: &'a PackageFiles<'a>,
    /// `scene.json`.
    pub(super) scene: Value,
    pub(super) palettes: Palettes,
    /// The face controls of a character.
    pub(super) face: Option<FaceControls>,
}

impl<'a> Package<'a> {
    /// `None`: the package has no manifest, or is a character with controls that cannot be written.
    pub(super) fn read(name: &'a str, files: &'a PackageFiles<'a>) -> Option<Self> {
        let manifest = |file: &str| files.json(&format!("Packages/{name}/{file}"));
        let scene = manifest("scene.json")?;
        let root = scene.get("root_entity")?;
        // The add-on names the group of the controls after the folder.
        let folder = name.rsplit('/').next().unwrap_or(name);
        let face = match root.get("character").and_then(Value::as_object).map(|character| FaceControls::parse(folder, character)) {
            Some(Err(reason)) => {
                log::warn!("[blend] the materials of {name} are not finished: {reason}");
                return None;
            }
            face => face.and_then(Result::ok),
        };
        let palettes = Palettes::read(&manifest("palettes.json")?, root.get("palette_id").and_then(Value::as_str))?;
        Some(Self { name, files, scene, palettes, face })
    }

    /// The package is a character.
    pub(super) fn is_character(&self) -> bool {
        self.scene["root_entity"]["character"].is_object()
    }

    /// The name of the package in the add-on (`PackageBundle.package_name`).
    pub(super) fn folder_name(&self) -> &'a str {
        self.name.rsplit('/').next().unwrap_or(self.name)
    }

    /// The decal texture of a palette, as the images of `scene.blend` name it, with its colour
    /// space. `None`: the export has no file of it.
    pub(super) fn palette_decal(&self, palette: &Map<String, Value>) -> Option<(String, &'static str)> {
        let path = decal_texture(palette)?;
        if !self.files.has(path) {
            return None;
        }
        let image = self.files.bytes(path).and_then(|png| PngImage::read(&png));
        Some((scene_library_blend_path(self.name, path), image.map_or("sRGB", |image| image.color_space)))
    }

    /// The graph of the variant.
    pub(super) fn graph(&self, variant: &str) -> Result<ShaderGraph, String> {
        let path = graph_path(variant);
        let graph = self.files.json(&path).ok_or_else(|| format!("{path} is not in the export"))?;
        let graph = parse_graph_value(graph).map_err(|error| format!("{path}: {error}"))?;
        if graph.variant_key != variant {
            return Err(format!("{path} is for another variant"));
        }
        Ok(graph)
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

    /// The path of each texture, as the images of `scene.blend` name it. `None`: an image with
    /// all channels 0. `picture`: the UI on the object.
    pub(super) fn textures<'t>(
        &self, translation: &'t Map<String, Value>, palette: Option<&Map<String, Value>>, is_active: bool, picture: Option<&str>,
    ) -> Result<FxHashMap<&'t str, Option<String>>, String> {
        let textures = translation.get("textures").and_then(Value::as_object).into_iter().flatten();
        textures
            .map(|(input, path)| {
                let path = path.as_str().unwrap_or_default();
                let file = match path {
                    // An object that no UI draws into has an empty render target.
                    RENDER_TO_TEXTURE => picture.filter(|path| self.files.has(path)),
                    PALETTE_DECAL_TEXTURE => match palette.and_then(decal_texture) {
                        None if is_active && palette.is_some_and(has_no_decal) => None,
                        None => return Err(format!("palette: texture `{input}` is its decal, and it has none")),
                        file => file,
                    },
                    _ => Some(path),
                };
                if let Some(path) = file.filter(|path| !self.files.has(path)) {
                    return Err(format!("texture `{input}`: no file {path}"));
                }
                Ok((&**input, file.map(|path| scene_library_blend_path(self.name, path))))
            })
            .collect()
    }
}

/// The graph reads the decal of the palette, and the palette names none.
pub(super) fn lacks_palette_decal(translation: &Map<String, Value>, palette: Option<&Map<String, Value>>) -> bool {
    let mut textures = translation.get("textures").and_then(Value::as_object).into_iter().flatten();
    textures.any(|(_, path)| path == PALETTE_DECAL_TEXTURE) && palette.and_then(decal_texture).is_none()
}

/// The decal texture of a palette (`decal_texture` of the add-on's `PaletteRecord`).
fn decal_texture(palette: &Map<String, Value>) -> Option<&str> {
    let decal = palette.get("decal")?;
    ["export_path", "source_path"].into_iter().filter_map(|field| decal.get(field)?.as_str()).find(|path| !path.is_empty())
}

/// The game's palette names no decal texture (`palette_authors_no_decal`). A record that does not
/// say so has missing data.
fn has_no_decal(palette: &Map<String, Value>) -> bool {
    palette.get("decal").is_some_and(|decal| decal.get("source_path").is_some()) && decal_texture(palette).is_none()
}
