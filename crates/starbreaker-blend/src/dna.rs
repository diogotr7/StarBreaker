//! Struct layouts by name, read from the embedded Blender 5.1 DNA.
//!
//! [`layout`] finds a struct of `dna1_blender501.bin` ([`crate::DNA1_BYTES`]);
//! [`Record`] is the bytes of one struct, filled by field name (`"id.flag"`
//! reaches into a nested struct, `"data[3].r"` into an array) and written as one block. An unknown field or a
//! wrong field type is a bug in the caller, so it panics instead of writing a
//! byte at the wrong place.

use std::sync::LazyLock;

use rustc_hash::FxHashMap;

use crate::write_block;

/// One field of a struct: where it is and what it holds.
#[derive(Debug, Clone, Copy)]
struct Field {
    offset: usize,
    /// Size in bytes of the whole field, all array elements.
    size: usize,
    /// The DNA type name, `"*"` for every pointer.
    kind: &'static str,
    /// A pointer to a block of pointers (`T **`).
    to_addresses: bool,
}

/// A pointer in a struct, also inside a nested one.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PointerField {
    pub(crate) offset: usize,
    pub(crate) name: &'static str,
    /// It points at a block of pointers.
    pub(crate) to_addresses: bool,
}

/// The layout of one DNA struct.
#[derive(Debug)]
pub struct StructLayout {
    pub name: &'static str,
    /// The struct number block headers use.
    pub sdna_index: u32,
    pub size: usize,
    fields: FxHashMap<&'static str, Field>,
}

static LAYOUTS: LazyLock<FxHashMap<&'static str, StructLayout>> =
    LazyLock::new(|| parse(crate::DNA1_BYTES).expect("the embedded DNA is a valid DNA1 block"));

/// The layout of struct `name`; panics when the embedded DNA has no such struct.
pub fn layout(name: &str) -> &'static StructLayout {
    LAYOUTS.get(name).unwrap_or_else(|| panic!("no DNA struct {name}"))
}

/// The layout with this struct number.
pub(crate) fn layout_at(sdna_index: u32) -> Option<&'static StructLayout> {
    LAYOUTS.values().find(|layout| layout.sdna_index == sdna_index)
}

impl StructLayout {
    /// Every pointer of the struct, in no order.
    pub(crate) fn pointers(&self) -> Vec<PointerField> {
        let mut out = Vec::new();
        for (&name, field) in &self.fields {
            if field.kind == "*" {
                let elements = (field.offset..field.offset + field.size).step_by(8);
                out.extend(elements.map(|offset| PointerField { offset, name, to_addresses: field.to_addresses }));
            } else if let Some(nested) = LAYOUTS.get(field.kind) {
                let inner = nested.pointers();
                for element in (field.offset..field.offset + field.size).step_by(nested.size) {
                    out.extend(inner.iter().map(|pointer| PointerField { offset: element + pointer.offset, ..*pointer }));
                }
            }
        }
        out
    }

    fn field(&self, path: &str) -> Field {
        let (head, rest) = path.split_once('.').map_or((path, None), |(h, r)| (h, Some(r)));
        let (head, element) = match head.strip_suffix(']').and_then(|h| h.split_once('[')) {
            Some((name, index)) => (name, index.parse().unwrap_or_else(|_| panic!("no index in {path}"))),
            None => (head, 0),
        };
        let mut field = *self.fields.get(head).unwrap_or_else(|| panic!("no DNA field {}.{head}", self.name));
        if element > 0 {
            let skipped = element * element_size(field.kind);
            assert!(skipped < field.size, "{}.{path} is past the end of the array", self.name);
            field = Field { offset: field.offset + skipped, size: field.size - skipped, ..field };
        }
        match rest {
            None => field,
            Some(rest) => {
                let inner = layout(field.kind).field(rest);
                Field { offset: field.offset + inner.offset, ..inner }
            }
        }
    }

    /// The byte offset of `path` in the struct.
    pub fn offset(&self, path: &str) -> usize {
        self.field(path).offset
    }
}

/// Size in bytes of one array element of a DNA type.
fn element_size(kind: &str) -> usize {
    match kind {
        "*" | "int64_t" | "uint64_t" | "double" => 8,
        "int" | "float" => 4,
        "short" | "ushort" => 2,
        "char" | "uchar" | "int8_t" => 1,
        kind => layout(kind).size,
    }
}

/// The bytes of one struct, zero until set.
#[derive(Debug, Clone)]
pub struct Record {
    layout: &'static StructLayout,
    data: Vec<u8>,
}

impl Record {
    pub fn new(struct_name: &str) -> Self {
        let layout = layout(struct_name);
        Self { layout, data: vec![0; layout.size] }
    }

    /// A struct whose bytes were built elsewhere.
    pub fn from_bytes(struct_name: &str, data: Vec<u8>) -> Self {
        let layout = layout(struct_name);
        assert_eq!(data.len(), layout.size, "size of DNA struct {struct_name}");
        Self { layout, data }
    }

