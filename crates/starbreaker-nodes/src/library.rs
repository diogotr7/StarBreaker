//! The node groups and images of one `scene.blend`: [`Library`].
//!
//! Materials share both, so each is made one time, at its first use, and
//! [`Library::write`] writes them all after the materials are known.

use rustc_hash::FxHashMap;
use starbreaker_blend::dna::Record;
use starbreaker_blend::node_tree::{NodeGroup, NodeTreeError};
use starbreaker_blend::{allocate_idprop_blocks, build_image_tile, build_image_with_tile, write_idprop_blocks, IdPropBlocks, IdPropValue, PtrAlloc};
use starbreaker_shadergraph::{Encoding, GraphInput};

use crate::fixed;

/// `IMA_ALPHA_CHANNEL_PACKED`: colour and alpha are the stored values.
const ALPHA_CHANNEL_PACKED: i8 = 2;
/// `IMA_ALPHA_STRAIGHT`: Blender's own choice for a PNG.
const ALPHA_STRAIGHT: i8 = 0;
const PROP_STORED_VALUES: &str = "starbreaker_stored_values";

const PROP_SOURCE_TIME: &str = "starbreaker_source_mtime_ns";

/// An image file, as the graphs read it (`_translated_image` in `importer/translated.py`) or as
/// a palette does (`_image_node` in `importer/materials.py`).
#[derive(Debug, Clone)]
pub struct Image {
    ptr: u64,
    tile_ptr: u64,
    properties: Option<IdPropBlocks>,
    pub name: String,
    /// Relative to the `.blend` file (`//...`).
    pub path: String,
    pub color_space: &'static str,
    /// The colour of a texel does not depend on its alpha. Only a graph reads an image so.
    stored_values: bool,
}

#[derive(Debug, Default)]
pub struct Library {
    pub(crate) groups: Vec<NodeGroup>,
    /// Name -> index in `groups` and the key of a graph group.
    names: FxHashMap<String, (usize, Option<String>)>,
    /// Variant -> its stage groups.
    pub(crate) variants: FxHashMap<String, Vec<usize>>,
    images: Vec<Image>,
}

impl Library {
    pub fn is_empty(&self) -> bool {
        self.groups.is_empty() && self.images.is_empty()
    }

    pub fn groups(&self) -> &[NodeGroup] {
        &self.groups
    }

    pub fn images(&self) -> &[Image] {
        &self.images
    }

    /// The group with this name.
    pub(crate) fn group(&self, name: &str) -> Option<usize> {
        self.names.get(name).map(|(index, _)| *index)
    }

    /// Another variant has a group with this name or a stage or region of it.
    pub(crate) fn is_taken(&self, name: &str, key: &str) -> bool {
        self.names.iter().any(|(other, (_, other_key))| {
            other.strip_prefix(name).is_some_and(|rest| rest.is_empty() || rest.starts_with(' ')) && other_key.as_deref() != Some(key)
        })
    }

    pub(crate) fn insert(&mut self, group: NodeGroup, key: Option<&str>) -> usize {
        let index = self.groups.len();
        self.names.insert(group.name().to_string(), (index, key.map(str::to_string)));
        self.groups.push(group);
        index
    }

    /// The fixed group with this name.
    pub(crate) fn fixed(&mut self, ptrs: &mut PtrAlloc, name: &str) -> usize {
        self.group(name).unwrap_or_else(|| {
            let group = fixed::build(ptrs, name);
            self.insert(group, None)
        })
    }

    /// The datablock address of the image that `input` reads from the file `path`.
    pub(crate) fn image(&mut self, ptrs: &mut PtrAlloc, path: &str, input: &GraphInput) -> u64 {
        let color_space = if input.encoding == Some(Encoding::Srgb) { "sRGB" } else { "Non-Color" };
        self.image_file(ptrs, path, color_space, true)
    }

    /// The datablock address of a colour image with the alpha mode that Blender gives a new one.
    pub(crate) fn color_image(&mut self, ptrs: &mut PtrAlloc, path: &str, color_space: &'static str) -> u64 {
        self.image_file(ptrs, path, color_space, false)
    }

    fn image_file(&mut self, ptrs: &mut PtrAlloc, path: &str, color_space: &'static str, stored_values: bool) -> u64 {
        let same = |image: &&Image| image.path == path && image.color_space == color_space && image.stored_values == stored_values;
        if let Some(image) = self.images.iter().find(same) {
            return image.ptr;
        }
        let file = path.rsplit('/').next().unwrap_or(path);
        let wanted = if stored_values { format!("{file} (stored)") } else { file.to_string() };
        let taken = |name: &str| self.images.iter().any(|image| image.name == name);
        let name = std::iter::once(wanted.clone())
            .chain((1..).map(|n| format!("{wanted}.{n:03}")))
            .find(|name| !taken(name))
            .expect("the numbers have no end");
        // The add-on writes the time of the file: it is not final yet (`stamp_exporter_images`).
        let property = if stored_values {
            (PROP_STORED_VALUES.to_string(), IdPropValue::Bool(true))
        } else {
            (PROP_SOURCE_TIME.to_string(), IdPropValue::String(String::new()))
        };
        let image = Image {
            ptr: ptrs.alloc(),
            tile_ptr: ptrs.alloc(),
            properties: allocate_idprop_blocks(ptrs, vec![property]),
            name,
            path: path.to_string(),
            color_space,
            stored_values,
        };
        self.images.push(image);
        self.images[self.images.len() - 1].ptr
    }

    /// Write each group and image as a datablock of its own. Do not call it between
    /// another datablock and its data.
    pub fn write(&self, out: &mut Vec<u8>) -> Result<(), NodeTreeError> {
        self.images.iter().for_each(|image| image.write(out));
        self.groups.iter().try_for_each(|group| group.write(out))
    }
}

impl Image {
    fn write(&self, out: &mut Vec<u8>) {
        let image = build_image_with_tile(&self.name, &self.path, self.tile_ptr, self.color_space);
        Record::from_bytes("Image", image)
            .i8("alpha_mode", if self.stored_values { ALPHA_CHANNEL_PACKED } else { ALPHA_STRAIGHT })
            .ptr("id.properties", self.properties.as_ref().map_or(0, |p| p.root_ptr))
            .write(out, b"IM\0\0", self.ptr);
        if let Some(properties) = &self.properties {
            write_idprop_blocks(out, properties);
        }
        Record::from_bytes("ImageTile", build_image_tile()).write(out, b"DATA", self.tile_ptr);
    }
}
