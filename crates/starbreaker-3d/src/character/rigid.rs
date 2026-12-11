//! The one rule for a rigid item on a port (plan section 3.3 point 7): an
//! item that is not skinned to the character (a backpack, a weapon on the
//! back) hangs on one bone of the piece that owns the port. Piercings are
//! wrap-deformed head items ([`super::items`]), not rigid items.
//!
//! The engine places it from the port's `SItemPortDefAttachmentImplementationBone`
//! helper: the bone (`Helper.Name`), an offset from the bone (`Offset`, a
//! `QuatT` with the rotation in degrees) and the item's own helper
//! (`ItemOffsetHelperName`: a node of the item's mesh, or a bone of its
//! `.cdf` skeleton) that must land on that place. So the item root, in the
//! bone's space, is `offset × inverse(item helper)`.
//!
//! - [`Mount`] / [`mount`] / [`port_mount`]: a port's bone, offset, item helper and
//!   pendulum values, with the helper node chosen by the wearer's and the
//!   item's tags (`SubHelpers` tagged `Female`, `shouldered`; an untagged
//!   sub-helper is never chosen).
//!   A hand port (`usegripdata`) takes the item's grip instead of the port's
//!   item helper ([`super::grip`]).
//! - [`item_root`]: the bone-to-item-root transform.
//! - [`helper_transform`] / [`helpers`]: an item helper (or all of them) in the item's
//!   own space, from the item's geometry file (`.cdf` → its `.chr` bones; `.cga`/`.cgf` → NMC nodes).
//! - [`rigid_geometry`]: a rigid item's geometry for a gender: its gender
//!   node's, else its root's (most backpacks have only a root).

use glam::{EulerRot, Mat4, Quat, Vec3};
use starbreaker_datacore::Database;
use starbreaker_datacore::query::value::Value;
use starbreaker_datacore::types::Record;
use starbreaker_p4k::MappedP4k;

use super::CharacterError;

/// Where a rigid item hangs: the port, the bone of the owner piece, the
/// offset from that bone and the item's helper that lands there.
#[derive(Debug, Clone, PartialEq)]
pub struct Mount {
    pub port: String,
    pub bone: String,
    /// Bone → port place.
    pub offset: Mat4,
    /// Node or bone of the item; empty: the item root. On a hand port, the
    /// item's grip helper ([`super::grip`]) once the item is known.
    pub item_helper: String,
    /// A hand port (flag `usegripdata`): the item's grip data places it.
    pub hand: bool,
    /// The helper's `SimulationParams` (the pendulum of a slung item: mass,
    /// damping, cone angle, ...), as the game data has them; `null` when none.
    /// Recorded only: the item stays fixed to its bone (plan 3.3 point 9).
    pub pendulum: serde_json::Value,
}

/// The [`Mount`] of `port` (an `SItemPortDef` value) for a wearer with
/// `tags`, or `None` when the port does not attach to a bone.
pub fn mount(port: &Value, tags: &[String]) -> Option<Mount> {
    let implementation = field(port, "AttachmentImplementation")?;
    if !matches!(implementation, Value::Object { type_name, .. } if *type_name == BONE_ATTACHMENT) {
        return None;
    }
    let helper = helper_for(field(implementation, "Helper")?, tags)?;
    let offset = field(helper, "Offset");
    let vec = |name: &str| {
        let v = offset.and_then(|o| field(o, name));
        Vec3::new(num(v, "x"), num(v, "y"), num(v, "z"))
    };
    Some(Mount {
        port: text(field(port, "Name")?)?,
        bone: text(field(helper, "Name")?)?,
        offset: offset_matrix(vec("Position"), vec("Rotation")),
        item_helper: field(helper, "ItemOffsetHelperName").and_then(text).unwrap_or_default(),
        hand: field(port, "Flags")
            .and_then(text)
            .is_some_and(|f| f.split_whitespace().any(|w| w.eq_ignore_ascii_case(super::carry::HAND_FLAG))),
        pendulum: field(helper, "SimulationParams").map(value_json).unwrap_or_default(),
    })
}

