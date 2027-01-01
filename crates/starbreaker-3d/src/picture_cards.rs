//! The cards of a far plant ([`draws_cards`]): flat pieces that stand across each other, each with a picture of most of the plant (WOR-5060).
//!
//! No value of a material tells such a card from a leaf, so the mesh does. A piece is the faces that share vertices. A leaf is a small part of
//! its model and a card is not. The outline of a card can be a rectangle or follow the plant, and the two halves of a card can be two pieces or
//! bend a little.
//!
//! The limits come from all 7,075 models of plants in the game data (5.0.205): they find each far tree that is made of cards. The ones that they
//! leave out are one sheet, and models of many trees, where a card is small beside the model. They also take the last levels of a few saplings.

use std::collections::BTreeMap;

use glam::Vec3;

use crate::mtl::MtlFile;
use crate::types::Mesh;

/// The middle one of the cards is at least this big, as a share of the model.
const LEAST_SIZE: f32 = 0.35;
/// The middle one of the cards is at most this thick, as a share of its own size.
const MOST_BEND: f32 = 0.1;
/// The cards have at most this many faces each: a flat outline with seven corners. A long leaf that bends has more.
const MOST_FACES: usize = 5;

/// The pieces of one material of a mesh.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Pieces {
    count: usize,
    faces: usize,
    /// The size of the middle piece, as a share of the size of the mesh.
    size: f32,
    /// The thickness of the middle piece, as a share of its size.
    bend: f32,
}

/// The faces of `mesh` with this material are the cards of a far plant. One sheet alone is none: it has no shadow on itself.
pub(crate) fn draws_cards(mesh: &Mesh, material_id: u32, materials: &MtlFile) -> bool {
    let has_holes = materials.materials.get(material_id as usize).is_some_and(|material| material.alpha_test > 0.0);
    has_holes && pieces(mesh, material_id).is_some_and(|pieces| {
        pieces.count > 1 && pieces.faces <= MOST_FACES * pieces.count && pieces.size >= LEAST_SIZE && pieces.bend <= MOST_BEND
    })
}

/// The box around some points, and what the thickness across `normal` needs.
#[derive(Clone, Copy)]
struct Piece {
    least: Vec3,
    most: Vec3,
    normal: Vec3,
    /// The most distance from the middle of the box.
    radius: f32,
    /// The least and the most place along `normal`.
    across: [f32; 2],
}

/// The pieces of the faces of `mesh` with this material. `None`: it has no such face.
fn pieces(mesh: &Mesh, material_id: u32) -> Option<Pieces> {
    let point = |vertex: u32| Vec3::from(mesh.positions[vertex as usize]);
    let parts = mesh.submeshes.iter().filter(|part| part.material_id == material_id);
    let corners: Vec<u32> = parts.flat_map(|part| &mesh.indices[part.first_index as usize..][..part.num_indices as usize]).copied().collect();
    // Each vertex points to another one of its piece, and the last one to itself.
    let mut next: Vec<u32> = (0..mesh.positions.len() as u32).collect();
    for face in corners.chunks_exact(3) {
        let [a, b, c] = [face[0], face[1], face[2]].map(|vertex| last(&mut next, vertex));
        next[b as usize] = a;
        let c = last(&mut next, c);
        next[c as usize] = a;
    }
    let none = Piece { least: Vec3::INFINITY, most: Vec3::NEG_INFINITY, normal: Vec3::ZERO, radius: 0.0, across: [f32::INFINITY, f32::NEG_INFINITY] };
    let mut pieces = BTreeMap::<u32, Piece>::new();
    for face in corners.chunks_exact(3) {
        let piece = pieces.entry(last(&mut next, face[0])).or_insert(none);
        let [a, b, c] = [face[0], face[1], face[2]].map(point);
        (piece.least, piece.most) = (piece.least.min(a).min(b).min(c), piece.most.max(a).max(b).max(c));
        // A sheet can have faces to both sides.
        let normal = (b - a).cross(c - a);
        piece.normal += if normal.dot(piece.normal) < 0.0 { -normal } else { normal };
    }
    pieces.values_mut().for_each(|piece| piece.normal = piece.normal.normalize_or_zero());
    for &corner in &corners {
        let (piece, at) = (pieces.get_mut(&last(&mut next, corner)).expect("each corner is in a piece"), point(corner));
        piece.radius = piece.radius.max(at.distance((piece.least + piece.most) / 2.0));
        let across = at.dot(piece.normal);
        piece.across = [piece.across[0].min(across), piece.across[1].max(across)];
    }
    let (least, most) = mesh.indices.iter().map(|&vertex| point(vertex)).fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(least, most), at| (least.min(at), most.max(at)));
    let whole = (most - least).length() / 2.0;
    let sizes = pieces.values().map(|piece| piece.radius / whole);
    // A piece with no size is a line or a point: it is flat.
    let bends = pieces.values().map(|piece| if piece.radius > 0.0 { (piece.across[1] - piece.across[0]) / (2.0 * piece.radius) } else { 0.0 });
    Some(Pieces { count: pieces.len(), faces: corners.len() / 3, size: middle(sizes)?, bend: middle(bends)? })
}

