//! The paint table test file: a ship root that points at a text whose custom properties point at materials.
//!
//! `paint_registry_fixture <out.blend>` writes the root `SB Ship`, its parts `SB Hull`
//! and `SB Wing`, the text `SB Paint Materials` with the registry, and three materials. Only the registry uses `SB Mat C`.
//! `tests/data/paint_registry_roundtrip.py` opens it in Blender, purges, saves, opens
//! and appends it; `tests/paint_registry.rs` reads the same file in Rust.

#[path = "node_tree_fixture.rs"]
#[allow(dead_code)]
mod node_tree_fixture;

use node_tree_fixture::{blend_file, Content};
use starbreaker_blend::*;

pub const TEXT_LINE: &str = "Keep this text.";
/// The materials, in registry order.
pub const MATERIALS: [&str; 3] = ["SB Mat A", "SB Mat B", "SB Mat C"];

fn main() {
    let path = std::env::args().nth(1).expect("usage: paint_registry_fixture <out.blend>");
    std::fs::write(path, fixture()).expect("the test file is written");
}

/// The whole test file.
pub fn fixture() -> Vec<u8> {
    blend_file(|ptrs| ship(ptrs).expect("the registry names materials of this file"))
}

fn named(name: &str, value: IdPropValue) -> (String, IdPropValue) {
    (name.to_string(), value)
}

fn ship(ptrs: &mut PtrAlloc) -> Result<Content, MaterialPointerError> {
    let materials: Vec<(u64, Vec<u8>)> = MATERIALS.iter().map(|name| (ptrs.alloc(), build_material(name))).collect();
    let pointers = MaterialPointers::new(&materials)?;
    let mut registry = Vec::new();
    for (number, name) in MATERIALS.iter().enumerate() {
        registry.push((number.to_string(), pointers.value(name)?));
    }
    let paints = r#"{"schema": 1, "paints": [{"id": "sb_a", "name": "A", "authored": true}, {"id": "sb_c", "name": "C", "authored": false}], "objects": 2, "slots": 3}"#;

    let mut content = Content { objects: Vec::new(), blocks: Vec::new() };
    let text = write_text(&mut content.blocks, ptrs, "SB Paint Materials", TEXT_LINE, registry);
    let root = ptrs.alloc();
    let properties = allocate_idprop_blocks(ptrs, vec![
        named("starbreaker_paints", IdPropValue::String(paints.to_string())),
        named("starbreaker_paint_registry", IdPropValue::Text(text)),
        named("starbreaker_active_paint", IdPropValue::String("sb_a".to_string())),
    ])
    .expect("the root has properties");
    let object = build_empty_object_with_properties(
        "SB Ship", [0.0; 3], [1.0, 0.0, 0.0, 0.0], [1.0; 3], 0, properties.root_ptr);
    write_block(&mut content.blocks, b"OB\0\0", SDNA_IDX_OBJECT, root, 1, &object);
    write_idprop_blocks(&mut content.blocks, &properties);
    content.objects.push(root);

    for (name, slots, paint_1, hidden) in [("SB Hull", vec![0, 1], vec![2, 1], None), ("SB Wing", vec![0], vec![2], Some(vec![0, 1]))] {
        let [object, mesh, object_mat, matbits, mesh_mat] = std::array::from_fn(|_| ptrs.alloc());
        let count = slots.len();
        let slot_ptrs: Vec<u64> = slots.iter().map(|&slot| materials[slot as usize].0).collect();
        let mut properties = vec![
            named("starbreaker_paint_slots_0", IdPropValue::IntArray(slots)),
            named("starbreaker_paint_slots_1", IdPropValue::IntArray(paint_1)),
        ];
        properties.extend(hidden.map(|hidden| named("starbreaker_paint_hidden", IdPropValue::IntArray(hidden))));
        let properties = allocate_idprop_blocks(ptrs, properties).expect("a part has properties");
        let mut data = build_object(name, mesh, object_mat, matbits, count as i32, properties.root_ptr);
        write_ptr(&mut data, 496, root); // parent
        write_block(&mut content.blocks, b"OB\0\0", SDNA_IDX_OBJECT, object, 1, &data);
        write_idprop_blocks(&mut content.blocks, &properties);
        write_block(&mut content.blocks, b"DATA", 0, object_mat, count as u32, &build_mat_ptr_array_from_ptrs(&slot_ptrs));
        write_block(&mut content.blocks, b"DATA", 0, matbits, count as u32, &vec![1; count]); // 1 = the object's material
        let data = build_mesh(name, 0, 0, 0, 0, 0, 0, mesh_mat, count as i16, 0, 0, 0, 0);
        write_block(&mut content.blocks, b"ME\0\0", SDNA_IDX_MESH, mesh, 1, &data);
        write_block(&mut content.blocks, b"DATA", 0, mesh_mat, count as u32, &build_mat_ptr_array(count));
        content.objects.push(object);
    }
    for (material, data) in &materials {
        write_block(&mut content.blocks, b"MA\0\0", SDNA_IDX_MATERIAL, *material, 1, data);
    }
    Ok(content)
}