/// The [`Mount`] of the port `name` (any case) of `record` for a wearer
/// with `tags`; `None` when the record has no such bone port.
pub fn port_mount(db: &Database, record: &Record, name: &str, tags: &[String]) -> Result<Option<Mount>, CharacterError> {
    let Ok(path) = db.compile_path::<Value>(record.struct_id(), "Components[SItemPortContainerComponentParams].Ports") else {
        return Ok(None);
    };
    let values = db
        .query::<Value>(&path, record)
        .map_err(|e| CharacterError::Loadout(format!("item ports of {}: {e}", record.id)))?;
    Ok(values
        .iter()
        .flat_map(|ports| match ports {
            Value::Array(items) => items.iter().collect::<Vec<_>>(),
            other => vec![other],
        })
        .find(|port| field(port, "Name").and_then(text).is_some_and(|n| n.eq_ignore_ascii_case(name)))
        .and_then(|port| mount(port, tags)))
}

/// A port `Offset`: translation, then the rotation (`Ang3`, degrees) in the
/// order the ship loadout's port offsets use (`pipeline/nmc_bridge.rs`).
pub fn offset_matrix(position: Vec3, rotation_degrees: Vec3) -> Mat4 {
    let r = rotation_degrees * (std::f32::consts::PI / 180.0);
    Mat4::from_translation(position) * Mat4::from_quat(Quat::from_euler(EulerRot::XYZ, r.x, r.y, r.z))
}

/// The item root in the bone's space: the port offset, then the inverse of
/// the item's helper (`None`: the root is the helper).
pub fn item_root(offset: Mat4, helper: Option<Mat4>) -> Mat4 {
    match helper {
        Some(h) => offset * h.inverse(),
        None => offset,
    }
}

/// The helper `name` of the item whose geometry is `geometry` (DataCore
/// path), in the item's space: a bone of the `.chr` a `.cdf` names, or a
/// node of a `.cga`/`.cgf` ([`helpers`]). Errors when the file cannot be read
/// or has no such helper (the port asks for one the item does not have).
pub fn helper_transform(p4k: &MappedP4k, geometry: &str, name: &str) -> Result<Mat4, CharacterError> {
    helpers(p4k, geometry)?
        .into_iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, m)| m)
        .ok_or_else(|| CharacterError::Loadout(format!("{geometry}: no helper {name}")))
}

