//! The files of one package that its finished materials are made from (`scene_materials.rs`).
//!
//! [`PackageFiles`] reads a file of the export: a new one, one on disk already, or one of an earlier
//! export. [`Package`] is the package with its palettes: it gives the graph of a variant and the paths
//! of the textures, or why the exporter cannot use them. [`ReadFiles`] keeps the sidecars and graphs
//! that are read.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::Path;

use rustc_hash::FxHashMap;
use serde_json::{Map, Value};
use starbreaker_common::export_path;
use starbreaker_nodes::refusal;
use starbreaker_shadergraph::{parse_graph_value, ShaderGraph};

use super::scene_library_blend_path;
use super::scene_palettes::Palettes;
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
    /// The folder and the paths of the files whose bytes this export has on disk already.
    /// Their [`ExportedFile`] is empty.
    streamed: Option<(&'a Path, &'a HashSet<String>)>,
}

impl<'a> PackageFiles<'a> {
    /// `files`: what this export writes. `existing`: the paths that it uses from the export
    /// root as they are, and `loader` reads one of them.
    pub(super) fn new(
        files: impl IntoIterator<Item = &'a ExportedFile>, existing: Option<&'a ExistingAssetPaths>, loader: Option<Loader<'a>>,
        root: Option<&'a Path>, streamed: Option<(&'a Path, &'a HashSet<String>)>,
    ) -> Self {
        Self {
            files: files.into_iter().map(|file| (&*file.relative_path, file)).collect(),
            existing: existing.into_iter().flat_map(|paths| paths.values()).map(|path| &**path).collect(),
            loader,
            root,
            streamed,
        }
    }
}

pub(super) fn text<'r>(record: &'r Map<String, Value>, field: &str) -> Option<&'r str> {
    record.get(field).and_then(Value::as_str)
}

/// The files that the materials share, each read one time.
#[derive(Default)]
pub(super) struct ReadFiles {
    pub(super) sidecars: HashMap<String, Option<Sidecar>>,
    /// Variant -> its graph, or why no material of it can be written.
    pub(super) graphs: HashMap<String, Result<ShaderGraph, String>>,
}

impl ReadFiles {
    pub(super) fn sidecar<'s>(sidecars: &'s mut HashMap<String, Option<Sidecar>>, files: &PackageFiles, path: &str) -> Option<&'s Sidecar> {
        if !sidecars.contains_key(path) {
            sidecars.insert(path.to_string(), files.sidecar(path));
        }
        sidecars[path].as_ref()
    }
}

/// One material sidecar.
pub(super) struct Sidecar {
    /// `normalized_export_relative_path`, which the add-on uses as the sidecar's name.
    pub(super) path: String,
    records: Vec<Map<String, Value>>,
}

impl Sidecar {
    pub(super) fn record(&self, index: u32) -> Option<&Map<String, Value>> {
        self.records.iter().find(|record| record.get("index").and_then(Value::as_u64) == Some(u64::from(index)))
    }
}

impl PackageFiles<'_> {
    pub(super) fn json(&self, path: &str) -> Option<Value> {
        serde_json::from_slice(&self.bytes(path)?).ok()
    }

    fn bytes(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        if let Some((folder, _)) = self.streamed.filter(|(_, paths)| paths.contains(path)) {
            return std::fs::read(export_path::file(folder, path, false).ok()?).ok().map(Cow::Owned);
        }
        if let Some(file) = self.files.get(path) {
            return Some(Cow::Borrowed(&file.bytes));
        }
        let loaded = self.loader.and_then(|loader| loader(path));
        loaded.or_else(|| std::fs::read(export_path::file(self.root?, path, false).ok()?).ok()).map(Cow::Owned)
    }

    fn has(&self, path: &str) -> bool {
        self.files.contains_key(path) || self.existing.contains(path) || self.is_in_root(path)
    }

    fn is_in_root(&self, path: &str) -> bool {
        let file = self.root.and_then(|root| export_path::file(root, path, false).ok());
        file.is_some_and(|file| export_path::file_exists(&file).unwrap_or(false))
    }

    fn sidecar(&self, path: &str) -> Option<Sidecar> {
        let Value::Object(mut root) = self.json(path)? else { return None };
        let canonical = text(&root, "normalized_export_relative_path").filter(|path| !path.is_empty()).unwrap_or(path).to_string();
        let Some(Value::Array(records)) = root.remove("submaterials") else { return None };
        let records = records.into_iter().filter_map(|record| if let Value::Object(record) = record { Some(record) } else { None });
        Some(Sidecar { path: canonical, records: records.collect() })
    }
}

/// The parts of the package's manifests that a material needs.
pub(super) struct Package<'a> {
    /// Its folder below `Packages/`, which can be in a folder of its own (`<tag>/<ship>`).
    name: &'a str,
    pub(super) files: &'a PackageFiles<'a>,
    pub(super) palettes: Palettes,
}

impl<'a> Package<'a> {
    /// `None`: the package has no manifest, or is a character. The face controls of a
    /// character change its materials, so the add-on builds them.
    pub(super) fn read(name: &'a str, files: &'a PackageFiles<'a>) -> Option<Self> {
        let manifest = |file: &str| files.json(&format!("Packages/{name}/{file}"));
        let scene = manifest("scene.json")?;
        let root = scene.get("root_entity")?;
        if root.get("character").is_some_and(|character| !character.is_null()) {
            return None;
        }
        let palettes = Palettes::read(&manifest("palettes.json")?, root.get("palette_id").and_then(Value::as_str))?;
        Some(Self { name, files, palettes })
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
        let linear = self.files.bytes(path).is_some_and(|png| has_linear_colors(&png));
        Some((scene_library_blend_path(self.name, path), if linear { "Linear Rec.709" } else { "sRGB" }))
    }

    /// The graph of the variant, if a material of it can be written.
    pub(super) fn graph(&self, variant: &str) -> Result<ShaderGraph, String> {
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

/// The mark that the exporter puts in a PNG of linear colours, a `gAMA` chunk of 1.0
/// (`png_color_encoding` in the add-on's `image_encoding.py`).
fn has_linear_colors(png: &[u8]) -> bool {
    let Some(mut chunks) = png.strip_prefix(b"\x89PNG\r\n\x1a\n") else { return false };
    while let Some((length, rest)) = chunks.split_first_chunk::<4>() {
        let length = u32::from_be_bytes(*length) as usize;
        let (Some(kind), Some(data)) = (rest.get(..4), rest.get(4..).and_then(|rest| rest.get(..length))) else { return false };
        match kind {
            b"gAMA" => return data == 100_000_u32.to_be_bytes(),
            b"sRGB" | b"IDAT" | b"IEND" => return false,
            _ => chunks = rest.get(4 + length + 4..).unwrap_or_default(),
        }
    }
    false
}
