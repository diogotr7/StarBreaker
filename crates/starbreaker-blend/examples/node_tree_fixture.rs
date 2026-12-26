//! The node tree test file: every feature of `starbreaker_blend::node_tree`.
//!
//! `node_tree_fixture <out.blend>` writes two lamps ([`lamps`]) and the material
//! `SB Test Material` ([`material`]), which uses the shared group `SB Test Group`
//! twice. `tests/data/node_tree_roundtrip.py` opens it in Blender, saves it, opens
//! it again and compares it with its own table. `tests/node_tree.rs` reads the same
//! file in Rust.

use starbreaker_blend::dna::Record;
use starbreaker_blend::node_tree::{DriverVariable, NodeGroup, NodeTree, NodeTreeError, SocketValue, NODE_DO_OUTPUT};
use starbreaker_blend::*;

fn main() {
    let path = std::env::args().nth(1).expect("usage: node_tree_fixture <out.blend>");
    std::fs::write(path, fixture()).expect("the test file is written");
}

/// The whole test file.
pub fn fixture() -> Vec<u8> {
    blend_file(|ptrs| {
        let mut content = lamps(ptrs);
        material(&mut content.blocks, ptrs).expect("the test material is valid");
        content
    })
}

/// The IDs a test file adds to its empty scene: lamp objects for the scene's
/// collection, and the finished ID blocks.
pub struct Content {
    pub objects: Vec<u64>,
    pub blocks: Vec<u8>,
}

/// A whole `.blend` file: one Cycles scene holding what `content` builds.
pub fn blend_file(content: impl FnOnce(&mut PtrAlloc) -> Content) -> Vec<u8> {
    let mut ptrs = PtrAlloc::new(0x10_0000);
    let content = content(&mut ptrs);
    let [scene, view_layer, collection, layer_collection, tools, curve] = std::array::from_fn(|_| ptrs.alloc());
    let links: Vec<u64> = content.objects.iter().map(|_| ptrs.alloc()).collect();
    let bases: Vec<u64> = content.objects.iter().map(|_| ptrs.alloc()).collect();
    let near = |v: &[u64], i: usize| (i.checked_sub(1).map_or(0, |p| v[p]), v.get(i + 1).copied().unwrap_or(0));
    let ends = |v: &[u64]| (v.first().copied().unwrap_or(0), v.last().copied().unwrap_or(0));

    let mut out = BLEND_MAGIC.to_vec();
    write_block(&mut out, b"GLOB", SDNA_IDX_FILE_GLOBAL, 0x10, 1, &build_file_global(STARTUP_UI_SCREEN_PTR, scene, view_layer));
    out.extend(startup_ui_prefix_bytes());
    let scene_data = build_scene_with_motion_blur_curve_and_properties(
        "Scene", view_layer, collection, tools, curve, 0, 0, "CYCLES");
    write_block(&mut out, b"SC\0\0", SDNA_IDX_SCENE, scene, 1, &scene_data);
    write_block(&mut out, b"DATA", 0, curve, 3, &build_motion_blur_shutter_curve_points());
    write_block(&mut out, b"DATA", SDNA_IDX_TOOL_SETTINGS, tools, 1, &build_tool_settings());
    let (first, last) = ends(&bases);
    let mut layer = build_view_layer("ViewLayer", first, layer_collection);
    write_ptr(&mut layer, 96, last);
    write_block(&mut out, b"DATA", SDNA_IDX_VIEW_LAYER, view_layer, 1, &layer);
    for (i, (&base, &object)) in bases.iter().zip(&content.objects).enumerate() {
        let (prev, next) = near(&bases, i);
        let mut data = build_base(object);
        write_ptr(&mut data, 0, next);
        write_ptr(&mut data, 8, prev);
        write_block(&mut out, b"DATA", SDNA_IDX_BASE, base, 1, &data);
    }
    write_block(&mut out, b"DATA", SDNA_IDX_LAYER_COLLECTION, layer_collection, 1, &build_layer_collection(collection));
    let (first, last) = ends(&links);
    write_block(&mut out, b"DATA", SDNA_IDX_COLLECTION, collection, 1, &build_master_collection(first, last, 0, 0));
    for (i, (&link, &object)) in links.iter().zip(&content.objects).enumerate() {
        let (prev, next) = near(&links, i);
        write_block(&mut out, b"DATA", SDNA_IDX_COLLECTION_OBJECT, link, 1, &build_collection_object_linked(object, prev, next));
    }
    out.extend(content.blocks);
    write_block(&mut out, b"DNA1", SDNA_IDX_DNA1, 0x01, 1, DNA1_BYTES);
    write_block_header(&mut out, b"ENDB", 0, 0, 0, 0);
    out
}

