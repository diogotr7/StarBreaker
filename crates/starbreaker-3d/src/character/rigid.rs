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
//! - [`Mount`] / [`mount`] / [`port_mount`]: a port's bone, offset and item helper, with the
//!   helper node chosen for the wearer's tags (`SubHelpers` tagged `Female`).
//! - [`item_root`]: the bone-to-item-root transform.
//! - [`helper_transform`]: the item helper in the item's own space, from the
//!   item's geometry file (`.cdf` → its `.chr` bones; `.cga`/`.cgf` → NMC nodes).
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
    /// Node or bone of the item; empty: the item root.
    pub item_helper: String,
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
/// node of a `.cga`/`.cgf`. Errors when the file cannot be read or has no
/// such helper (the port asks for one the item does not have).
pub fn helper_transform(p4k: &MappedP4k, geometry: &str, name: &str) -> Result<Mat4, CharacterError> {
    let read = |path: &str| super::p4k_read(p4k, &format!(r"Data\{}", path.trim_start_matches(['/', '\\']).replace('/', r"\")));
    let missing = || CharacterError::Loadout(format!("{geometry}: no helper {name}"));
    if geometry.to_ascii_lowercase().ends_with(".cdf") {
        let model = super::cdf::model_path(&read(geometry)?)?;
        let bones = crate::skeleton::parse_skeleton(&read(&model)?)
            .ok_or_else(|| CharacterError::Loadout(format!("{model}: no bone table")))?;
        let bone = bones.iter().find(|b| b.name.eq_ignore_ascii_case(name)).ok_or_else(missing)?;
        return Ok(crate::pipeline::nmc_bridge::bone_world_transform(bone));
    }
    let (nodes, _) = crate::nmc::parse_nmc_full(&read(geometry)?)
        .ok_or_else(|| CharacterError::Loadout(format!("{geometry}: no node table")))?;
    let node = nodes.iter().find(|n| n.name.eq_ignore_ascii_case(name)).ok_or_else(missing)?;
    Ok(mat4_from_rows(&node.bone_to_world))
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

/// The helper of an `SItemPortDefHelperNode`: the first sub-node whose tags
/// the wearer all has (recursively), else the node's own.
fn helper_for<'v, 'a>(node: &'v Value<'a>, tags: &[String]) -> Option<&'v Value<'a>> {
    if let Some(Value::Array(subs)) = field(node, "SubHelpers") {
        for sub in subs {
            let need = field(sub, "Tags").and_then(text).unwrap_or_default();
            if need.split_whitespace().all(|n| tags.iter().any(|t| t.eq_ignore_ascii_case(n))) {
                return helper_for(sub, tags);
            }
        }
    }
    field(node, "Helper")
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
