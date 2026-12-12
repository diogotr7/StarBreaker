//! The player actor's body mapping: which skeleton joint belongs to which
//! body part, for the body sliders of the Blender add-on (WOR-1673).
//!
//! The game has no body shape data (plan WOR-1431, A.3), so the sliders are
//! our own. Their bone groups come from the game's own body-part taxonomy:
//! the player actor ([`super::body::PLAYER_ACTOR`]) names a health template
//! (`Components[BodyHealthComponentParams].bodyHealthParamsRecord`), whose
//! `bodyMapping` lists joints (`BodyJoint`): the joint name, its hit-reaction
//! region and part, and its `BodyPart` record (whose `partHealthStat` names
//! the part: `HealthHead`, `HealthLeftArm`, ...). One mapping serves both
//! sexes (the actor branches only its geometry by sex).
//!
//! - [`load`]: the mapping, joints in record order.
//! - [`BodyMapping::scene_block`]: the `character.body` block of
//!   `scene.json` (`docs/decomposed-export-contract.md`); an error when a
//!   mapped joint is not a bone of the character's rig.

use serde_json::{Value as Json, json};
use starbreaker_datacore::Database;
use starbreaker_datacore::loadout::EntityIndex;
use starbreaker_datacore::query::value::Value;

use super::CharacterError;
use super::body::PLAYER_ACTOR;
use super::face_controls::{field, items};

/// One joint of the mapping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BodyJoint {
    /// The skeleton joint name.
    pub name: String,
    /// The `partHealthStat` of the joint's `BodyPart` (`HealthLeftArm`).
    pub body_part: String,
    /// `hitReactionRegion` (`UpperBody`, `LowerBody`, `Head`).
    pub region: String,
    /// `hitReactionPart` (`Torso`, `Crotch`, `LegLeft`, ...).
    pub part: String,
}

/// The actor's body mapping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BodyMapping {
    /// The `BodyMapping` record's id, for provenance.
    pub record: String,
    pub joints: Vec<BodyJoint>,
}

fn enum_text(v: &Value, name: &str) -> String {
    match field(v, name) {
        Some(Value::Enum(s)) | Some(Value::String(s)) => (*s).to_owned(),
        _ => String::new(),
    }
}

/// The player actor's body mapping, or an error naming the missing link.
pub fn load(db: &Database) -> Result<BodyMapping, CharacterError> {
    let missing = |what: &str| CharacterError::Customization(format!("body mapping: {what}"));
    let index = EntityIndex::new(db);
    let actor = index.find_record(PLAYER_ACTOR).ok_or_else(|| missing("no player actor record"))?;
    let sid = db.struct_id("EntityClassDefinition").ok_or_else(|| missing("no EntityClassDefinition struct"))?;
    let path = db
        .compile_path::<Value>(sid, "Components[BodyHealthComponentParams].bodyHealthParamsRecord")
        .map_err(|e| missing(&format!("path: {e}")))?;
    let template = db.query::<Value>(&path, actor).map_err(|e| missing(&format!("query: {e}")))?;
    let template = template.first().ok_or_else(|| missing("the player actor has no health template"))?;
    let mapping = field(template, "bodyMapping").ok_or_else(|| missing("the health template has no bodyMapping"))?;
    let record = match mapping {
        Value::Object { record_id: Some(id), .. } => id.to_string(),
        _ => return Err(missing("bodyMapping is not a record")),
    };
    let mut joints = Vec::new();
    for joint in items(mapping, "joints") {
        let name = enum_text(joint, "name");
        let body_part = field(joint, "bodyPart").map(|p| enum_text(p, "partHealthStat")).unwrap_or_default();
        if name.is_empty() || body_part.is_empty() {
            return Err(missing(&format!("a joint with no name or body part ({name:?})")));
        }
        joints.push(BodyJoint { name, body_part, region: enum_text(joint, "hitReactionRegion"), part: enum_text(joint, "hitReactionPart") });
    }
    if joints.is_empty() {
        return Err(missing("the mapping has no joints"));
    }
    Ok(BodyMapping { record, joints })
}

impl BodyMapping {
    /// The `character.body` block. Each mapped joint must be one of `bones`
    /// (the rig's bone names, any case); the block names the rig's spelling.
    pub fn scene_block<'b>(&self, bones: impl IntoIterator<Item = &'b str> + Clone) -> Result<Json, CharacterError> {
        let mut joints = Vec::new();
        for joint in &self.joints {
            let bone = bones.clone().into_iter().find(|b| b.eq_ignore_ascii_case(&joint.name)).ok_or_else(|| {
                CharacterError::Customization(format!("body mapping: joint {} is not a bone of the rig", joint.name))
            })?;
            joints.push(json!({"name": bone, "body_part": joint.body_part, "region": joint.region, "part": joint.part}));
        }
        Ok(json!({"mapping_record": self.record, "joints": joints}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mapping() -> BodyMapping {
        let joint = |name: &str, body_part: &str| BodyJoint {
            name: name.into(),
            body_part: body_part.into(),
            region: "RegionA".into(),
            part: "PartA".into(),
        };
        // Synthetic names: no game values.
        BodyMapping { record: "rec".into(), joints: vec![joint("JointA", "StatA"), joint("JointB", "StatB")] }
    }

    #[test]
    fn the_block_names_the_rig_spelling_of_each_joint() {
        let block = mapping().scene_block(["jointa", "JOINTB", "Other"]).unwrap();
        assert_eq!(block["joints"][0]["name"], "jointa");
        assert_eq!(block["joints"][1]["name"], "JOINTB");
        assert_eq!(block["joints"][1]["body_part"], "StatB");
        assert_eq!(block["mapping_record"], "rec");
    }

    #[test]
    fn a_joint_that_is_not_a_bone_is_an_error() {
        let err = mapping().scene_block(["JointA"]).unwrap_err();
        assert!(err.to_string().contains("JointB"), "{err}");
    }

    /// The live mapping: six body parts, and each joint is a bone of both
    /// sexes' actor skeletons. Skipped unless Data.p4k is discoverable.
    #[test]
    fn the_live_mapping_fits_both_actor_skeletons() {
        let Some(p4k) = crate::test_p4k::p4k() else { return };
        let dcb = p4k.read_file(r"Data\Game2.dcb").or_else(|_| p4k.read_file(r"Data\Game.dcb")).unwrap();
        let db = Database::from_bytes(&dcb).unwrap();
        let mapping = load(&db).unwrap();
        let parts: std::collections::BTreeSet<&str> = mapping.joints.iter().map(|j| j.body_part.as_str()).collect();
        eprintln!("body mapping {}: {} joints, parts {parts:?}", mapping.record, mapping.joints.len());
        assert_eq!(parts.len(), 6, "{parts:?}");
        for gender in ["Male", "Female"] {
            let path = super::super::body::actor_skeleton_path(&db, gender).unwrap();
            let chr = p4k.read_file(&format!(r"Data\{}", path.replace('/', r"\"))).unwrap();
            let bones = crate::skeleton::parse_skeleton(&chr).unwrap();
            let names: Vec<&str> = bones.iter().map(|b| b.name.as_str()).collect();
            mapping.scene_block(names.iter().copied()).unwrap_or_else(|e| panic!("{gender} ({path}): {e}"));
        }
    }
}