    fn put(&mut self, path: &str, kinds: &[&str], bytes: &[u8]) -> &mut Self {
        let field = self.layout.field(path);
        assert!(
            kinds.contains(&field.kind) && bytes.len() <= field.size,
            "{}.{path} is {} bytes of {}, got {} bytes for {kinds:?}",
            self.layout.name, field.size, field.kind, bytes.len(),
        );
        self.data[field.offset..field.offset + bytes.len()].copy_from_slice(bytes);
        self
    }

    pub fn ptr(&mut self, path: &str, value: u64) -> &mut Self {
        self.put(path, &["*"], &value.to_le_bytes())
    }

    /// Both ends of a `ListBase` over `items`.
    pub fn list(&mut self, path: &str, items: &[u64]) -> &mut Self {
        let end = |ptr: Option<&u64>| ptr.copied().unwrap_or(0).to_le_bytes();
        self.put(path, &["ListBase"], &[end(items.first()), end(items.last())].concat())
    }

    pub fn i32(&mut self, path: &str, value: i32) -> &mut Self {
        self.put(path, &["int"], &value.to_le_bytes())
    }

    pub fn i16(&mut self, path: &str, value: i16) -> &mut Self {
        self.put(path, &["short"], &value.to_le_bytes())
    }

    pub fn i8(&mut self, path: &str, value: i8) -> &mut Self {
        self.put(path, &["char", "int8_t", "uchar"], &value.to_le_bytes())
    }

    pub fn f32(&mut self, path: &str, value: f32) -> &mut Self {
        self.put(path, &["float"], &value.to_le_bytes())
    }

    /// The first elements of a float array.
    pub fn floats(&mut self, path: &str, values: &[f32]) -> &mut Self {
        let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        self.put(path, &["float"], &bytes)
    }

    /// One number, in the type that the DNA gives the field. Panics when the type cannot hold it.
    pub fn number(&mut self, path: &str, value: f64) -> &mut Self {
        let kind = self.layout.field(path).kind;
        let (min, max) = match kind {
            "float" => return self.f32(path, value as f32),
            "int" => (i64::from(i32::MIN), i64::from(i32::MAX)),
            "short" => (i64::from(i16::MIN), i64::from(i16::MAX)),
            "ushort" => (0, i64::from(u16::MAX)),
            "char" | "int8_t" => (i64::from(i8::MIN), i64::from(i8::MAX)),
            "uchar" => (0, i64::from(u8::MAX)),
            _ => panic!("{}.{path} is {kind}, not a number", self.layout.name),
        };
        let whole = value as i64;
        assert!(whole as f64 == value && (min..=max).contains(&whole), "{}.{path} is {kind}, got {value}", self.layout.name);
        self.put(path, &[kind], &whole.to_le_bytes()[..element_size(kind)])
    }

    /// A NUL-terminated text in a fixed `char` array.
    pub fn text(&mut self, path: &str, value: &str) -> &mut Self {
        self.put(path, &["char"], &[value.as_bytes(), &[0]].concat())
    }

    /// The text of a `char` array.
    pub fn text_value(&self, path: &str) -> &str {
        let field = self.layout.field(path);
        assert_eq!(field.kind, "char", "{}.{path} is no text", self.layout.name);
        let bytes = &self.data[field.offset..field.offset + field.size];
        let end = bytes.iter().position(|&byte| byte == 0).unwrap_or(bytes.len());
        std::str::from_utf8(&bytes[..end]).expect("only `text` writes a text")
    }

