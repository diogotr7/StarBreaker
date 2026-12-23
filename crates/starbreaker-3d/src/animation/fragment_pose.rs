//! The pose a Mannequin fragment ends in: `fragment_end_pose` takes a rig, a fragment and a
//! FragTag, and returns the final keys of the animations that fragment plays, by bone hash.
//! A fragment names its animations as the rig's `.chrparams` events do; a name no event declares
//! is the tracks-database entry with that file name, as in the exported clips' `fragments`.
use std::collections::HashMap;

use starbreaker_p4k::MappedP4k;

use super::extraction::{load_tracks_database, loose_caf_clips, read_rig_chrparams};
use super::matching::{clip_name_lookup_keys, clips_for_caf_path};
use super::{AnimationClip, AnimationControllerSource, AnimationDatabase, BonePose, clip_final_pose};
use crate::chrparams::ChrParams;
use crate::error::Error;

/// Bone hash → last keyed transform of the fragment `fragment` with FragTag `frag_tag`.
/// Empty when the rig has no `.chrparams` or the database no such fragment.
pub(crate) fn fragment_end_pose(
    p4k: &MappedP4k,
    skeleton_path: &str,
    controller: &AnimationControllerSource,
    fragment: &str,
    frag_tag: &str,
) -> Result<HashMap<u32, BonePose>, Error> {
    let mut pose = HashMap::new();
    let Some((_, chrparams)) = read_rig_chrparams(p4k, skeleton_path)? else {
        return Ok(pose);
    };
    let plays = super::mannequin::fragment_animations(p4k, controller, fragment, frag_tag)?;
    if plays.is_empty() {
        return Ok(pose);
    }
    let db = load_tracks_database(p4k, &chrparams, false)?;
    for (name, speed) in plays {
        let clips = named_clips(&db, &chrparams, &name, |path| loose_caf_clips(p4k, path, false));
        if clips.is_empty() {
            log::warn!("[anim] fragment {fragment} ({frag_tag}): animation '{name}' has no data");
        }
        for clip in clips {
            pose.extend(end_pose(clip, speed));
        }
    }
    Ok(pose)
}

fn named_clips(
    db: &AnimationDatabase,
    chrparams: &ChrParams,
    name: &str,
    load_loose_caf: impl FnOnce(&str) -> Vec<AnimationClip>,
) -> Vec<AnimationClip> {
    let event = chrparams.animations.iter().find(|(event, _)| event.eq_ignore_ascii_case(name));
    if let Some((_, path)) = event {
        return clips_for_caf_path(db, path, load_loose_caf);
    }
    let wanted = clip_name_lookup_keys(name);
    db.clips
        .iter()
        .find(|clip| clip_name_lookup_keys(&clip.name).iter().any(|key| wanted.contains(key)))
        .cloned()
        .into_iter()
        .collect()
}

/// The clip's end pose; a negative speed plays it backwards, so it ends on its first keys.
fn end_pose(mut clip: AnimationClip, speed: f64) -> HashMap<u32, BonePose> {
    if speed < 0.0 {
        for channel in &mut clip.channels {
            channel.rotations.reverse();
            channel.positions.reverse();
        }
    }
    clip_final_pose(&clip)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::animation::{BoneChannel, Keyframe};

    fn clip(name: &str, x: [f32; 2]) -> AnimationClip {
        AnimationClip {
            name: name.into(),
            fps: 30.0,
            channels: vec![BoneChannel {
                bone_hash: 7,
                rotations: Vec::new(),
                positions: x.map(|x| Keyframe { time: 0.0, value: [x, 0.0, 0.0] }).into(),
                rot_format_flags: 0,
                pos_format_flags: 0,
            }],
            start_rotation: None,
            start_position: None,
        }
    }

    #[test]
    fn a_reversed_animation_ends_on_its_first_keys() {
        assert_eq!(end_pose(clip("a", [1.0, 5.0]), 0.8)[&7].position, Some([5.0, 0.0, 0.0]));
        assert_eq!(end_pose(clip("a", [1.0, 5.0]), -1.0)[&7].position, Some([1.0, 0.0, 0.0]));
    }

    #[test]
    fn a_name_is_an_event_first_and_a_database_file_name_second() {
        let db = AnimationDatabase {
            clips: vec![clip("animations/x/arm_out.caf", [0.0, 1.0]), clip("animations/x/arm.caf", [0.0, 2.0])],
        };
        let chrparams = ChrParams::from_entries([("Arm_Out", "animations/x/arm.caf")]);
        let end = |chrparams: &ChrParams, name| {
            named_clips(&db, chrparams, name, |_| Vec::new())
                .first()
                .and_then(|clip| clip.channels[0].positions.last().map(|key| key.value[0]))
        };
        assert_eq!(end(&chrparams, "arm_out"), Some(2.0));
        assert_eq!(end(&ChrParams::default(), "ARM_OUT"), Some(1.0));
        assert_eq!(end(&ChrParams::default(), "missing"), None);
    }
}
