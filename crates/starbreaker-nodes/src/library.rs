//! The node groups and images of one `scene.blend`: [`Library`].
//!
//! Materials share both, so each is made one time, at its first use. [`Library::write`]
//! writes them after the materials are known, without those that no material uses: the
//! tree of a hologram card has copies of its groups (`card.rs`).

use rustc_hash::{FxHashMap, FxHashSet};
use starbreaker_blend::dna::Record;
use starbreaker_blend::node_tree::{NodeGroup, NodeTree, NodeTreeError};
use starbreaker_blend::{allocate_idprop_blocks, build_image_tile, build_image_with_tile, write_block, write_idprop_blocks, IdPropBlocks, IdPropValue, PtrAlloc};
use starbreaker_shadergraph::{Encoding, GraphInput};

use crate::fixed;

/// `IMA_ALPHA_STRAIGHT`, the mode of an image that Blender has just loaded.
const ALPHA_STRAIGHT: i8 = 0;
/// `IMA_ALPHA_CHANNEL_PACKED`: colour and alpha are the stored values.
const ALPHA_CHANNEL_PACKED: i8 = 2;
/// `ID_FLAG_FAKEUSER`.
const ID_FAKE_USER: i16 = 1 << 9;
/// The tile number of an image with one tile.
const FIRST_TILE: i32 = 1001;
const PROP_STORED_VALUES: &str = "starbreaker_stored_values";

/// An image file with its settings.
#[derive(Debug, Clone)]
pub struct Image {
    pub(crate) ptr: u64,
    tile_ptr: u64,
    properties: Option<IdPropBlocks>,
    pub name: String,
    /// Relative to the `.blend` file (`//...`). Empty: the file is in the `.blend` file.
    pub path: String,
    /// Blender's name of the colour space.
    pub color_space: &'static str,
    /// The graphs read the values of the file as they are (`_translated_image` in `importer/translated.py`).
    pub stored_values: bool,
    /// Blender keeps the image also when no node uses it.
    pub fake_user: bool,
    packed: Option<PackedFile>,
}

/// A file inside the `.blend` file, with the addresses of its `ImagePackedFile`, `PackedFile` and bytes.
#[derive(Debug, Clone)]
struct PackedFile {
    ptrs: [u64; 3],
    bytes: Vec<u8>,
}

#[derive(Debug, Default)]
pub struct Library {
    pub(crate) groups: Vec<NodeGroup>,
    /// Name -> index in `groups` and the key of a graph group.
    names: FxHashMap<String, (usize, Option<String>)>,
    /// Variant -> its stage groups.
    pub(crate) variants: FxHashMap<String, Vec<usize>>,
    pub(crate) images: Vec<Image>,
    /// The addresses of the groups and images that the materials use.
    pub(crate) used: FxHashSet<u64>,
    /// Image -> the index of its mip group.
    pub(crate) mip_groups: FxHashMap<u64, usize>,
}

impl Library {
    pub fn is_empty(&self) -> bool {
        self.used.is_empty()
    }

    /// The groups that a material uses, also inside another group.
    pub fn groups(&self) -> impl Iterator<Item = &NodeGroup> {
        self.groups.iter().filter(|group| self.used.contains(&group.ptr()))
    }

    /// The images that a material uses, and those that Blender keeps without a user.
    pub fn images(&self) -> impl Iterator<Item = &Image> {
        self.images.iter().filter(|image| image.fake_user || self.used.contains(&image.ptr))
    }

    /// Write what `tree` uses: it is the finished tree of a material.
    pub(crate) fn mark_used(&mut self, tree: &NodeTree) {
        let mut todo: Vec<u64> = tree.nodes().iter().map(|node| node.id_ptr).collect();
        while let Some(ptr) = todo.pop() {
            if ptr != 0
                && self.used.insert(ptr)
                && let Some(group) = self.with_ptr(ptr)
            {
                todo.extend(self.groups[group].tree.nodes().iter().map(|node| node.id_ptr));
            }
        }
    }