    /// A whole number, in the type that the DNA gives the field.
    pub fn whole_number(&self, path: &str) -> i64 {
        let field = self.layout.field(path);
        let bytes = &self.data[field.offset..];
        match field.kind {
            "int" => i64::from(i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
            "short" => i64::from(i16::from_le_bytes([bytes[0], bytes[1]])),
            "char" | "int8_t" => i64::from(bytes[0] as i8),
            "uchar" => i64::from(bytes[0]),
            kind => panic!("{}.{path} is {kind}, no whole number", self.layout.name),
        }
    }

    /// The first element of an array of structs.
    pub fn first_element(&mut self, path: &str, element: &Record) -> &mut Self {
        self.put(path, &[element.layout.name], &element.data)
    }

    /// The bytes, for a block of more than one struct.
    pub(crate) fn into_bytes(self) -> Vec<u8> {
        self.data
    }

    /// Write the struct as one block with the address `ptr`.
    pub fn write(&self, out: &mut dyn crate::BlendSink, code: &[u8; 4], ptr: u64) {
        write_block(out, code, self.layout.sdna_index, ptr, 1, &self.data);
    }
}

/// Read the structs of a `DNA1` block (64-bit pointers).
fn parse(dna: &'static [u8]) -> Option<FxHashMap<&'static str, StructLayout>> {
    let mut at = Cursor { dna, pos: 0 };
    at.tag(b"SDNA")?;
    at.tag(b"NAME")?;
    let names = at.strings()?;
    at.tag(b"TYPE")?;
    let types = at.strings()?;
    at.tag(b"TLEN")?;
    let sizes = types.iter().map(|_| at.u16()).collect::<Option<Vec<_>>>()?;
    at.tag(b"STRC")?;
    let mut layouts = FxHashMap::default();
    for sdna_index in 0..at.u32()? {
        let (type_index, field_count) = (at.u16()?, at.u16()?);
        let (mut fields, mut offset) = (FxHashMap::default(), 0);
        for _ in 0..field_count {
            let (field_type, raw) = (at.u16()?, at.u16()?);
            let raw: &'static str = names.get(raw)?;
            let pointer = raw.starts_with(['*', '(']);
            let (name, dims) = raw.split_at(raw.find('[').unwrap_or(raw.len()));
            let count: usize = dims.split(['[', ']']).filter_map(|n| n.parse::<usize>().ok()).product();
            let size = count * if pointer { 8 } else { *sizes.get(field_type)? };
            let kind = if pointer { "*" } else { types.get(field_type)? };
            fields.insert(name.trim_start_matches(['*', '(']), Field { offset, size, kind, to_addresses: raw.starts_with("**") });
            offset += size;
        }
        let name = *types.get(type_index)?;
        let size = *sizes.get(type_index)?;
        layouts.insert(name, StructLayout { name, sdna_index, size, fields });
    }
    Some(layouts)
}

struct Cursor {
    dna: &'static [u8],
    pos: usize,
}

impl Cursor {
    fn take(&mut self, n: usize) -> Option<&'static [u8]> {
        let bytes = self.dna.get(self.pos..self.pos + n)?;
        self.pos += n;
        Some(bytes)
    }

    /// A section name, at the next multiple of 4.
    fn tag(&mut self, tag: &[u8; 4]) -> Option<()> {
        self.pos = self.pos.next_multiple_of(4);
        (self.take(4)? == tag).then_some(())
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn u16(&mut self) -> Option<usize> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?).into())
    }

    fn strings(&mut self) -> Option<Vec<&'static str>> {
        (0..self.u32()?)
            .map(|_| {
                let rest = self.dna.get(self.pos..)?;
                let text = self.take(rest.iter().position(|&b| b == 0)?)?;
                self.pos += 1;
                std::str::from_utf8(text).ok()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The hand-typed struct numbers and sizes elsewhere in the crate agree with the DNA.
    #[test]
    fn layouts_match_the_known_numbers() {
        for (name, index, size) in [
            ("bNodeTree", crate::SDNA_IDX_BNODE_TREE, crate::BNODE_TREE_SIZE),
            ("bNode", crate::SDNA_IDX_BNODE, crate::BNODE_SIZE),
            ("bNodeSocket", crate::SDNA_IDX_BNODE_SOCKET, crate::BNODE_SOCKET_SIZE),
            ("bNodeLink", crate::SDNA_IDX_BNODE_LINK, crate::BNODE_LINK_SIZE),
            ("bNodeSocketValueVector", crate::SDNA_IDX_BNSV_VECTOR, crate::BNSV_VECTOR_SIZE),
            ("Material", crate::SDNA_IDX_MATERIAL, crate::MATERIAL_SIZE),
        ] {
            assert_eq!((layout(name).sdna_index, layout(name).size), (index, size), "{name}");
        }
        assert_eq!(layout("bNodeSocketValueVector").offset("min"), 20);
        assert_eq!(layout("bNodeTree").offset("tree_interface.root_panel.items_array"), 632 + 32);
        assert_eq!(layout("ID").offset("properties"), crate::ID_PROPERTIES_OFFSET);
        assert_eq!(layout("ChannelDriver").offset("curval"), 288);
    }

    #[test]
    fn a_path_reaches_into_arrays() {
        let blend = layout("ColorBand");
        let (data, element) = (blend.offset("data"), layout("CBData").size);
        assert_eq!(blend.offset("data[3].g"), data + 3 * element + layout("CBData").offset("g"));
        let mut band = Record::new("ColorBand");
        band.number("data[1].pos", 0.5).number("tot", 2.0);
        let at = blend.offset("data[1].pos");
        assert_eq!(band.data[at..at + 4], 0.5f32.to_le_bytes());
        assert_eq!(band.data[blend.offset("tot")], 2);
    }

    #[test]
    fn a_number_fills_an_unsigned_short() {
        let mut mesh = Record::new("Mesh");
        mesh.number("flag", 16640.0);
        let at = layout("Mesh").offset("flag");
        assert_eq!(mesh.data[at..at + 2], 16640u16.to_le_bytes());
    }

    #[test]
    #[should_panic(expected = "Mesh.flag is ushort, got -1")]
    fn a_number_that_does_not_fit_panics() {
        Record::new("Mesh").number("flag", -1.0);
    }

    #[test]
    #[should_panic(expected = "past the end")]
    fn an_element_past_the_array_panics() {
        layout("bNode").offset("location[2]");
    }

    #[test]
    #[should_panic(expected = "bNode.locationn")]
    fn an_unknown_field_panics() {
        Record::new("bNode").f32("locationn", 1.0);
    }

    #[test]
    #[should_panic(expected = "bNode.type is 2 bytes of short")]
    fn a_wrong_type_panics() {
        Record::new("bNode").i32("type", 1);
    }
}
