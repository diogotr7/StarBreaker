//! Colour-field bindings: `BuildingBlocks_BindingsColorField` ops write a
//! runtime colour into a widget field (`BackgroundColor`, `FillColor`, ...).
//!
//! [`BindingResolver::resolve_field_color`] evaluates the field's input op to a
//! `ColorStyle` / literal colour value. Supported producer:
//! `BuildingBlocks_ColorFromBooleanToggle` (`colorIfTrue` / `colorIfFalse`
//! picked by its boolean `input`; the RSI HUD indicator rows'
//! `flightcontroller.*` bars). Other producers resolve to `None` and leave the
//! widget's authored/styled colour.
//!
//! [`resolve_color_fields_into_scene`] turns each resolved binding into a
//! synthetic unconditional `inlineStyles` entry carrying a
//! `FieldModifierColor`, so the existing modifier kernel resolves the palette
//! token for the node's cascade and the binding (a runtime value) outranks
//! every style tier, like the node's own inline styles.

use crate::bb_scene::{BbNodeId, BbScene};
use crate::defaults::DefaultValueRegistry;

use super::util::parse_points_to_or_ptr;
use super::BindingResolver;

/// Name prefix of the synthetic inline entry a colour binding writes; one
/// entry per field, replaced when an outer canvas re-resolves the binding.
const BINDING_ENTRY_PREFIX: &str = "__BindingsColorField:";

impl BindingResolver {
    /// Resolve the colour value bound to `field` of `node_id`, or `None` when
    /// no colour binding targets it or its input cannot be evaluated.
    pub fn resolve_field_color(
        &self,
        node_id: BbNodeId,
        field: &str,
        defaults: &DefaultValueRegistry,
    ) -> Option<serde_json::Value> {
        let input_ptrs = self
            .widget_field_to_input_ptrs
            .get(&(node_id, field.to_string()))?;
        input_ptrs
            .iter()
            .find_map(|&ptr| self.eval_color_ptr(ptr, defaults))
    }

    fn eval_color_ptr(&self, ptr: BbNodeId, defaults: &DefaultValueRegistry) -> Option<serde_json::Value> {
        let op = self.ptr_to_op.get(&ptr)?;
        match op.get("_Type_").and_then(|v| v.as_str())? {
            "BuildingBlocks_ColorFromBooleanToggle" => {
                let mut seen = std::collections::HashSet::new();
                let value = self.eval_bool_ptr_from_field(op.get("input"), defaults, &mut seen)?;
                let key = if value { "colorIfTrue" } else { "colorIfFalse" };
                op.get(key).filter(|c| !c.is_null()).cloned()
            }
            _ => None,
        }
    }
}

/// Write every resolvable `BindingsColorField` of the scene onto its widget as
/// a synthetic inline `FieldModifierColor` entry (see the module doc).
pub fn resolve_color_fields_into_scene(scene: &mut BbScene, defaults: &DefaultValueRegistry) {
    let targets: Vec<(BbNodeId, String)> = scene
        .operations
        .iter()
        .filter(|op| op.get("_Type_").and_then(|v| v.as_str()) == Some("BuildingBlocks_BindingsColorField"))
        .filter_map(|op| {
            let widget = parse_points_to_or_ptr(op.get("widget"))?;
            let field = op.get("field").and_then(|v| v.as_str())?;
            Some((widget, field.to_string()))
        })
        .collect();
    if targets.is_empty() {
        return;
    }
    let resolver = BindingResolver::from_operations(&scene.operations);
    for (widget, field) in targets {
        let Some(color) = resolver.resolve_field_color(widget, &field, defaults) else {
            continue;
        };
        let Some(raw) = scene.nodes.get_mut(&widget).and_then(|n| n.raw.as_object_mut()) else {
            continue;
        };
        let name = format!("{BINDING_ENTRY_PREFIX}{field}");
        let entry = serde_json::json!({
            "_Type_": "BuildingBlocks_StyleEntry",
            "name": name,
            "modifiers": [{
                "_Type_": "BuildingBlocks_FieldModifierColor",
                "field": field,
                "color": color,
            }],
        });
        let inline = raw
            .entry("inlineStyles")
            .or_insert_with(|| serde_json::Value::Array(Vec::new()));
        if !inline.is_array() {
            *inline = serde_json::Value::Array(Vec::new());
        }
        let list = inline.as_array_mut().expect("set to an array above");
        list.retain(|e| e.get("name").and_then(|v| v.as_str()) != Some(name.as_str()));
        list.push(entry);
    }
}
