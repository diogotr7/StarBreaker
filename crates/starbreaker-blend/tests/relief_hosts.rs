//! The hosts of relief decals over another object are those of the pass of the old add-on (tag
//! `last-material-builder`) in Blender, with the same cuts and the same bits in each mesh.
//!
//! The first test takes the scenes of its Blender probes. The ignored one takes ships:
//! `RELIEF_HOSTS=<dump>[:<dump>...] cargo test -p starbreaker-blend --test relief_hosts -- --ignored
//! --nocapture`, with dumps (without extension) that `tests/data/relief_hosts_fixture.py` wrote. With two
//! paints of one export it also counts the objects that get another answer.

#[path = "relief_hosts/dump.rs"]
mod dump;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Instant;

use dump::{Pass, filled};
use starbreaker_blend::blender_bmesh::{Layer, MeshArrays};
use starbreaker_blend::relief_hosts::{Answer, HostLayer, Material, Mesh, Kept, ObjectAnswer, Scene, find_foreign_hosts_in_paint};

/// The layers with the values of the host.
const LAYERS: [HostLayer; 3] = [
    HostLayer { graph: "UVMap", host: "starbreaker_decal_host_uv", is_color: false },
    HostLayer { graph: "UVMap.001", host: "starbreaker_decal_host_uv2", is_color: false },
    HostLayer { graph: "Color", host: "starbreaker_decal_host_color", is_color: true },
];

fn run(pass: &Pass) -> Answer {
    run_after(pass, &mut Kept::default())
}

fn run_after(pass: &Pass, kept: &mut Kept) -> Answer {
    let alpha_map = |number: u32| pass.maps.get(number as usize).expect("a map that the add-on did not read").clone();
    let scene = Scene {
        objects: &pass.objects,
        materials: &pass.materials,
        refused: &pass.refused,
        alpha_map: &alpha_map,
        layers: &LAYERS,
    };
    find_foreign_hosts_in_paint(&scene, kept).unwrap()
}

/// The bits of a layer: a zero of the other sign is another value.
fn bits(layer: &Layer) -> Vec<u32> {
    fn flat<const N: usize>(values: &[[f32; N]]) -> Vec<u32> {
        values.iter().flatten().map(|value| value.to_bits()).collect()
    }
    match layer {
        Layer::Float(values) => values.iter().map(|value| value.to_bits()).collect(),
        Layer::Float2(values) => flat(values),
        Layer::Float3(values) => flat(values),
        Layer::FloatColor(values) => flat(values),
        Layer::ByteColor(values) => values.iter().map(|&bytes| u32::from_le_bytes(bytes)).collect(),
        Layer::Short2(values) => values.iter().flatten().map(|&value| value as u32).collect(),
        Layer::Int(values) => values.iter().map(|&value| value as u32).collect(),
        Layer::Bool(values) => values.iter().map(|&value| u32::from(value)).collect(),
    }
}

/// The first difference between two meshes.
fn mesh_difference(got: &Mesh, want: &Mesh) -> Option<String> {
    let first = |what: &str, got: Vec<u32>, want: Vec<u32>| {
        let differ = got.iter().zip(&want).filter(|(a, b)| a != b).count();
        let place = got.iter().zip(&want).position(|(a, b)| a != b);
        (got != want).then(|| format!("{what}: {} and {} values, {differ} differ, first at {place:?}", got.len(), want.len()))
    };
    let (a, b) = (filled(&got.arrays), filled(&want.arrays));
    let ints = |values: &[i32]| values.iter().map(|&value| value as u32).collect::<Vec<u32>>();
    let flags = |values: &[bool]| values.iter().map(|&value| u32::from(value)).collect::<Vec<u32>>();
    let positions = |arrays: &MeshArrays| bits(&Layer::Float3(arrays.positions.clone()));
    let mut found = [
        first("offsets", ints(&a.face_offsets), ints(&b.face_offsets)),
        first("positions", positions(&a), positions(&b)),
        first("corner verts", a.corner_verts.clone(), b.corner_verts.clone()),
        first("edges", a.edges.concat(), b.edges.concat()),
        first("corner edges", a.corner_edges.clone(), b.corner_edges.clone()),
        first("slots", ints(&a.material_index), ints(&b.material_index)),
        first("sharp edges", flags(&a.sharp_edge), flags(&b.sharp_edge)),
        first("sharp faces", flags(&a.sharp_face), flags(&b.sharp_face)),
        (a.vertex_groups != b.vertex_groups).then(|| "vertex groups".to_string()),
    ]
    .into_iter()
    .flatten()
    .chain(want.corner_names.iter().filter_map(|name| {
        let Some(own) = got.corner_layer(name) else { return Some(format!("no corner layer {name}")) };
        first(name, bits(own), bits(want.corner_layer(name)?))
    }))
    .chain(want.vert_names.iter().filter_map(|name| first(name, bits(got.vert_layer(name)?), bits(want.vert_layer(name)?))));
    found.next()
}