fn last(next: &mut [u32], mut vertex: u32) -> u32 {
    while next[vertex as usize] != vertex {
        next[vertex as usize] = next[next[vertex as usize] as usize];
        vertex = next[vertex as usize];
    }
    vertex
}

fn middle(values: impl Iterator<Item = f32>) -> Option<f32> {
    let mut values: Vec<f32> = values.collect();
    values.sort_by(f32::total_cmp);
    values.get(values.len() / 2).copied()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::types::SubMesh;

    /// Material 0 has holes, and material 1 has none.
    pub(crate) fn materials() -> MtlFile {
        let xml = r#"<Material><SubMaterials>
            <Material Name="far" Shader="Vegetation" AlphaTest="0.5"/><Material Name="bark" Shader="Vegetation" AlphaTest="0"/>
        </SubMaterials></Material>"#;
        crate::mtl::parse_mtl(&crate::test_xml::encode(xml)).unwrap()
    }

    /// Sheets with four corners each, all of one material.
    pub(crate) fn mesh(sheets: &[[[f32; 3]; 4]], material_id: u32) -> Mesh {
        let indices: Vec<u32> = (0..sheets.len() as u32).flat_map(|sheet| [0, 1, 2, 0, 2, 3].map(|corner| 4 * sheet + corner)).collect();
        let part = SubMesh {
            material_name: None, material_id, source_material_id: Some(material_id), first_index: 0, num_indices: indices.len() as u32,
            first_vertex: 0, num_vertices: 4 * sheets.len() as u32, node_parent_index: 0, zone: None,
        };
        Mesh {
            positions: sheets.concat(), indices, uvs: None, secondary_uvs: None, normals: None, tangents: None, colors: None, submeshes: vec![part],
            model_min: [0.0; 3], model_max: [1.0; 3], scaling_min: [0.0; 3], scaling_max: [1.0; 3], skin: None, morph_targets: Vec::new(),
        }
    }

    /// An upright sheet through the trunk of a plant that is 10 high. `bend` moves one corner off the sheet.
    pub(crate) fn card(degrees: f32, half_width: f32, bend: f32) -> [[f32; 3]; 4] {
        let (sine, cosine) = degrees.to_radians().sin_cos();
        let at = |along: f32, up: f32, off: f32| [along * cosine - off * sine, along * sine + off * cosine, up];
        [at(-half_width, 0.0, 0.0), at(half_width, 0.0, 0.0), at(half_width, 10.0, bend), at(-half_width, 10.0, 0.0)]
    }

    #[test]
    fn sheets_across_each_other_as_big_as_the_plant_are_its_cards() {
        let is_cards = |sheets: &[[[f32; 3]; 4]], material| draws_cards(&mesh(sheets, material), material, &materials());
        let crossed = [card(0.0, 3.0, 0.0), card(45.0, 3.0, 0.5), card(100.0, 2.0, 0.0)];
        assert!(is_cards(&crossed, 0));
        assert!(!is_cards(&crossed, 1), "a surface with no holes");
        assert!(!is_cards(&crossed[..1], 0), "one sheet has no shadow on itself");
        assert!(!is_cards(&[card(0.0, 3.0, 6.0), card(90.0, 3.0, 6.0)], 0), "the pieces are not flat");

        // Small sheets all over the same plant, as its leaves are.
        let leaf = |place: usize| card(40.0 * place as f32, 3.0, 0.0).map(|[x, y, z]| [0.1 * x + (place % 3) as f32, 0.1 * y, 0.1 * z + place as f32]);
        let leaves: Vec<_> = (0..10).map(leaf).collect();
        assert!(!is_cards(&leaves, 0));
        // A card in the mesh of the leaves does not change what most of the pieces are.
        assert!(!is_cards(&[&leaves[..], &crossed[..1]].concat(), 0));
    }

    #[test]
    fn the_size_and_the_bend_do_not_depend_on_the_unit() {
        let sheets = [card(0.0, 3.0, 0.5), card(90.0, 3.0, 0.5)];
        let of = |scale: f32| pieces(&mesh(&sheets.map(|sheet| sheet.map(|at| at.map(|axis| scale * axis))), 0), 0).unwrap();
        let (metres, centimetres) = (of(1.0), of(0.01));
        assert!((metres.size - centimetres.size).abs() < 1e-3 && (metres.bend - centimetres.bend).abs() < 1e-3, "{metres:?} {centimetres:?}");
        assert!(metres.count == 2 && metres.size > 0.8 && metres.bend > 0.0 && metres.bend < 0.1, "{metres:?}");
        assert_eq!(pieces(&mesh(&sheets, 0), 1), None);
    }

    /// Birch: one level has both leaves and cards. Yucca: the long leaves of a full model.
    #[test]
    fn live_far_trees_have_cards_and_near_ones_have_leaves() {
        let Some(p4k) = crate::test_p4k::p4k() else { return };
        let cards = |tree: &str, level: &str| {
            let path = |level: &str| format!(r"Data\Objects\planets\flora\tree\{tree}{level}.cgf");
            let mesh = crate::parse_skin_pair(&p4k.read_file(&format!("{}m", path(level))).unwrap(), p4k.read_file(&path(level)).ok().as_deref()).unwrap();
            let materials = crate::pipeline::resolve_material(p4k, "", &path(""), p4k.read_file(&path("")).ok().as_deref()).unwrap();
            let drawn: std::collections::BTreeSet<u32> = mesh.submeshes.iter().map(|part| part.material_id).collect();
            drawn.into_iter().filter(|id| draws_cards(&mesh, *id, &materials)).map(|id| materials.materials[id as usize].name.clone()).collect::<Vec<_>>()
        };
        for (tree, near, far, name) in [
            (r"birch_01\birch_01_a", &["", "_lod1", "_lod2"][..], &["_lod3", "_lod4"][..], "billboard_birch_a"),
            (r"spruce_01\spruce_01_a", &[""], &["_lod2", "_lod3"], "billboard_a"),
            (r"milian_01\milian_01_large_green_a", &["", "_lod4"], &["_lod5"], "billboard"),
            (r"pine_aleppo_01\pine_aleppo_med_01", &["", "_lod3"], &["_lod4"], "billboard_med_01"),
            (r"yucca_01\yucca_01_sapling_c", &[""], &[], ""),
        ] {
            near.iter().for_each(|level| assert_eq!(cards(tree, level), Vec::<String>::new(), "{tree}{level}"));
            far.iter().for_each(|level| assert_eq!(cards(tree, level), [name], "{tree}{level}"));
        }
    }
}
