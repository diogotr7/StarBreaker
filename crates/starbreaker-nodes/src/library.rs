//! The node groups and images of one `scene.blend`: [`Library`].
//!
//! Materials share both, so each is made one time, at its first use. [`Library::write`]
//! writes them after the materials are known, without those that no material uses: the
//! tree of a hologram card has copies of its groups (`card.rs`), and so has a relief decal (`group_copy.rs`).

use std::collections::VecDeque;

use rustc_hash::{FxHashMap, FxHashSet};
use starbreaker_blend::dna::Record;
use starbreaker_blend::node_tree::{NodeGroup, NodeTree, NodeTreeError, SocketRef};
use starbreaker_blend::{allocate_idprop_blocks, build_image_tile, build_image_with_tile, write_block, write_idprop_blocks, IdPropBlocks, IdPropValue, PtrAlloc};
use starbreaker_shadergraph::{Encoding, GraphInput};

use crate::builder::Builder;
use crate::fixed;
use crate::group_copy::GroupCopy;

/// `Image.source` `IMA_SRC_GENERATED` with `Image.type` `IMA_TYPE_UV_TEST`: Blender makes the pixels.
const GENERATED: (i16, i16) = (4, 2);
/// `IMA_ALPHA_CHANNEL_PACKED`: colour and alpha are the stored values.
const ALPHA_CHANNEL_PACKED: i8 = 2;
/// `IMA_ALPHA_STRAIGHT`: Blender's own choice for a PNG.
const ALPHA_STRAIGHT: i8 = 0;
/// `ID_FLAG_FAKEUSER`.
const ID_FAKE_USER: i16 = 1 << 9;
/// The tile number of an image with one tile.
const FIRST_TILE: i32 = 1001;
const PROP_STORED_VALUES: &str = "starbreaker_stored_values";
const PROP_SOURCE_TIME: &str = "starbreaker_source_mtime_ns";
const PROP_PACKED_ALPHA: &str = "starbreaker_image_packed_alpha";
/// The mark of the one image of [`ImageKind::Empty`].
const PROP_NO_IMAGE: &str = "starbreaker_render_target_no_image";
const NO_IMAGE_NAME: &str = "SB Render Target No Image";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ImageKind {
    /// A file as a graph reads it: the colour of a texel does not depend on its alpha.
    Stored,
    /// A colour file as a palette reads it.
    Color,
    /// A texture whose colour does not depend on its alpha, which is another value: a glow or a
    /// projected decal (`_load_image_for_color_space` with `channel_packed`).
    PackedAlpha,
    /// The picture of a hologram card, with the settings of an image that Blender has just loaded.
    Canvas,
    /// One pixel with all channels 0: a texture input that has no image (`render_target_no_image`).
    Empty,
}

/// An image that a node reads, with its settings.
#[derive(Debug, Clone)]
pub struct Image {
    pub(crate) ptr: u64,
    tile_ptr: u64,
    properties: Option<IdPropBlocks>,
    pub name: String,
    /// Relative to the `.blend` file (`//...`). Empty: the file is in the `.blend` file, or the image is no file.
    pub path: String,
    /// Blender's name of the colour space.
    pub color_space: &'static str,
    kind: ImageKind,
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

/// Metres in one Blender unit of the scene that shows the materials.
#[derive(Debug, Clone, Copy)]
struct MetersPerUnit(f64);

impl Default for MetersPerUnit {
    fn default() -> Self {
        Self(1.0)
    }
}

#[derive(Debug, Default)]
pub struct Library {
    meters_per_unit: MetersPerUnit,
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
    /// Group -> its shared copy of this kind, or itself when it needs none.
    pub(crate) copies: FxHashMap<(u64, GroupCopy), u64>,
}

impl Library {
    /// For a scene in which one Blender unit is not one metre, as that of a planet. The materials can be in another file.
    pub fn with_meters_per_unit(meters: f64) -> Self {
        Self { meters_per_unit: MetersPerUnit(meters), ..Self::default() }
    }