/// How many objects have another mesh, and how many have other slots, than in `first`: another paint of
/// the same export. Objects are matched by name.
fn other_answers(first: &(Pass, Answer), pass: &Pass, answer: &Answer) -> (usize, usize) {
    let by_name = |pass: &Pass, answer: &Answer| -> BTreeMap<String, ObjectAnswer> {
        answer.objects.iter().map(|object| (pass.names[object.object as usize].clone(), object.clone())).collect()
    };
    let (old, new) = (by_name(&first.0, &first.1), by_name(pass, answer));
    let names: BTreeSet<&String> = old.keys().chain(new.keys()).collect();
    let count = |differ: &dyn Fn(Option<&ObjectAnswer>, Option<&ObjectAnswer>) -> bool| {
        names.iter().filter(|name| differ(old.get(**name), new.get(**name))).count()
    };
    let has_other_mesh = |a: Option<&ObjectAnswer>, b: Option<&ObjectAnswer>| {
        match (a.and_then(|a| a.mesh.as_ref()), b.and_then(|b| b.mesh.as_ref())) {
            (Some(a), Some(b)) => mesh_difference(a, b).is_some(),
            (a, b) => a.is_some() != b.is_some(),
        }
    };
    (count(&has_other_mesh), count(&|a, b| a.map(|a| &a.slots) != b.map(|b| &b.slots)))
}

/// Every difference between the answer and the record of the pass.
fn differences(pass: &Pass, answer: &Answer) -> Vec<String> {
    let mut out = Vec::new();
    let name = |object: u32| &pass.names[object as usize];
    if answer.rounds.len() != pass.rounds.len() {
        out.push(format!("{} rounds of cuts, not {}", answer.rounds.len(), pass.rounds.len()));
    }
    for (number, (got, want)) in answer.rounds.iter().zip(&pass.rounds).enumerate() {
        if got != want {
            let faces = want.across.iter().filter(|(face, across)| got.across.get(face) != Some(across)).count();
            out.push(format!(
                "round {number}: object {} {}, {} faces and {} cuts, not object {}, {} faces ({faces} of them differ) and {} cuts",
                got.object, name(got.object), got.across.len(), got.cuts, want.object, want.across.len(), want.cuts,
            ));
        }
    }
    let answers: BTreeMap<u32, &ObjectAnswer> = answer.objects.iter().map(|object| (object.object, object)).collect();
    for number in 0..pass.objects.len() as u32 {
        let got = answers.get(&number);
        let mut differ = |what: &str, is_same: bool| {
            if !is_same {
                out.push(format!("object {number} {}: {what}", name(number)));
            }
        };
        differ("hosts of faces", got.map(|got| &got.over).filter(|over| !over.is_empty()) == pass.over.get(&number));
        differ("hidden faces", got.map(|got| &got.hidden).filter(|hidden| !hidden.is_empty()) == pass.hidden.get(&number));
        differ("faces over a light", got.map(|got| &got.clear).filter(|clear| !clear.is_empty()) == pass.clear.get(&number));
        let object = &pass.objects[number as usize];
        let (want_mesh, want_slots) = pass.after.get(&number).map_or((&*object.mesh, &object.slots), |(mesh, slots)| (mesh, slots));
        differ("slots", got.map_or(&object.slots, |got| &got.slots) == want_slots);
        let mesh = got.and_then(|got| got.mesh.as_ref()).unwrap_or(&object.mesh);
        if let Some(difference) = mesh_difference(mesh, want_mesh) {
            differ(&format!("mesh: {difference}"), false);
        }
    }
    let bound: usize = answer.objects.iter().map(|object| object.bound).sum();
    if bound != pass.bound {
        out.push(format!("{bound} faces bound, not {}", pass.bound));
    }
    out
}

