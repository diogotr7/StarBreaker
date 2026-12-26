//! What a mesh object is before the projected decals draw on it: [`Preparation`] and [`modifiers`].
//!
//! The add-on's per-object step (`importer/orchestration.py`) runs first in each load. It takes the NoDraw
//! faces out (`nodraw_faces.py`) and moves the glass panes apart (`glass_panes.py`): `scene.blend` has these
//! modifiers (`face_modifiers.rs`), and [`modifiers`] says for which slots. It also gives the mesh of a painted
//! interior the coordinates of its decals (`layer_blend_decals.py`), which `scene.blend` does not have. The decal
//! meshes come from the result.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value};
use starbreaker_blend::blender_bmesh::Layer;
use starbreaker_blend::projected_decals::{Displace, Modifiers};
use starbreaker_blend::relief_hosts::Mesh;

use super::package_files::{text, PackageFiles};
use super::scene_materials::SceneMaterial;

const COLOR: &str = "Color";
/// The layer of the coordinates (`DECAL_COORDINATES`).
const DECAL_COORDINATES: &str = "starbreaker_decal_coordinates";

/// Finds out what the add-on does to each object. Objects share the answer for a sidecar.
pub(super) struct Preparation<'a> {
    files: &'a PackageFiles<'a>,
    has_painted_decals: Mutex<HashMap<String, bool>>,
}

impl<'a> Preparation<'a> {
    pub(super) fn new(files: &'a PackageFiles<'a>) -> Self {
        Self { files, has_painted_decals: Mutex::default() }
    }

    /// The mesh with the layers that the add-on adds. `sidecar`: the materials that the object has now.
    pub(super) fn mesh(&self, mesh: &Arc<Mesh>, sidecar: Option<&str>) -> Result<Arc<Mesh>, String> {
        let is_wanted = |path: &str| {
            if let Some(&known) = self.has_painted_decals.lock().expect("no reader panics").get(path) {
                return known;
            }
            let found = self.files.sidecar(path).is_some_and(|sidecar| sidecar.records.iter().any(has_diffuse_decal));
            self.has_painted_decals.lock().expect("no reader panics").insert(path.to_string(), found);
            found
        };
        if !sidecar.is_some_and(is_wanted) {
            return Ok(mesh.clone());
        }
        let coordinates = |layer: &Layer| match layer {
            Layer::ByteColor(colors) => Ok(Layer::Float3(colors.iter().map(decal_coordinates).collect())),
            _ => Err("the vertex colours of a painted interior are not bytes"),
        };
        let mut made = Mesh::clone(mesh);
        if let Some(layer) = mesh.corner_layer(COLOR) {
            made.arrays.corner_layers.push(coordinates(layer)?);
            made.corner_names.push(DECAL_COORDINATES.into());
        } else if let Some(layer) = mesh.vert_layer(COLOR) {
            made.arrays.vert_layers.push(coordinates(layer)?);
            made.vert_names.push(DECAL_COORDINATES.into());
        }
        Ok(Arc::new(made))
    }
}

/// `diffuse_decal_texture`: the record of a wall with painted decals.
fn has_diffuse_decal(record: &Map<String, Value>) -> bool {
    let tokens = record.get("decoded_feature_flags").and_then(|flags| flags.get("tokens")).and_then(Value::as_array);
    let has = |token: &str| tokens.into_iter().flatten().filter_map(Value::as_str).any(|own| own.eq_ignore_ascii_case(token));
    let slots = record.get("texture_slots").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_object);
    text(record, "shader_family") == Some("LayerBlend_V2")
        && has("DECALS")
        && !has("WEAR_DIRT_AO_VERTEX")
        && slots.into_iter().any(|slot| text(slot, "slot") == Some("TexSlot9") && text(slot, "export_path").is_some_and(|path| !path.is_empty()))
}