/// Every helper of the item whose geometry is `geometry` (DataCore path),
/// with its transform in the item's space: the bones of the `.chr` a `.cdf`
/// names, or the nodes of a `.cga`/`.cgf`. A rigid piece's port bones are
/// these (a backpack's back-port nodes).
pub fn helpers(p4k: &MappedP4k, geometry: &str) -> Result<Vec<(String, Mat4)>, CharacterError> {
    let read = |path: &str| super::p4k_read(p4k, &format!(r"Data\{}", path.trim_start_matches(['/', '\\']).replace('/', r"\")));
    if geometry.to_ascii_lowercase().ends_with(".cdf") {
        let model = super::cdf::model_path(&read(geometry)?)?;
        let bones = crate::skeleton::parse_skeleton(&read(&model)?)
            .ok_or_else(|| CharacterError::Loadout(format!("{model}: no bone table")))?;
        return Ok(bones.iter().map(|b| (b.name.clone(), crate::pipeline::nmc_bridge::bone_world_transform(b))).collect());
    }
    let (nodes, _) = crate::nmc::parse_nmc_full(&read(geometry)?)
        .ok_or_else(|| CharacterError::Loadout(format!("{geometry}: no node table")))?;
    Ok(nodes.iter().map(|n| (n.name.clone(), mat4_from_rows(&n.bone_to_world))).collect())
}

/// A rigid item's geometry for `gender`: the geometry of its node tagged
/// with exactly the gender, else its root geometry. `None` when it has none.
pub fn rigid_geometry(db: &Database, record: &Record, gender: &str) -> Option<String> {
    let variants = starbreaker_datacore::loadout::sub_geometry_variants(db, record);
    variants
        .iter()
        .find(|v| v.tag.eq_ignore_ascii_case(gender) && !v.geometry_path.is_empty())
        .map(|v| v.geometry_path.clone())
        .or_else(|| {
            let path = db
                .compile_path::<Value>(record.struct_id(), "Components[SGeometryResourceParams].Geometry.Geometry.Geometry.path")
                .ok()?;
            db.query::<Value>(&path, record).ok()?.iter().find_map(text)
        })
}

const BONE_ATTACHMENT: &str = "SItemPortDefAttachmentImplementationBone";

/// The helper of an `SItemPortDefHelperNode`: the first sub-node with tags
/// that `tags` (the wearer's and the item's) all holds (recursively), else
/// the node's own. A sub-node with no tags selects nothing: the data has
/// blank ones (no tags, no bone) before the tagged ones.
fn helper_for<'v, 'a>(node: &'v Value<'a>, tags: &[String]) -> Option<&'v Value<'a>> {
    if let Some(Value::Array(subs)) = field(node, "SubHelpers") {
        for sub in subs {
            let need = field(sub, "Tags").and_then(text).unwrap_or_default();
            let mut need = need.split_whitespace().peekable();
            if need.peek().is_some() && need.all(|n| tags.iter().any(|t| t.eq_ignore_ascii_case(n))) {
                return helper_for(sub, tags);
            }
        }
    }
    field(node, "Helper")
}

/// A DataCore value as JSON: objects carry their struct name as `_Type_`.
pub(crate) fn value_json(v: &Value) -> serde_json::Value {
    use serde_json::json;
    match v {
        Value::Null => serde_json::Value::Null,
        Value::Bool(v) => json!(v),
        Value::String(s) | Value::Enum(s) | Value::Locale(s) => json!(s),
        Value::Int8(v) => json!(v),
        Value::Int16(v) => json!(v),
        Value::Int32(v) => json!(v),
        Value::Int64(v) => json!(v),
        Value::UInt8(v) => json!(v),
        Value::UInt16(v) => json!(v),
        Value::UInt32(v) => json!(v),
        Value::UInt64(v) => json!(v),
        Value::Float(v) => json!(v),
        Value::Double(v) => json!(v),
        Value::Guid(v) => json!(v.to_string()),
        Value::Array(a) => serde_json::Value::Array(a.iter().map(value_json).collect()),
        Value::Object { type_name, fields, .. } => {
            let mut m = serde_json::Map::new();
            m.insert("_Type_".into(), json!(type_name));
            for (k, v) in fields {
                m.insert((*k).into(), value_json(v));
            }
            serde_json::Value::Object(m)
        }
    }
}

/// A 3×4 row-major matrix as a [`Mat4`].
fn mat4_from_rows(m: &[[f32; 4]; 3]) -> Mat4 {
    Mat4::from_cols_array(&[
        m[0][0], m[1][0], m[2][0], 0.0, //
        m[0][1], m[1][1], m[2][1], 0.0, //
        m[0][2], m[1][2], m[2][2], 0.0, //
        m[0][3], m[1][3], m[2][3], 1.0,
    ])
}

fn num(v: Option<&Value>, name: &str) -> f32 {
    match v.and_then(|v| field(v, name)) {
        Some(Value::Float(f)) => *f,
        Some(Value::Double(d)) => *d as f32,
        _ => 0.0,
    }
}

fn text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) | Value::Enum(s) if !s.is_empty() => Some((*s).to_owned()),
        _ => None,
    }
}

fn field<'v, 'a>(v: &'v Value<'a>, name: &str) -> Option<&'v Value<'a>> {
    match v {
        Value::Object { fields, .. } => fields.iter().find(|(k, _)| *k == name).map(|(_, v)| v),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