#[test]
fn the_scenes_of_the_addon_probes_have_the_same_hosts() {
    let passes = dump::read(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/relief_hosts"));
    assert!(passes.iter().any(|pass| !pass.hidden.is_empty()) && passes.iter().any(|pass| !pass.clear.is_empty()));
    let wrong: Vec<String> = passes
        .iter()
        .enumerate()
        .flat_map(|(number, pass)| {
            let found = differences(pass, &run(pass));
            found.into_iter().map(move |difference| format!("pass {number}: {difference}"))
        })
        .collect();
    assert!(wrong.is_empty(), "{} differences:\n{}", wrong.len(), wrong.join("\n"));
}

/// A paint after others of the same objects has the answer that it has alone.
#[test]
fn a_paint_keeps_nothing_wrong_from_the_one_before() {
    let (mut with_other_cuts, mut with_other_cuts_of_lifts) = (0, 0);
    for mut pass in dump::read(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/relief_hosts")) {
        let mut kept = Kept::default();
        let first = run_after(&pass, &mut kept);
        assert_eq!(run_after(&pass, &mut kept), first);
        let materials = pass.materials.clone();
        let changes: [fn(&mut Material, usize); 4] = [
            |material, _| material.light = None,
            |material, number| material.is_host &= number % 2 == 0,
            |material, number| material.is_relief &= number % 2 == 0,
            |material, _| material.cover = None,
        ];
        for change in changes {
            pass.materials.clone_from(&materials);
            pass.materials.iter_mut().enumerate().for_each(|(number, material)| change(material, number));
            let alone = run(&pass);
            with_other_cuts += usize::from(alone.rounds != first.rounds);
            assert_eq!(run_after(&pass, &mut kept), alone);
        }
        pass.materials = materials;
        let lifts: Vec<f32> = pass.objects.iter().map(|object| object.decal_lift).collect();
        for lift in [0.0, 0.05] {
            pass.objects.iter_mut().for_each(|object| object.decal_lift = lift);
            let alone = run(&pass);
            with_other_cuts_of_lifts += usize::from(alone.rounds != first.rounds);
            assert_eq!(run_after(&pass, &mut kept), alone);
        }
        pass.objects.iter_mut().zip(lifts).for_each(|(object, lift)| object.decal_lift = lift);
        assert_eq!(run_after(&pass, &mut kept), first);
    }
    assert!(with_other_cuts > 0 && with_other_cuts_of_lifts > 0);
}

#[test]
#[ignore = "needs dumps of ships from Blender, in RELIEF_HOSTS"]
fn ships_have_the_same_hosts() {
    let dumps = std::env::var_os("RELIEF_HOSTS").expect("RELIEF_HOSTS=<dump>[:<dump>...]");
    let mut wrong = 0;
    let mut first: Option<(Pass, Answer)> = None;
    for path in std::env::split_paths(&dumps) {
        for pass in dump::read(&path) {
            let start = Instant::now();
            let answer = run(&pass);
            let seconds = start.elapsed().as_secs_f32();
            let found = differences(&pass, &answer);
            let cuts: usize = answer.rounds.iter().map(|round| round.cuts).sum();
            let count = |of: fn(&ObjectAnswer) -> usize| answer.objects.iter().map(of).sum::<usize>();
            println!(
                "{} {}: {} objects, {cuts} cuts, {} over others, {} hidden, {} clear, {} bound, {seconds:.2} s",
                if found.is_empty() { "SAME" } else { "DIFFERENT" },
                path.file_name().unwrap().display(),
                pass.objects.len(),
                count(|object| object.over.len()),
                count(|object| object.hidden.len()),
                count(|object| object.clear.len()),
                count(|object| object.bound),
            );
            for difference in found.iter().take(12) {
                println!("    {difference}");
            }
            wrong += found.len();
            match &first {
                None => first = Some((pass, answer)),
                Some(first) => {
                    let (meshes, slots) = other_answers(first, &pass, &answer);
                    println!("    against the first dump: {meshes} objects with another mesh, {slots} with other slots");
                }
            }
        }
    }
    assert_eq!(wrong, 0);
}