/// A spot with gobo, distance window and clip box, and a panel with a spot cone:
/// together they use every lamp node the exporter writes.
pub fn lamps(ptrs: &mut PtrAlloc) -> Content {
    let mut content = Content { objects: Vec::new(), blocks: Vec::new() };
    let clip = LampClipBox {
        origin: [-3.0, -3.0, -4.0],
        to_box: [[1.0 / 6.0, 0.0, 0.0], [0.0, 1.0 / 6.0, 0.0], [0.0, 0.0, 0.25]],
        fade_min: [0.1, 0.0, 0.0],
        fade_max: [0.9, 1.0, 1.0],
    };
    let window = LightWindow { bulb_radius_m: 0.1, attenuation_tweak: 1.0, radius_m: 8.0, fade_fraction: 0.5 };
    let cone = PlanarCone { cos_outer: 0.5, half_size: [0.2, 0.1] };
    let panel = PlanarWindow { radius_m: 8.0, fade_fraction: 0.5, cone: Some(cone) };
    for (name, x, kind) in [("SB Spot", -1.0, 2), ("SB Panel", 1.0, 4)] {
        let [object, lamp, tree, image] = std::array::from_fn(|_| ptrs.alloc());
        let spot = 1.2;
        let mut data = build_lamp_with_node_tree(name, kind, [1.0, 0.9, 0.8], 200.0, 0.05, 40.0, spot, 0.2, 6500.0, false, tree);
        if kind == 4 {
            set_lamp_area_rectangle(&mut data, 0.4, 0.2);
        }
        let at = build_lamp_object(name, lamp, [x, 0.0, 2.0], [1.0, 0.0, 0.0, 0.0], [1.0; 3], 0);
        write_block(&mut content.blocks, b"OB\0\0", SDNA_IDX_OBJECT, object, 1, &at);
        write_block(&mut content.blocks, b"LA\0\0", SDNA_IDX_LAMP, lamp, 1, &data);
        let gobo = LightGobo {
            image_ptr: image,
            image_name: "SB Gobo",
            image_filepath: "//sb_test.png",
            write_image_block: true,
            spot_size: spot,
        };
        let (gobo, distance, clip) = match kind {
            2 => (Some(&gobo), LightDistance::Punctual(window), Some(&clip)),
            _ => (None, LightDistance::Planar(panel), None),
        };
        write_light_node_tree(&mut content.blocks, lamp, tree, gobo, Some(&distance), clip, false, ptrs);
        content.objects.push(object);
    }
    content
}

/// A group with every socket type, a storage node, and a driver:
/// `Shader = Under + emission(Tint * Offset, Gain * time + Mode)`.
pub fn group(ptrs: &mut PtrAlloc) -> Result<NodeGroup, NodeTreeError> {
    use SocketValue::{Bool, Color, Float, Int, Shader, Vector};
    let mut group = NodeGroup::new(
        ptrs,
        "SB Test Group",
        &[
            ("Gain", Float(0.25)),
            ("Offset", Vector([1.0, 2.0, 3.0])),
            ("Tint", Color([0.1, 0.2, 0.3, 1.0])),
            ("Mode", Int(3)),
            ("Enabled", Bool(true)),
            ("Under", Shader),
        ],
        &[("Shader", Shader), ("Value", Float(0.0))],
    );
    let input = group.input_node(ptrs, [-600.0, 0.0]);
    let output = group.output_node(ptrs, [600.0, 0.0]);
    let g = &mut group.tree;
    let time = g.node(ptrs, "time", "ShaderNodeValue", 102, [-600.0, -300.0], vec![], vec![("Value", "Value", Float(0.0))]);
    let variable = |name: &str, path: &str, fallback| DriverVariable { name: name.into(), object: None, data_path: path.into(), fallback };
    let value = g.output(time, "Value")?;
    g.drive_output(
        ptrs,
        value,
        "frame / 24 + missing",
        vec![variable("frame", "frame_current", None), variable("missing", "[\"sb_missing\"]", Some(0.5))],
    );
    let gain = g.node(
        ptrs, "Math", "ShaderNodeMath", 115, [-300.0, -200.0],
        vec![("Value", "Value", Float(0.5)), ("Value_001", "Value", Float(0.5)), ("Value_002", "Value", Float(0.5))],
        vec![("Value", "Value", Float(0.0))],
    );
    g.node_mut(gain).custom1 = 36; // MULTIPLY_ADD
    g.node_mut(gain).label = "gain".into();
    let mix = g.node(
        ptrs, "Mix", "ShaderNodeMix", 713, [-300.0, 100.0],
        vec![("Factor_Float", "Factor", Float(1.0)), ("A_Color", "A", Color([0.5; 4])), ("B_Color", "B", Color([0.5; 4]))],
        vec![("Result_Color", "Result", Color([0.0; 4]))],
    );
    let mut storage = Record::new("NodeShaderMix");
    storage.i8("data_type", 2).i8("blend_type", 2).i8("clamp_factor", 1); // colour, MULTIPLY
    g.set_storage(ptrs, mix, storage);
    let emission = g.node(
        ptrs, "Emission", "ShaderNodeEmission", 140, [0.0, 0.0],
        vec![("Color", "Color", Color([1.0; 4])), ("Strength", "Strength", Float(1.0))],
        vec![("Emission", "Emission", Shader)],
    );
    let add = g.node(
        ptrs, "Add Shader", "ShaderNodeAddShader", 156, [300.0, 0.0],
        vec![("Shader", "Shader", Shader), ("Shader_001", "Shader", Shader)],
        vec![("Shader", "Shader", Shader)],
    );
    for (from, out, to, into) in [
        (input, "Socket_0", gain, "Value"),
        (time, "Value", gain, "Value_001"),
        (input, "Socket_3", gain, "Value_002"),
        (input, "Socket_2", mix, "A_Color"),
        (input, "Socket_1", mix, "B_Color"),
        (mix, "Result_Color", emission, "Color"),
        (gain, "Value", emission, "Strength"),
        (emission, "Emission", add, "Shader"),
        (input, "Socket_5", add, "Shader_001"),
        (add, "Shader", output, "Socket_6"),
        (gain, "Value", output, "Socket_7"),
    ] {
        let (from, to) = (g.output(from, out)?, g.input(to, into)?);
        g.link(ptrs, from, to);
    }
    Ok(group)
}

