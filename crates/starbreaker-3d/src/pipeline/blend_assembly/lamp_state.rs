//! The state of the lamps of `scene.blend` in the Realistic lighting mode, the mode of a new scene: [`LampStates`].
//!
//! The port of the Realistic part of the add-on's `importer/area_lights.py` and `runtime/lamp_game_terms.py`,
//! which have the reasons. Each lamp casts shadows (`build_lamp` does that). The terms that only the game
//! has are off: the links out of the forced fade and the clip box are muted (`write_light_node_tree`), the
//! glossy-only copy of a lamp (`light_specular.rs`) is not drawn, and the lamp itself shows in glossy rays
//! again. A lamp can have a collection of meshes that throw no shadow in its light (`lamp_blockers.rs`).
//!
//! What this module changes has the mark of the add-on, so that its Game match mode takes it back.

use std::collections::HashMap;

use serde_json::json;
use starbreaker_blend::dna::{layout, Record};
use starbreaker_blend::{write_ptr, IdPropValue, PtrAlloc, OB_HIDE_GLOSSY};
use starbreaker_nodes::to_python_json;

use super::ExtractedLight;

/// On a lamp that the mode changed (`PROP_REALISTIC_CHANGED`).
const CHANGED_PROPERTY: &str = "starbreaker_realistic_changed";
/// `OB_HIDE_RENDER`.
const HIDE_RENDER: i16 = 1 << 2;

/// What the mode did to the lamps of one scene.
#[derive(Default)]
pub(super) struct LampStates {
    /// The links of the node trees that are muted.
    pub(super) muted_links: usize,
    hidden_copies: usize,
    shown_lamps: usize,
    /// Lamp -> the address of its `LightLinking`, and the block.
    links: HashMap<usize, (u64, Record)>,
}

impl LampStates {
    /// The visibility flags of a lamp in this mode. The lamp gets the mark when they change.
    pub(super) fn show(&mut self, light: &ExtractedLight, properties: &mut Vec<(String, IdPropValue)>) -> i16 {
        let shown = if light.specular_multiplier.is_some() {
            self.hidden_copies += 1;
            light.hidden_rays | HIDE_RENDER
        } else {
            self.shown_lamps += usize::from(light.hidden_rays & OB_HIDE_GLOSSY != 0);
            light.hidden_rays & !OB_HIDE_GLOSSY
        };
        if shown != light.hidden_rays {
            properties.push((CHANGED_PROPERTY.to_string(), IdPropValue::Bool(true)));
        }
        shown
    }

    /// Give the lamps their blocker collections. `collections`: lamp -> the address. `objects`: the `Object` of each lamp.
    pub(super) fn link(&mut self, ptrs: &mut PtrAlloc, collections: &HashMap<usize, u64>, objects: &mut [Vec<u8>]) {
        for (lamp, object) in objects.iter_mut().enumerate() {
            let Some(&collection) = collections.get(&lamp) else { continue };
            let ptr = ptrs.alloc();
            write_ptr(object, layout("Object").offset("light_linking"), ptr);
            let mut link = Record::new("LightLinking");
            link.ptr("blocker_collection", collection);
            self.links.insert(lamp, (ptr, link));
        }
    }

    /// Write what the `Object` of a lamp points at.
    pub(super) fn write_link(&self, out: &mut dyn starbreaker_blend::BlendSink, lamp: usize) {
        if let Some((ptr, link)) = self.links.get(&lamp) {
            link.write(out, b"DATA", *ptr);
        }
    }

    /// `starbreaker_area_light_report`. `with_exclusions`: the lamps that have a blocker collection.
    pub(super) fn report(&self, lamps: usize, with_exclusions: usize) -> String {
        to_python_json(&json!({
            "lighting_mode": "REALISTIC",
            "shadow_on": lamps,
            "shadow_off": 0,
            "lamps_linked": 0,
            "lamps_with_shadow_exclusions": with_exclusions,
            "game_term_links_muted": self.muted_links,
            "glossy_copies_hidden": self.hidden_copies,
            "lamps_glossy_shown": self.shown_lamps,
        }))
    }
}