    /// `length` in metres. It is an output of a Camera Data node, which counts in Blender units.
    pub(crate) fn in_meters(&self, builder: &mut Builder, length: SocketRef) -> SocketRef {
        let MetersPerUnit(meters) = self.meters_per_unit;
        if meters == 1.0 { length } else { builder.number("MULTIPLY", &[length.into(), meters.into()], "Metres") }
    }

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

    /// The datablock address of the image that `input` reads from the file `path`. `None`: no image.
    pub(crate) fn image(&mut self, ptrs: &mut PtrAlloc, path: Option<&str>, input: &GraphInput) -> u64 {
        match path {
            Some(path) => self.image_file(ptrs, path, color_space(input), ImageKind::Stored),
            None => self.image_file(ptrs, "", "Non-Color", ImageKind::Empty),
        }
    }

    /// The datablock address of the image of the file `path` with these settings.
    pub(crate) fn image_file(&mut self, ptrs: &mut PtrAlloc, path: &str, color_space: &'static str, kind: ImageKind) -> u64 {
        if let Some(image) = self.find_image_file(path, color_space, kind) {
            return image;
        }
        let file = path.rsplit('/').next().unwrap_or(path);
        let wanted = match kind {
            ImageKind::Stored => format!("{file} (stored)"),
            ImageKind::Color | ImageKind::PackedAlpha | ImageKind::Canvas => file.to_string(),
            ImageKind::Empty => NO_IMAGE_NAME.to_string(),
        };
        let free = |wanted: &str| free_name(wanted, |name| self.images.iter().any(|image| image.name == name));
        let mut name = free(&wanted);
        if kind == ImageKind::PackedAlpha {
            // The name that Blender gives the image when it loads it, with an addition.
            name = free(&format!("{name} [packed alpha]"));
        }
        // The time of the file is not final yet, so it is empty.
        let time = (PROP_SOURCE_TIME, IdPropValue::String(String::new()));
        let marks = match kind {
            ImageKind::Stored => vec![(PROP_STORED_VALUES, IdPropValue::Bool(true))],
            ImageKind::Color => vec![time],
            ImageKind::PackedAlpha => vec![time, (PROP_PACKED_ALPHA, IdPropValue::Bool(true))],
            ImageKind::Canvas => Vec::new(),
            ImageKind::Empty => vec![(PROP_NO_IMAGE, IdPropValue::Bool(true))],
        };
        let properties = allocate_idprop_blocks(ptrs, marks.into_iter().map(|(name, value)| (name.to_string(), value)).collect());
        self.push_image(ptrs, Image { ptr: 0, tile_ptr: 0, properties, name, path: path.to_string(), color_space, kind, fake_user: false, packed: None })
    }

    fn find_image_file(&self, path: &str, color_space: &str, kind: ImageKind) -> Option<u64> {
        let same = |image: &&Image| image.packed.is_none() && image.path == path && image.color_space == color_space && image.kind == kind;
        self.images.iter().find(same).map(|image| image.ptr)
    }

    /// The image that `input` reads from the file `path`, if a material has asked for it before.
    pub(crate) fn find_image(&self, path: &str, input: &GraphInput) -> Option<u64> {
        self.find_image_file(path, color_space(input), ImageKind::Stored)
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
        let (color_space, kind) = (color_space(input), ImageKind::Stored);
        self.push_image(ptrs, Image { ptr: 0, tile_ptr: 0, properties, name, path: String::new(), color_space, kind, fake_user: false, packed })
    }

    /// Add an image whose file is in the `.blend` file and that no graph reads. Gives its address.
    /// The caller calls [`Library::use_tree`] with each tree that reads it.
    pub fn add_packed_image(
        &mut self, ptrs: &mut PtrAlloc, name: &str, file: Vec<u8>, color_space: &'static str, properties: Vec<(String, IdPropValue)>,
    ) -> u64 {
        let packed = Some(PackedFile { ptrs: std::array::from_fn(|_| ptrs.alloc()), bytes: file });
        let properties = allocate_idprop_blocks(ptrs, properties);
        let name = free_name(name, |name| self.images.iter().any(|image| image.name == name));
        self.push_image(ptrs, Image { ptr: 0, tile_ptr: 0, properties, name, path: String::new(), color_space, kind: ImageKind::Color, fake_user: false, packed })
    }