/// A material that uses the group twice: `first` with the group's defaults and an
/// image for its tint, `second` with its own values on top of `first`.
pub fn material(out: &mut Vec<u8>, ptrs: &mut PtrAlloc) -> Result<(), NodeTreeError> {
    use SocketValue::{Bool, Color, Float, Int, Shader, Vector};
    let [material, tree, image, tile] = std::array::from_fn(|_| ptrs.alloc());
    let group = group(ptrs)?;
    let mut t = NodeTree::default();
    let first = t.group_node(ptrs, "first", &group, [-300.0, 0.0]);
    let second = t.group_node(ptrs, "second", &group, [0.0, 0.0]);
    for (socket, value) in [
        ("Socket_0", Float(0.75)),
        ("Socket_1", Vector([0.5, 0.25, 0.125])),
        ("Socket_2", Color([0.4, 0.6, 0.8, 1.0])),
        ("Socket_3", Int(-1)),
        ("Socket_4", Bool(false)),
    ] {
        let socket = t.input(second, socket)?;
        t.set_input(socket, value)?;
    }
    let output = t.node(
        ptrs, "Material Output", "ShaderNodeOutputMaterial", 124, [300.0, 0.0],
        vec![
            ("Surface", "Surface", Shader),
            ("Volume", "Volume", Shader),
            ("Displacement", "Displacement", Vector([0.0; 3])),
            ("Thickness", "Thickness", Float(0.0)),
        ],
        vec![],
    );
    t.node_mut(output).flag |= NODE_DO_OUTPUT;
    let texture = t.node(
        ptrs, "Image Texture", "ShaderNodeTexImage", 143, [-600.0, 0.0],
        vec![("Vector", "Vector", Vector([0.0; 3]))],
        vec![("Color", "Color", Color([0.0; 4])), ("Alpha", "Alpha", Float(0.0))],
    );
    t.set_storage(ptrs, texture, Record::from_bytes("NodeTexImage", image_texture_storage()));
    t.node_mut(texture).id_ptr = image;
    for (from, out, to, into) in [
        (texture, "Color", first, "Socket_2"),
        (first, "Socket_6", second, "Socket_5"),
        (second, "Socket_6", output, "Surface"),
    ] {
        let (from, to) = (t.output(from, out)?, t.input(to, into)?);
        t.link(ptrs, from, to);
    }

    let mut data = build_material_with_node_tree("SB Test Material", tree);
    write_i16(&mut data, 298, 0x200); // ID_FLAG_FAKEUSER: nothing uses it, so Blender would drop it on save
    write_block(out, b"MA\0\0", SDNA_IDX_MATERIAL, material, 1, &data);
    t.write_embedded(out, material, tree)?;
    let data = build_image_with_tile("SB Tint", "//sb_test.png", tile, "Linear Rec.709");
    write_block(out, b"IM\0\0", SDNA_IDX_IMAGE, image, 1, &data);
    write_block(out, b"DATA", SDNA_IDX_IMAGE_TILE, tile, 1, &build_image_tile());
    group.write(out)
}
