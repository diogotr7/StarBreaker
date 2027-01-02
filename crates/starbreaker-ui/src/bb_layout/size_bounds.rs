//! Enabled authored size limits and their BuildingBlocks style overrides.
//!
//! Fixed bounds use canvas units and Percent bounds use the parent extent on
//! the same axis. A maximum below the minimum wins, as in grow-line sizing.

use super::Rect;
use crate::bb_scene::{BbNode, BbNodeId, BbScene, BbValue, parse_bb_value};

struct BoundFields {
    authored: &'static str,
    authored_enabled: &'static str,
    value: &'static str,
    enabled: &'static str,
    behavior: &'static str,
}

const WIDTH: [BoundFields; 2] = [
    BoundFields {
        authored: "minWidth",
        authored_enabled: "enableMinWidth",
        value: "MinSizeX",
        enabled: "EnableMinWidth",
        behavior: "MinWidthBehavior",
    },
    BoundFields {
        authored: "maxWidth",
        authored_enabled: "enableMaxWidth",
        value: "MaxSizeX",
        enabled: "EnableMaxWidth",
        behavior: "MaxWidthBehavior",
    },
];
const HEIGHT: [BoundFields; 2] = [
    BoundFields {
        authored: "minHeight",
        authored_enabled: "enableMinHeight",
        value: "MinSizeY",
        enabled: "EnableMinHeight",
        behavior: "MinHeightBehavior",
    },
    BoundFields {
        authored: "maxHeight",
        authored_enabled: "enableMaxHeight",
        value: "MaxSizeY",
        enabled: "EnableMaxHeight",
        behavior: "MaxHeightBehavior",
    },
];

fn bound(node: &BbNode, fields: &BoundFields, parent: f32, scale: f32) -> Option<f32> {
    let sizing = node.raw.get("sizing");
    let authored = sizing.and_then(|s| s.get(fields.authored));
    let authored_enabled = sizing
        .and_then(|s| s.get(fields.authored_enabled))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let enabled = node
        .raw
        .get(fields.enabled)
        .and_then(|v| v.as_bool())
        .unwrap_or(authored_enabled);
    if !enabled {
        return None;
    }
    let authored = parse_bb_value(authored);
    let (authored_value, authored_behavior) = match &authored {
        BbValue::Fixed(value) => (*value, "Fixed"),
        BbValue::Percent(value) => (*value, "Percent"),
        BbValue::Other { value, behavior } => (*value, behavior.as_str()),
    };
    let styled_value = node
        .raw
        .get(fields.value)
        .and_then(|v| v.as_f64())
        .map(|v| v as f32);
    // A style can enable a bound before another style supplies its number.
    // The disabled zero in the template is not that number.
    if styled_value.is_none() && !authored_enabled && authored_value == 0.0 {
        return None;
    }
    let value = styled_value.unwrap_or(authored_value);
    let behavior = node
        .raw
        .get(fields.behavior)
        .and_then(|v| v.as_str())
        .unwrap_or(authored_behavior);
    match behavior {
        "Fixed" => Some(value * scale),
        "Percent" => Some(value * parent),
        _ => None,
    }
}

pub(crate) fn size_limits(
    node: &BbNode,
    width: bool,
    parent: f32,
    scale: f32,
) -> (Option<f32>, Option<f32>) {
    let fields = if width { &WIDTH } else { &HEIGHT };
    (
        bound(node, &fields[0], parent, scale),
        bound(node, &fields[1], parent, scale),
    )
}

pub(crate) fn clamp_limits(value: f32, min: Option<f32>, max: Option<f32>) -> f32 {
    let value = min.map_or(value, |min| value.max(min));
    max.map_or(value, |max| value.min(max))
}

pub(crate) fn clamp_axis(node: &BbNode, width: bool, value: f32, parent: f32, scale: f32) -> f32 {
    let (min, max) = size_limits(node, width, parent, scale);
    clamp_limits(value, min, max)
}

/// Reapply bounds after flex stretching, keeping the item's pivot in its slot.
pub(crate) fn bound_flex_rect(
    scene: &BbScene,
    id: BbNodeId,
    rect: Rect,
    parent: Rect,
    sx: f32,
    sy: f32,
) -> Rect {
    let Some(node) = scene.nodes.get(&id) else {
        return rect;
    };
    let w = clamp_axis(node, true, rect.w, parent.w, sx);
    let h = clamp_axis(node, false, rect.h, parent.h, sy);
    Rect {
        x: rect.x + (rect.w - w) * node.pivot.x,
        y: rect.y + (rect.h - h) * node.pivot.y,
        w,
        h,
    }
}

/// Update a flex item's main extent after shrink or stretch and return the
/// change in occupied space, so placement uses the same bounds as measurement.
pub(crate) fn bound_flow_main(
    scene: &BbScene,
    item: &mut (BbNodeId, f32, f32, bool),
    parent: Rect,
    row: bool,
    sx: f32,
    sy: f32,
) -> f32 {
    let Some(node) = scene.nodes.get(&item.0) else {
        return 0.0;
    };
    let (main, extent, scale) = if row {
        (&mut item.1, parent.w, sx)
    } else {
        (&mut item.2, parent.h, sy)
    };
    let old = *main;
    *main = clamp_axis(node, row, old, extent, scale);
    *main - old
}

/// Keep a nested canvas's Fixed limits in the same units as its item sizes.
pub(crate) fn scale_fixed_bounds(node: &mut BbNode, sx: f32, sy: f32) {
    for (fields, scale) in [(&WIDTH, sx), (&HEIGHT, sy)] {
        for field in fields {
            let authored = node
                .raw
                .get_mut("sizing")
                .and_then(|s| s.get_mut(field.authored));
            let behavior = authored
                .as_ref()
                .and_then(|a| a.get("behavior"))
                .and_then(|b| b.as_str());
            let fixed = behavior.is_none_or(|b| b == "Fixed");
            if fixed && let Some(value) = authored.and_then(|a| a.get_mut("value")) {
                scale_number(value, scale);
            }
            let styled_fixed = node
                .raw
                .get(field.behavior)
                .and_then(|b| b.as_str())
                .map_or(fixed, |b| b == "Fixed");
            if styled_fixed && let Some(value) = node.raw.get_mut(field.value) {
                scale_number(value, scale);
            }
        }
    }
}

fn scale_number(value: &mut serde_json::Value, scale: f32) {
    if let Some(number) = value.as_f64() {
        *value = serde_json::json!(number * f64::from(scale));
    }
}
