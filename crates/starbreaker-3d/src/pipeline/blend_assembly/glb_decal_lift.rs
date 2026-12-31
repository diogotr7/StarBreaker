//! The decal lift of a bundled `.glb`: [`GlbDecalLift`] (WOR-4819).
//!
//! `scene.blend` lifts its decals with a modifier. glTF has none, so the vertices of the file itself move. The
//! vertices and their weights are the decal group of a mesh asset (`paint_lifts::mesh_decal_group`), the distance is
//! the strength of the modifier (`decal_lift`), and the direction is the one that the modifier takes,
//! in Blender's own arithmetic (`starbreaker_blend::blender_mesh`). The `.glb` of a character has it too
//! ([`lift_character_part`], WOR-4888).

use starbreaker_blend::blender_mesh::vertex_normals;
use starbreaker_p4k::MappedP4k;

use super::decal_lift::{hull_decal_lift, is_hull_material, item_lift_limit};
use super::paint_lifts::{decal_sources, mesh_decal_group};
use super::{identify_meshes_with_decals, position_box, AssetSpace, MIN_DECAL_OFFSET_STRENGTH};
use crate::mtl::MtlFile;
use crate::nmc::NodeMeshCombo;
use crate::types::{EntityPayload, Mesh};

/// The lift of the decals of one export.
pub(crate) struct GlbDecalLift {
    hull: f64,
}

impl GlbDecalLift {
    /// `vehicle_length`: the longest side of the vehicle (metres), if the entity is one that has a box.
    pub(crate) fn new(vehicle_length: Option<f32>) -> Self {
        Self { hull: hull_decal_lift(vehicle_length) }
    }

    /// Lift the decals of the root entity or of a part on it.
    pub(crate) fn lift_entity(
        &self,
        p4k: &MappedP4k,
        mesh: &mut Mesh,
        materials: &Option<MtlFile>,
        nmc: Option<&NodeMeshCombo>,
        material_path: &str,
        geometry_path: &str,
    ) {
        let Some(own) = materials else { return };
        let source = crate::decomposed::material_source_path(p4k, own, material_path, geometry_path);
        let strength = if is_hull_material(&source) { self.hull } else { MIN_DECAL_OFFSET_STRENGTH };
        lift_decals(mesh, materials, nmc, AssetSpace::Entity, strength);
    }

    /// [`Self::lift_entity`] for each part.
    pub(crate) fn lift_children(&self, p4k: &MappedP4k, children: &mut [EntityPayload]) {
        use rayon::prelude::*;
        children.par_iter_mut().for_each(|child| {
            self.lift_entity(p4k, &mut child.mesh, &child.materials, child.nmc.as_ref(), &child.material_path, &child.geometry_path);
        });
    }
}

/// Lift the decals of the mesh of an interior object.
pub(crate) fn lift_interior(mesh: &mut Mesh, materials: &Option<MtlFile>) {
    lift_decals(mesh, materials, None, AssetSpace::InteriorFlat, MIN_DECAL_OFFSET_STRENGTH);
}

/// Lift the decals of the body, a garment or an item of a character.
pub(crate) fn lift_character_part(mesh: &mut Mesh, materials: &Option<MtlFile>, nmc: Option<&NodeMeshCombo>) {
    let strength = MIN_DECAL_OFFSET_STRENGTH.min(item_lift_limit(position_box(mesh.positions.iter().copied()), [1.0; 3]));
    lift_decals(mesh, materials, nmc, AssetSpace::Entity, strength);
}

/// Move the decal vertices of a mesh as the Displace modifier of the package does.
fn lift_decals(mesh: &mut Mesh, materials: &Option<MtlFile>, nmc: Option<&NodeMeshCombo>, space: AssetSpace, strength: f64) {
    let Some(own) = materials else { return };
    let Some(mut decals) = identify_meshes_with_decals(&[(String::new(), decal_sources(own))]).ok().and_then(|mut found| found.pop()) else {
        return;
    };
    // A package leaves these slots out before it looks for decals.
    decals.decal_materials.retain(|decal| !own.materials[decal.material_index].should_hide());
    let group = mesh_decal_group(mesh, nmc, space, materials, &decals).filter(|group| !group.vertex_indices.is_empty());
    let Some(group) = group else { return };
    // Not `super::vertex_normals`: on a sliver Blender's rounding gives another normal, or none (WOR-4888).
    let face_offsets: Vec<i32> = (0..=mesh.indices.len() / 3).map(|face| face as i32 * 3).collect();
    let normals = vertex_normals(&mesh.positions, &mesh.indices, &face_offsets);
    for vertex in group.vertex_indices {
        let weight = group.weights.get(&vertex).copied().unwrap_or(1.0);
        let by = strength as f32 * weight;
        mesh.positions[vertex] = std::array::from_fn(|axis| mesh.positions[vertex][axis] + normals[vertex][axis] * by);
    }
}