    /// Write what `tree` reads: it is the finished tree of a material that this crate did not finish.
    pub fn use_tree(&mut self, tree: &NodeTree) {
        self.mark_used(tree);
    }

    /// Give the image its addresses.
    fn push_image(&mut self, ptrs: &mut PtrAlloc, image: Image) -> u64 {
        let ptr = ptrs.alloc();
        self.images.push(Image { ptr, tile_ptr: ptrs.alloc(), ..image });
        ptr
    }

    /// Write each used group and image as a datablock of its own. Do not call it between
    /// another datablock and its data.
    pub fn write(&self, out: &mut dyn starbreaker_blend::BlendSink) -> Result<(), NodeTreeError> {
        self.images().for_each(|image| image.write(out));
        self.groups().try_for_each(|group| group.write(out))
    }

    /// Write the groups and images that `trees` use, as [`write`](Self::write). Their order comes
    /// from the trees alone, not from the other materials of the library.
    pub fn write_used_by<'t>(&self, out: &mut Vec<u8>, trees: impl IntoIterator<Item = &'t NodeTree>) -> Result<(), NodeTreeError> {
        let (mut seen, mut images, mut groups) = (FxHashSet::default(), Vec::new(), Vec::new());
        let mut todo: VecDeque<&NodeTree> = trees.into_iter().collect();
        while let Some(tree) = todo.pop_front() {
            for ptr in tree.nodes().iter().map(|node| node.id_ptr).filter(|&ptr| ptr != 0) {
                if !seen.insert(ptr) {
                    continue;
                }
                match self.with_ptr(ptr) {
                    Some(group) => {
                        groups.push(&self.groups[group]);
                        todo.push_back(&self.groups[group].tree);
                    }
                    None => images.extend(self.images.iter().find(|image| image.ptr == ptr)),
                }
            }
        }
        images.into_iter().for_each(|image| image.write(out));
        groups.into_iter().try_for_each(|group| group.write(out))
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

    /// The one image with all channels 0, which has no file.
    pub fn is_empty(&self) -> bool {
        self.kind == ImageKind::Empty
    }

    /// The graphs read the values of the file as they are.
    pub fn stored_values(&self) -> bool {
        self.kind == ImageKind::Stored
    }

    fn write(&self, out: &mut dyn starbreaker_blend::BlendSink) {
        let image = build_image_with_tile(&self.name, &self.path, self.tile_ptr, self.color_space);
        let mut image = Record::from_bytes("Image", image);
        image
            .i8("alpha_mode", if matches!(self.kind, ImageKind::Color | ImageKind::Canvas) { ALPHA_STRAIGHT } else { ALPHA_CHANNEL_PACKED })
            .ptr("id.properties", self.properties.as_ref().map_or(0, |p| p.root_ptr));
        let mut tile = Record::from_bytes("ImageTile", build_image_tile());
        if self.kind == ImageKind::Empty {
            image.i16("source", GENERATED.0).i16("type", GENERATED.1);
            // 0 of `gen_type`: one colour, `gen_color`, which stays 0.
            tile.i32("gen_x", 1).i32("gen_y", 1).i8("gen_type", 0).i16("gen_depth", 32);
        }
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
        tile.write(out, b"DATA", self.tile_ptr);
        if let Some(PackedFile { ptrs: [item, file, data], bytes }) = &self.packed {
            Record::new("ImagePackedFile").ptr("packedfile", *file).i32("tile_number", FIRST_TILE).write(out, b"DATA", *item);
            Record::new("PackedFile").i32("size", bytes.len() as i32).ptr("data", *data).write(out, b"DATA", *file);
            write_block(out, b"DATA", 0, *data, 1, bytes);
        }
    }
}
