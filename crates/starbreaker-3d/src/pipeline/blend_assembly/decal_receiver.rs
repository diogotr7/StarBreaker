//! What the projected decals and the lamps see of a mesh object: [`modifiers`].
//!
//! The NoDraw faces are out and the glass panes are apart: `scene.blend` has these modifiers
//! (`face_modifiers.rs`), and [`modifiers`] says for which slots.

use std::sync::Arc;

use serde_json::Value;
use starbreaker_blend::projected_decals::{Displace, Modifiers, RestPose};

use super::scene_materials::SceneMaterial;

/// The modifiers of an object whose slots have these materials.
pub(super) fn modifiers(materials: &[Option<&SceneMaterial>], armature: Option<Arc<RestPose>>, displace: Option<Displace>) -> Modifiers {
    let slots = |is: fn(&SceneMaterial) -> bool| (0..).zip(materials).filter(|(_, material)| material.is_some_and(is)).map(|(slot, _)| slot).collect();
    Modifiers { removed: slots(is_nodraw), panes: slots(is_culled_glass), armature, displace }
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
        assert_eq!(modifiers(&slots, None, None), Modifiers { removed: vec![1], panes: vec![3], ..Modifiers::default() });
    }
}