#[cfg(test)]
mod tests {
    use super::super::decal_lift::SMALL_HULL_DECAL_LIFT;
    use super::super::tests_decal_sheets::{quads, square};
    use super::super::{LARGE_HULL_DECAL_LIFT, PLAIN_DECAL_OFFSET_WEIGHT};
    use super::*;
    use crate::decomposed::texture_container_tests::fixture::archive_with_extra;

    /// Slots: paint, a print, a plain decal, a decal that is not drawn. No name says what a slot is.
    fn materials(source: &str) -> Option<MtlFile> {
        let xml = r#"<Material><SubMaterials>
            <Material Name="a" Shader="LayerBlend_V2"><Textures/></Material>
            <Material Name="b" Shader="MeshDecal" StringGenMask="%STENCIL_MAP"><Textures/></Material>
            <Material Name="c" Shader="MeshDecal" StringGenMask="%DIFFUSE_MAP"><Textures/></Material>
            <Material Name="d" Shader="NoDraw" StringGenMask="%DECAL"><Textures/></Material>
        </SubMaterials></Material>"#;
        let mut materials = crate::mtl::parse_mtl(&crate::test_xml::encode(xml)).unwrap();
        materials.source_path = Some(source.into());
        Some(materials)
    }

    /// One square of each slot, side by side.
    fn mesh() -> Mesh {
        quads(&[0, 1, 2, 3].map(|slot| (slot, square(slot as f32 * 3.0, 0.0, 0.0))))
    }

    /// How far each square went along its normal (metres). Each stays flat and keeps its place.
    fn rises(mesh: &Mesh) -> [f32; 4] {
        let start = self::mesh();
        std::array::from_fn(|quad| {
            let moved: Vec<_> = (quad * 4..quad * 4 + 4)
                .map(|vertex| std::array::from_fn::<_, 3, _>(|axis| mesh.positions[vertex][axis] - start.positions[vertex][axis]))
                .collect();
            assert!(moved.iter().all(|step| *step == moved[0] && step[0] == 0.0 && step[1] == 0.0), "{moved:?}");
            moved[0][2]
        })
    }

    const HULL: &str = "Data/Objects/Spaceships/Ships/AEGS/Gladius/aegs_gladius.mtl";

    #[test]
    fn the_prints_of_a_hull_go_over_its_paint() {
        let game = archive_with_extra(Vec::new());
        let rise = |length, source| {
            let mut mesh = mesh();
            GlbDecalLift::new(length).lift_entity(&game.p4k, &mut mesh, &materials(source), None, "", "");
            rises(&mesh)
        };
        let lifted = |lift: f64| [0.0, lift as f32, lift as f32 * PLAIN_DECAL_OFFSET_WEIGHT, 0.0];
        assert_eq!(rise(Some(20.0), HULL), lifted(LARGE_HULL_DECAL_LIFT));
        assert_eq!(rise(None, HULL), lifted(LARGE_HULL_DECAL_LIFT));
        assert_eq!(rise(Some(8.0), HULL), lifted(SMALL_HULL_DECAL_LIFT));
        for other in ["Data/Objects/Spaceships/Ships/AEGS/Gladius/aegs_gladius_int_master.mtl", "Data/Objects/Spaceships/Weapons/gun.mtl"] {
            assert_eq!(rise(Some(20.0), other), lifted(MIN_DECAL_OFFSET_STRENGTH), "{other}");
        }
    }

    #[test]
    fn an_interior_object_has_the_smallest_lift() {
        let mut mesh = mesh();
        lift_interior(&mut mesh, &materials(HULL));
        let lift = MIN_DECAL_OFFSET_STRENGTH as f32;
        assert_eq!(rises(&mesh), [0.0, lift, lift * PLAIN_DECAL_OFFSET_WEIGHT, 0.0]);
    }

    /// WOR-4888: as the modifier of the part has in `scene.blend` (`DecalLifts::of_character`).
    #[test]
    fn a_part_of_a_character_has_the_lift_of_an_item() {
        let mut mesh = mesh();
        lift_character_part(&mut mesh, &materials("Data/Objects/Characters/Human/male_v7/armor/arms.mtl"), None);
        let lift = item_lift_limit([1.0; 3], [1.0; 3]) as f32;
        assert!(f64::from(lift) < MIN_DECAL_OFFSET_STRENGTH);
        assert_eq!(rises(&mesh), [0.0, lift, lift * PLAIN_DECAL_OFFSET_WEIGHT, 0.0]);
    }

    /// WOR-4888: Blender rounds the angle of such a face to 0, so the vertex has no normal and the modifier leaves
    /// it where it is.
    #[test]
    fn the_tip_of_a_sliver_stays_as_in_blender() {
        let mut mesh = mesh();
        mesh.positions.splice(4..8, [[3.0, 0.0, 0.0], [4.0, 0.0, 0.0], [4.0, 1e-4, 0.0], [3.5, 1e-4, 0.0]]);
        lift_interior(&mut mesh, &materials(HULL));
        assert_eq!([4, 5].map(|vertex| mesh.positions[vertex][2]), [0.0, MIN_DECAL_OFFSET_STRENGTH as f32]);
    }
}
