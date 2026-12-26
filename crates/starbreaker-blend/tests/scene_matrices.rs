//! The world matrices of a scene have the bits of Blender's `Object.matrix_world`.
//!
//! The first test uses the file of `examples/scene_matrices_fixture.rs`. The ignored test takes
//! exports: `SCENE_MATRICES=<scene.blend>:<matrices.txt>[:...] cargo test -p starbreaker-blend
//! --test scene_matrices -- --ignored`, with files that `tests/data/scene_matrices_fixture.py` wrote.

#[path = "../examples/scene_matrices_fixture.rs"]
#[allow(dead_code)]
mod fixture;

use starbreaker_blend::action::ID_ADT_OFFSET;
use starbreaker_blend::blender_matrix::IDENTITY;
use starbreaker_blend::reader::BlendFile;
use starbreaker_blend::scene_matrices::world_matrices;
use starbreaker_blend::write_ptr;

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
    let different: Vec<_> = got.iter().filter(|line| want.binary_search(&line.as_str()).is_err()).collect();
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
