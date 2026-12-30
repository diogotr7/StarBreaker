//! Custom properties that point at materials, a text that has them, and groups in groups: the paint table
//! test file read back in Rust, and the errors the writer must raise.
//! `tests/data/paint_registry_roundtrip.py` checks the same file in Blender.

#[path = "../examples/paint_registry_fixture.rs"]
#[allow(dead_code)]
mod fixture;

use starbreaker_blend::dna::layout;
use starbreaker_blend::{reader::*, *};

fn field(path: &str) -> usize {
    layout("IDProperty").offset(path)
}

/// The properties of a group block, by name.
fn members<'a>(file: &'a BlendFile, group: &Block) -> Vec<(String, Block<'a>)> {
    let members = file.list(group.data, field("data.group"));
    assert_eq!(group.data[field("type")], IDP_GROUP);
    assert_eq!(i32_at(group.data, field("len")) as usize, members.len(), "len");
    let last = members.last().map_or(0, |b| b.old_ptr);
    assert_eq!(ptr_at(group.data, field("data.group") + 8), last, "last");
    members.into_iter().map(|b| (cstr(b.data, field("name"), 64).to_owned(), b)).collect()
}

fn find<'a>(members: &[(String, Block<'a>)], name: &str) -> Block<'a> {
    members.iter().find(|(n, _)| n == name).unwrap_or_else(|| panic!("no property {name:?}")).1
}

#[test]
fn the_registry_is_a_text_with_pointers_to_the_materials() {
    let file = BlendFile::parse(&fixture::fixture()).unwrap();
    let root = file.ids(b"OB").find(|b| b.id_name() == "SB Ship").unwrap();
    let properties = members(&file, &file.block(ptr_at(root.data, ID_PROPERTIES_OFFSET)).unwrap());
    let names: Vec<_> = properties.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["starbreaker_paints", "starbreaker_paint_registry", "starbreaker_active_paint"]);

    let registry = find(&properties, "starbreaker_paint_registry");
    assert_eq!(registry.data[field("type")], IDP_ID);
    let text = file.block(ptr_at(registry.data, field("data.pointer"))).expect("the text is in the file");
    assert_eq!((&text.id_code(), text.id_name()), (b"TX", "SB Paint Materials"));
    let (lines, line) = (file.list(text.data, layout("Text").offset("lines")), layout("TextLine"));
    let [first] = lines[..] else { panic!("{} lines", lines.len()) };
    let characters = file.block(ptr_at(first.data, line.offset("line"))).expect("the characters");
    assert_eq!(cstr(characters.data, 0, characters.data.len()), fixture::TEXT_LINE);
    assert_eq!(i32_at(first.data, line.offset("len")) as usize, fixture::TEXT_LINE.len());

    let registry = members(&file, &file.block(ptr_at(text.data, layout("Text").offset("id.properties"))).unwrap());
    let got: Vec<_> = registry
        .iter()
        .map(|(number, property)| {
            assert_eq!(property.data[field("type")], IDP_ID);
            let target = file.block(ptr_at(property.data, field("data.pointer"))).expect("the target is in the file");
            assert_eq!(&target.id_code(), b"MA");
            (number.as_str(), cstr(target.data, 42, 256)) // ID.name, after the "MA"
        })
        .collect();
    assert_eq!(got, [("0", "SB Mat A"), ("1", "SB Mat B"), ("2", "SB Mat C")]);
}

/// A group in a group in a group, with a text inside, an empty group, and a sibling after them.
#[test]
fn groups_nest_and_keep_their_siblings() {
    let named = |name: &str, value| (name.to_string(), value);
    let inner = IdPropValue::Group(vec![named("text", IdPropValue::String("deep".into())), named("n", IdPropValue::Int(7))]);
    let middle = IdPropValue::Group(vec![named("inner", inner), named("empty", IdPropValue::Group(vec![]))]);
    let mut ptrs = PtrAlloc::new(0x1000);
    let blocks = allocate_idprop_blocks(&mut ptrs, vec![named("middle", middle), named("after", IdPropValue::Int(3))]).unwrap();
    let mut out = BLEND_MAGIC.to_vec();
    write_idprop_blocks(&mut out, &blocks);
    write_block_header(&mut out, b"ENDB", 0, 0, 0, 0);

    let file = BlendFile::parse(&out).unwrap();
    let root = members(&file, &file.block(blocks.root_ptr).unwrap());
    assert_eq!(i32_at(find(&root, "after").data, field("data.val")), 3);
    let middle = members(&file, &find(&root, "middle"));
    assert!(members(&file, &find(&middle, "empty")).is_empty());
    let inner = members(&file, &find(&middle, "inner"));
    assert_eq!(i32_at(find(&inner, "n").data, field("data.val")), 7);
    let text = file.block(ptr_at(find(&inner, "text").data, field("data.pointer"))).expect("the text block");
    assert_eq!(text.data, b"deep\0");
}

#[test]
fn a_material_that_is_not_in_the_file_is_an_error() {
    let materials = [(0x10, build_material("SB Mat A"))];
    let pointers = MaterialPointers::new(&materials).unwrap();
    assert!(pointers.value("SB Mat A").is_ok());
    let missing = MaterialPointerError::NotInFile("SB Mat Z".into());
    assert_eq!(pointers.value("SB Mat Z"), Err(missing));
}

/// A name must say which material it means.
#[test]
fn two_materials_with_one_name_are_an_error() {
    let materials = [(0x10, build_material("SB Mat A")), (0x20, build_material("SB Mat A"))];
    let error = MaterialPointers::new(&materials).unwrap_err();
    assert_eq!(error, MaterialPointerError::Duplicate("SB Mat A".into()));
}
