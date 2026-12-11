//! A version 7 `.chf` (12 face parts, no `Neck`) builds its character mesh
//! (plan step A3, A.2 item 6). Parsing of version 7 was tested; the mesh was
//! not.
//!
//! The game's two default characters (`Libs/CharacterCustomizer/*default.chf`)
//! are version 7 files. The test builds each one, and the same file written
//! as version 8 with zero `Neck` blends. The DNA weights give a face part that
//! the file does not hold no weight (each `FacePart` value is its own column
//! of the head `.dna`; the engine's `HandleDNABlending` only adds the blends
//! the file holds). So both must give the same mesh, and the 12 face parts
//! must move the head away from the neutral (all-zero) file.
//!
//! Gated on `Data.p4k` being accessible; skips gracefully when absent.

use starbreaker_3d::character::chf_to_character_glb;
use starbreaker_chf::{ChfData, ChfFile, DnaBlend, FacePart, write_chf};
use starbreaker_datacore::Database;
use starbreaker_p4k::MappedP4k;

fn p4k() -> Option<MappedP4k> {
    starbreaker_p4k::open_p4k().map_err(|e| eprintln!("Data.p4k not found ({e}), skipping")).ok()
}

/// The `.chf` container bytes of `data`.
fn chf_bytes(data: &ChfData) -> Vec<u8> {
    ChfFile::from_bin(write_chf(data)).to_chf().unwrap()
}

/// World positions of every mesh primitive of a GLB, in document order.
fn glb_positions(glb: &[u8]) -> Vec<(String, Vec<[f32; 3]>)> {
    let (doc, buffers, _) = gltf::import_slice(glb).expect("import glb");
    let mut global = vec![glam::Mat4::IDENTITY; doc.nodes().len()];
    fn walk(n: gltf::Node, parent: glam::Mat4, out: &mut [glam::Mat4]) {
        let m = parent * glam::Mat4::from_cols_array_2d(&n.transform().matrix());
        out[n.index()] = m;
        for c in n.children() {
            walk(c, m, out);
        }
    }
    for scene in doc.scenes() {
        for n in scene.nodes() {
            walk(n, glam::Mat4::IDENTITY, &mut global);
        }
    }
    doc.nodes()
        .filter_map(|n| n.mesh().map(|m| (global[n.index()], m)))
        .flat_map(|(world, m)| {
            let name = m.name().unwrap_or_default().to_owned();
            m.primitives().map(move |p| (world, name.clone(), p)).collect::<Vec<_>>()
        })
        .map(|(world, name, p)| {
            let positions = p
                .reader(|b| Some(&buffers[b.index()]))
                .read_positions()
                .unwrap()
                .map(|v| world.transform_point3(glam::Vec3::from(v)).to_array())
                .collect();
            (name, positions)
        })
        .collect()
}

fn max_distance(a: &[[f32; 3]], b: &[[f32; 3]]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).map(|(p, q)| glam::Vec3::from(*p).distance(glam::Vec3::from(*q))).fold(0.0, f32::max)
}

#[test]
fn a_version_7_file_builds_the_character_from_its_12_face_parts() {
    let Some(p4k) = p4k() else { return };
    let dcb = p4k.read_file(r"Data\Game2.dcb").or_else(|_| p4k.read_file(r"Data\Game.dcb")).unwrap();
    let db = Database::from_bytes(&dcb).unwrap();
    let build = |data: &ChfData| chf_to_character_glb(&chf_bytes(data), &p4k, &db, &Default::default(), &[]).unwrap();
    for name in ["masculinedefault", "femininedefault"] {
        let bytes = p4k.read_file(&format!(r"Data\Libs\CharacterCustomizer\{name}.chf")).unwrap();
        let v7 = ChfFile::from_chf(&bytes).unwrap().parse().unwrap();
        assert_eq!((v7.male_version, v7.dna.part_count), (7, 12), "{name}: a version 7 file");
        assert!(!v7.dna.face_parts.contains_key(&FacePart::Neck), "{name}");
        // The 4 blends of a part are a convex mix of archetype heads: a wrong
        // read of the 12-part interleave would break the sums.
        for (part, blends) in &v7.dna.face_parts {
            let sum: i32 = blends.iter().map(|b| b.value as i32).sum();
            assert!((sum - u16::MAX as i32).abs() <= 4, "{name}: {part:?} blends sum to {sum}");
        }

        let mut v8 = v7.clone();
        v8.male_version = 8;
        v8.dna.face_parts.insert(FacePart::Neck, [DnaBlend { value: 0, head_id: 0 }; 4]);
        v8.dna.part_count = 13;
        let v8 = ChfFile::from_chf(&chf_bytes(&v8)).unwrap().parse().unwrap();
        assert_eq!((v8.male_version, v8.dna.part_count), (8, 13), "{name}");
        for (part, blends) in &v7.dna.face_parts {
            let other = &v8.dna.face_parts[part];
            let same = blends.iter().zip(other).all(|(a, b)| a.value == b.value && a.head_id == b.head_id);
            assert!(same, "{name}: {part:?} blends changed in the version 8 file");
        }
        let mut neutral = v7.clone();
        for blends in neutral.dna.face_parts.values_mut() {
            *blends = [DnaBlend { value: 0, head_id: 0 }; 4];
        }

        let got = glb_positions(&chf_to_character_glb(&bytes, &p4k, &db, &Default::default(), &[]).unwrap());
        let want = glb_positions(&build(&v8));
        let base = glb_positions(&build(&neutral));
        assert_eq!(got.len(), want.len(), "{name}: primitive count");
        assert!(got.iter().any(|(_, p)| !p.is_empty()), "{name}: no mesh");
        for ((mesh, g), (_, w)) in got.iter().zip(&want) {
            let d = max_distance(g, w);
            assert!(d < 1e-6, "{name}: {mesh} differs from the version 8 file with zero neck blends by {:.4} mm", d * 1e3);
        }
        let moved = got.iter().zip(&base).map(|((_, g), (_, b))| max_distance(g, b)).fold(0.0, f32::max);
        eprintln!("{name}: the 12 face parts move the mesh by up to {:.2} mm", moved * 1e3);
        assert!(moved > 1e-3, "{name}: the 12 face parts do not move the mesh");
    }
}