    /// The group at this address. `None`: it is an image.
    pub(crate) fn with_ptr(&self, ptr: u64) -> Option<usize> {
        self.groups.iter().position(|group| group.ptr() == ptr)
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

    /// `wanted`, or Blender's `wanted.001` when a group has that name.
    pub(crate) fn free_group_name(&self, wanted: &str) -> String {
        free_name(wanted, |name| self.names.contains_key(name))
    }

    /// The key of a graph group.
    pub(crate) fn key(&self, group: usize) -> Option<&str> {
        self.names.get(self.groups[group].name())?.1.as_deref()
    }

    /// The datablock address of the image that `input` reads from the file `path`.
    pub(crate) fn image(&mut self, ptrs: &mut PtrAlloc, path: &str, input: &GraphInput) -> u64 {
        self.image_file(ptrs, path, color_space(input), true)
    }

    /// The datablock address of the image of the file `path` with these settings.
    pub(crate) fn image_file(&mut self, ptrs: &mut PtrAlloc, path: &str, color_space: &'static str, stored_values: bool) -> u64 {
        if let Some(image) = self.find_image_file(path, color_space, stored_values) {
            return image;
        }
        let file = path.rsplit('/').next().unwrap_or(path);
        let wanted = if stored_values { format!("{file} (stored)") } else { file.to_string() };
        let name = free_name(&wanted, |name| self.images.iter().any(|image| image.name == name));
        let mark = stored_values.then(|| (PROP_STORED_VALUES.to_string(), IdPropValue::Bool(true)));
        let properties = allocate_idprop_blocks(ptrs, mark.into_iter().collect());
        self.push_image(ptrs, Image { ptr: 0, tile_ptr: 0, properties, name, path: path.to_string(), color_space, stored_values, fake_user: false, packed: None })
    }

    fn find_image_file(&self, path: &str, color_space: &str, stored_values: bool) -> Option<u64> {
        let same = |image: &&Image| image.path == path && image.color_space == color_space && image.stored_values == stored_values;
        self.images.iter().find(same).map(|image| image.ptr)
    }

    /// The image that `input` reads from the file `path`, if a material has asked for it before.
    pub(crate) fn find_image(&self, path: &str, input: &GraphInput) -> Option<u64> {
        self.find_image_file(path, color_space(input), true)
    }

    /// Keep the image at `ptr` also when no node uses it. Gives its name.
    pub(crate) fn keep_image(&mut self, ptr: u64) -> String {
        let image = self.images.iter_mut().find(|image| image.ptr == ptr).expect("the image is in the library");
        image.fake_user = true;
        image.name.clone()
    }

    /// Add an image whose file is in the `.blend` file, with the colour space of `input`.
    pub(crate) fn packed_image(
        &mut self, ptrs: &mut PtrAlloc, name: String, file: Vec<u8>, input: &GraphInput, properties: Vec<(String, IdPropValue)>,
    ) -> u64 {
        let packed = Some(PackedFile { ptrs: std::array::from_fn(|_| ptrs.alloc()), bytes: file });
        let properties = allocate_idprop_blocks(ptrs, properties);
        let color_space = color_space(input);
        self.push_image(ptrs, Image { ptr: 0, tile_ptr: 0, properties, name, path: String::new(), color_space, stored_values: true, fake_user: false, packed })
    }

    /// Give the image its addresses.
    fn push_image(&mut self, ptrs: &mut PtrAlloc, image: Image) -> u64 {
        let ptr = ptrs.alloc();
        self.images.push(Image { ptr, tile_ptr: ptrs.alloc(), ..image });
        ptr
    }

    /// Write each used group and image as a datablock of its own. Do not call it between
    /// another datablock and its data.
    pub fn write(&self, out: &mut Vec<u8>) -> Result<(), NodeTreeError> {
        self.images().for_each(|image| image.write(out));
        self.groups().try_for_each(|group| group.write(out))
    }
}

/// `wanted`, or `wanted.001` and so on when it is taken.
fn free_name(wanted: &str, taken: impl Fn(&str) -> bool) -> String {
    let numbered = (1..).map(|n| format!("{wanted}.{n:03}"));
    std::iter::once(wanted.to_string()).chain(numbered).find(|name| !taken(name)).expect("the numbers have no end")
}

/// Blender's name of the colour space of an input.
fn color_space(input: &GraphInput) -> &'static str {
    if input.encoding == Some(Encoding::Srgb) { "sRGB" } else { "Non-Color" }
}

impl Image {
    /// The address of the datablock.
    pub fn ptr(&self) -> u64 {
        self.ptr
    }

    fn write(&self, out: &mut Vec<u8>) {
        let image = build_image_with_tile(&self.name, &self.path, self.tile_ptr, self.color_space);
        let mut image = Record::from_bytes("Image", image);
        image
            .i8("alpha_mode", if self.stored_values { ALPHA_CHANNEL_PACKED } else { ALPHA_STRAIGHT })
            .ptr("id.properties", self.properties.as_ref().map_or(0, |p| p.root_ptr));
        if self.fake_user {
            image.i16("id.flag", ID_FAKE_USER);
        }
        if let Some(packed) = &self.packed {
            image.list("packedfiles", &packed.ptrs[..1]);
        }
        image.write(out, b"IM\0\0", self.ptr);
        if let Some(properties) = &self.properties {
            write_idprop_blocks(out, properties);
        }
        Record::from_bytes("ImageTile", build_image_tile()).write(out, b"DATA", self.tile_ptr);
        if let Some(PackedFile { ptrs: [item, file, data], bytes }) = &self.packed {
            Record::new("ImagePackedFile").ptr("packedfile", *file).i32("tile_number", FIRST_TILE).write(out, b"DATA", *item);
            Record::new("PackedFile").i32("size", bytes.len() as i32).ptr("data", *data).write(out, b"DATA", *file);
            write_block(out, b"DATA", 0, *data, 1, bytes);
        }
    }
}