/// `decode_decal_coordinates`: 12 bits for each axis in the colour.
fn decal_coordinates(&[r, g, b, _]: &[u8; 4]) -> [f32; 3] {
    let packed = u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b);
    let axis = |bits: u32| (f64::from(bits & 4095) / 4095.0 * 4.0 - 0.5) as f32;
    [axis(packed >> 12), axis(packed), 0.0]
}

/// The modifiers of an object whose slots have these materials.
pub(super) fn modifiers(materials: &[Option<&SceneMaterial>], displace: Option<Displace>) -> Modifiers {
    let slots = |is: fn(&SceneMaterial) -> bool| (0..).zip(materials).filter(|(_, material)| material.is_some_and(is)).map(|(slot, _)| slot).collect();
    Modifiers { removed: slots(is_nodraw), panes: slots(is_culled_glass), displace }
}

fn is_nodraw(material: &SceneMaterial) -> bool {
    material.properties.text("starbreaker_template_key") == Some("nodraw")
}

fn is_culled_glass(material: &SceneMaterial) -> bool {
    let record = || serde_json::from_str::<Value>(material.properties.text("starbreaker_submaterial_json")?).ok();
    material.properties.text("starbreaker_shader_family") == Some("GlassPBR")
        && record().is_some_and(|record| record.pointer("/alpha_config/cull_back") == Some(&Value::Bool(true)))
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use starbreaker_blend::{IdPropValue, Properties, PtrAlloc};
    use starbreaker_blend::node_tree::NodeTree;

    use super::super::tests_scene_materials::file;
    use super::*;

    fn material(properties: Value) -> SceneMaterial {
        let mut ptrs = PtrAlloc::new(0x1000);
        let properties = properties.as_object().unwrap().iter().map(|(name, value)| (name.clone(), IdPropValue::String(value.as_str().unwrap().into())));
        let properties = Properties::new(&mut ptrs, properties.collect());
        SceneMaterial { properties, ..SceneMaterial::plain(&mut ptrs, NodeTree::default()) }
    }

    #[test]
    fn nodraw_faces_go_and_culled_glass_moves() {
        let glass = |cull_back: bool| json!({"starbreaker_shader_family": "GlassPBR", "starbreaker_submaterial_json": json!({"alpha_config": {"cull_back": cull_back}}).to_string()});
        let own = [json!({"starbreaker_template_key": "nodraw"}), glass(true), json!({"starbreaker_shader_family": "Illum"}), glass(false)].map(material);
        let slots = [Some(&own[2]), Some(&own[0]), None, Some(&own[1]), Some(&own[3])];
        assert_eq!(modifiers(&slots, None), Modifiers { removed: vec![1], panes: vec![3], displace: None });
    }

    #[test]
    fn a_painted_wall_gets_the_coordinates_of_its_decals() {
        let sidecar = |family: &str| {
            let record = json!({"shader_family": family, "decoded_feature_flags": {"tokens": ["Decals"]}, "texture_slots": [{"slot": "TexSlot9", "export_path": "Data/a.png"}]});
            json!({"submaterials": [record]}).to_string().into_bytes()
        };
        let files = [file("wall.json", sidecar("LayerBlend_V2")), file("hull.json", sidecar("HardSurface"))];
        let files = PackageFiles::new(&files, None, None, None);
        let preparation = Preparation::new(&files);
        let mut mesh = Mesh::default();
        mesh.corner_names.push(COLOR.into());
        mesh.arrays.corner_layers.push(Layer::ByteColor(vec![[255, 240, 0, 9], [0, 0x0f, 0xff, 9]]));
        let mesh = Arc::new(mesh);
        assert!(Arc::ptr_eq(&preparation.mesh(&mesh, Some("hull.json")).unwrap(), &mesh));
        assert!(Arc::ptr_eq(&preparation.mesh(&mesh, None).unwrap(), &mesh));
        let made = preparation.mesh(&mesh, Some("wall.json")).unwrap();
        assert!(matches!(made.corner_layer(DECAL_COORDINATES), Some(Layer::Float3(values)) if values == &[[3.5, -0.5, 0.0], [-0.5, 3.5, 0.0]]));
    }
}
