//! The grip data of a held item (step W1b): an item on a hand port (port
//! flag `usegripdata`) is placed by the item's own grip for that hand, not by
//! the port's item helper.
//!
//! The data: `SEntityComponentCarryableParams.gripData.grips[]`, each with a
//! `handMode` (`EHandMode`: `RightHand` / `LeftHand`) and a `handGrip`: the
//! item's helper that the hand holds (`optionalHelper`; empty: the item root)
//! and an offset from it. The engine's first grip for a hand is its default
//! carry style (the rifle: `Right`, the medgun vial: `1H_Standard` before
//! `1H_Reverse`).
//!
//! The port does not name its hand. Its bone does, by its side: the actor
//! skeleton is in the engine's character axes (+X right, +Y forward, +Z up),
//! so a hand bone at +X in the rest pose is the right hand.
//!
//! - [`Hand`] / [`Hand::of_bone`]: the hand of a hand port's bone.
//! - [`Grip`] / [`grip`]: an item's first grip for a hand.
//! - [`grip_hands`]: the hands an item has a grip for (the hand menus of the
//!   item catalogue offer an item only to those hands, WOR-1658).

use glam::{Mat4, Vec3};
use starbreaker_datacore::Database;
use starbreaker_datacore::query::value::Value;
use starbreaker_datacore::types::Record;
use starbreaker_p4k::MappedP4k;

use super::CharacterError;
use super::rigid::offset_matrix;

/// A hand of the character (the game's `EHandMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hand {
    Right,
    Left,
}

impl Hand {
    /// The `EHandMode` value of this hand.
    pub fn mode(self) -> &'static str {
        match self {
            Hand::Right => "RightHand",
            Hand::Left => "LeftHand",
        }
    }

    /// The hand whose rest-pose side holds `position` (character space).
    pub fn of_position(position: Vec3) -> Option<Self> {
        match position.x {
            x if x > 0.0 => Some(Hand::Right),
            x if x < 0.0 => Some(Hand::Left),
            _ => None,
        }
    }

    /// The hand of the bone `bone` of the actor skeleton `skeleton` (a `.chr`,
    /// DataCore path). Errors when the file or the bone cannot be read, or the
    /// bone is on the middle line.
    pub fn of_bone(p4k: &MappedP4k, skeleton: &str, bone: &str) -> Result<Self, CharacterError> {
        let err = |m: String| CharacterError::Loadout(m);
        let bytes = super::p4k_read(p4k, &format!(r"Data\{}", skeleton.trim_start_matches(['/', '\\']).replace('/', r"\")))?;
        let bones = crate::skeleton::parse_skeleton(&bytes).ok_or_else(|| err(format!("{skeleton}: no bone table")))?;
        let found = bones
            .iter()
            .find(|b| b.name.eq_ignore_ascii_case(bone))
            .ok_or_else(|| err(format!("{skeleton}: no bone {bone}")))?;
        Self::of_position(Vec3::from(found.world_position)).ok_or_else(|| err(format!("{skeleton}: hand bone {bone} is on the middle line")))
    }
}

/// An item's grip for one hand.
#[derive(Debug, Clone, PartialEq)]
pub struct Grip {
    /// The item helper the hand holds; empty: the item root.
    pub helper: String,
    /// The grip's offset from that helper.
    pub offset: Mat4,
    /// The grip's `carryStyleID` (recorded only).
    pub carry_style: String,
}

/// The first grip of `record` for `hand`; `None` when the item has none.
pub fn grip(db: &Database, record: &Record, hand: Hand) -> Result<Option<Grip>, CharacterError> {
    let Ok(path) = db.compile_path::<Value>(record.struct_id(), "Components[SEntityComponentCarryableParams].gripData.grips") else {
        return Ok(None);
    };
    let values = db
        .query::<Value>(&path, record)
        .map_err(|e| CharacterError::Loadout(format!("grip data of {}: {e}", record.id)))?;
    Ok(values
        .iter()
        .flat_map(|grips| match grips {
            Value::Array(items) => items.iter().collect::<Vec<_>>(),
            other => vec![other],
        })
        .find(|g| field(g, "handMode").and_then(text).as_deref() == Some(hand.mode()))
        .and_then(|g| {
            let hand_grip = field(g, "handGrip")?;
            let offset = field(hand_grip, "offset");
            let vec = |name: &str| {
                let v = offset.and_then(|o| field(o, name));
                Vec3::new(num(v, "x"), num(v, "y"), num(v, "z"))
            };
            Some(Grip {
                helper: field(hand_grip, "optionalHelper").and_then(text).unwrap_or_default(),
                offset: offset_matrix(vec("Position"), vec("Rotation")),
                carry_style: field(g, "carryStyleID").and_then(text).unwrap_or_default(),
            })
        }))
}

/// The hands (`EHandMode` values, right first) that `record` has a [`grip`]
/// for: the hand ports that can hold it. A grip that cannot be read counts
/// as none, as a hand then refuses the item ([`super::carry_build`]).
pub fn grip_hands(db: &Database, record: &Record) -> Vec<String> {
    [Hand::Right, Hand::Left]
        .into_iter()
        .filter(|h| matches!(grip(db, record, *h), Ok(Some(_))))
        .map(|h| h.mode().to_owned())
        .collect()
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
mod tests {
    use super::*;

    #[test]
    /// Synthetic positions: only the sign of x matters.
    fn the_side_of_the_bone_gives_the_hand() {
        assert_eq!(Hand::of_position(Vec3::new(1.0, 2.0, 3.0)), Some(Hand::Right));
        assert_eq!(Hand::of_position(Vec3::new(-1.0, 2.0, 3.0)), Some(Hand::Left));
        assert_eq!(Hand::of_position(Vec3::new(0.0, 2.0, 3.0)), None);
    }
}
