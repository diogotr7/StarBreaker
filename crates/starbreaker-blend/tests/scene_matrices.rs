//! The world matrices of a scene have the bits of Blender's `Object.matrix_world`.
//!
//! The first test uses the file of `examples/scene_matrices_fixture.rs`. The ignored test takes
//! exports: `SCENE_MATRICES=<scene.blend>:<matrices.txt>[:...] cargo test -p starbreaker-blend
//! --test scene_matrices -- --ignored`, with files that `tests/data/scene_matrices_fixture.py` wrote.

#[path = "../examples/scene_matrices_fixture.rs"]
#[allow(dead_code)]
mod fixture;

use starbreaker_blend::action::{ID_ADT_OFFSET, SDNA_IDX_ANIM_DATA};
use starbreaker_blend::blender_matrix::IDENTITY;
use starbreaker_blend::constraint::OBJECT_CONSTRAINTS_OFFSET;
use starbreaker_blend::reader::{i16_at, ptr_at, Block, BlendFile};
use starbreaker_blend::scene_matrices::world_matrices;
use starbreaker_blend::{write_i16, write_ptr};

/// The bones of the fixture get their rotations from `f32::sin_cos`, which calls the C library
/// of the system. Blender read the file that glibc made, so only glibc gives all the bits.
const REFERENCE_SINE: bool = cfg!(all(target_os = "linux", target_env = "gnu"));

/// The limit for another C library, such as the one of Windows, as a part of the largest number
/// of the matrix. With each sine and cosine of the bones one last bit off, in any direction, no
/// matrix of the fixture moves more than 3.73e-5 (WOR-4677).
const SINE_ROUNDING: f32 = 4e-5;

/// The numbers and the name of a line of the reference.
fn matrix(line: &str) -> ([f32; 16], &str) {
    let (bits, name) = line.split_once(' ').unwrap();
    (std::array::from_fn(|i| f32::from_bits(u32::from_str_radix(&bits[8 * i..8 * i + 8], 16).unwrap())), name)
}

fn is_near(got: &str, want: &str) -> bool {
    let ((got, got_name), (want, want_name)) = (matrix(got), matrix(want));
    let largest = want.iter().fold(0.0f32, |largest, v| largest.max(v.abs()));
    got_name == want_name && got.iter().zip(&want).all(|(got, want)| (got - want).abs() <= SINE_ROUNDING * largest)
}

/// Compares each object, and gives the number of objects.
fn compare(blend: &[u8], reference: &str) -> usize {
    let file = BlendFile::parse(blend).unwrap();
    let worlds = world_matrices(&file).unwrap();
    let mut got: Vec<String> = file
        .ids(b"OB")
        .map(|object| {
            let world = worlds[&object.old_ptr];
            let bits: String = (0..16).map(|i| format!("{:08x}", world[i % 4][i / 4].to_bits())).collect();
            format!("{bits} {}", object.id_name())
        })
        .collect();
    let mut want: Vec<&str> = reference.lines().collect();
    got.sort();
    want.sort();
    let is_same = |line: &str| want.binary_search(&line).is_ok() || !REFERENCE_SINE && want.iter().any(|want| is_near(line, want));
    let different: Vec<_> = got.iter().filter(|line| !is_same(line)).collect();
    assert!(different.is_empty(), "{} of {} objects differ, first: {:?}", different.len(), got.len(), &different[..different.len().min(3)]);
    assert_eq!(got.len(), want.len());
    got.len()
}

#[test]
fn world_matrices_have_the_bits_of_blender() {
    assert_eq!(compare(&fixture::fixture(), include_str!("data/scene_matrices.txt")), 120);
}

#[test]
fn a_hidden_object_is_evaluated_only_for_a_visible_one() {
    let file = BlendFile::parse(&fixture::fixture()).unwrap();
    let worlds = world_matrices(&file).unwrap();
    let hidden: Vec<_> = file.ids(b"OB").filter(|o| o.data[1082] & 1 != 0).map(|o| worlds[&o.old_ptr]).collect();
    let not_evaluated = hidden.iter().filter(|&&world| world == IDENTITY).count();
    assert!(not_evaluated > 0 && not_evaluated < hidden.len(), "{not_evaluated} of {}", hidden.len());
}

#[test]
fn an_animated_object_is_an_error() {
    let mut blend = fixture::fixture();
    let object = blend.windows(10).position(|w| w == b"OBobject 0").unwrap() - 40;
    write_ptr(&mut blend[object..], ID_ADT_OFFSET, 0x10);
    let error = world_matrices(&BlendFile::parse(&blend).unwrap()).unwrap_err();
    assert!(error.contains("object 0") && error.contains("animation"), "{error}");
}

/// The error for the fixture after `change` of the bytes of the file.
fn error_after(change: impl FnOnce(&mut Vec<u8>)) -> String {
    let mut blend = fixture::fixture();
    change(&mut blend);
    world_matrices(&BlendFile::parse(&blend).unwrap()).unwrap_err()
}

#[test]
fn a_driver_that_can_move_or_hide_an_object_is_an_error() {
    // Each path fits in the place of the first one.
    for path in ["location\0", "scale\0", "delta_scale\0", "hide_viewport\0"] {
        let error = error_after(|blend| {
            let at = blend.windows(15).position(|w| w == b"visible_camera\0").unwrap();
            blend[at..at + path.len()].copy_from_slice(path.as_bytes());
        });
        assert!(error.contains("animation"), "{path}: {error}");
    }
}

#[test]
fn an_action_next_to_the_drivers_is_an_error() {
    let error = error_after(|blend| {
        let file = BlendFile::parse(blend).unwrap();
        let anim = file.ids(b"OB").map(|object| ptr_at(object.data, ID_ADT_OFFSET)).find(|&ptr| ptr != 0).unwrap();
        // The header of a block is 32 bytes: DATA, the number of the struct, its address. `AnimData.action` is the first field.
        let header = [&b"DATA"[..], &SDNA_IDX_ANIM_DATA.to_le_bytes(), &anim.to_le_bytes()].concat();
        let head = blend.windows(16).position(|w| w == header).unwrap();
        write_ptr(&mut blend[head + 32..], 0, 0x10);
    });
    assert!(error.contains("animation"), "{error}");
}

/// Blender's local space of a constraint takes the armature as the parent, not the bone. No export has both.
#[test]
fn a_bone_link_on_an_object_that_is_on_a_bone_is_an_error() {
    let error = error_after(|blend| {
        let file = BlendFile::parse(blend).unwrap();
        let has_link = |object: &Block| ptr_at(object.data, OBJECT_CONSTRAINTS_OFFSET) != 0 && i16_at(object.data, 1082) & 1 == 0;
        let link = file.ids(b"OB").find(has_link).unwrap().data;
        let at = blend.windows(link.len()).position(|w| w == link).unwrap();
        write_i16(&mut blend[at..], 418, 7); // partype: PARBONE
    });
    assert!(error.contains("on a bone"), "{error}");
}

#[test]
#[ignore = "needs exports and their matrices from Blender, in SCENE_MATRICES"]
fn world_matrices_of_exports_have_the_bits_of_blender() {
    let files = std::env::var_os("SCENE_MATRICES").expect("SCENE_MATRICES=<scene.blend>:<matrices.txt>[:...]");
    let files: Vec<_> = std::env::split_paths(&files).collect();
    for pair in files.chunks(2) {
        let objects = compare(&std::fs::read(&pair[0]).unwrap(), &std::fs::read_to_string(&pair[1]).unwrap());
        println!("SAME {objects} objects {}", pair[1].display());
    }
}
