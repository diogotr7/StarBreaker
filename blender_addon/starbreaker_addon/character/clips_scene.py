"""A game pose or animation on the character's armature (WOR-2076).

`clips.py` has the data and the math; this module writes the result on the
armature (`picture.armature_of`). `apply_pose(armature, asset, t)` sets the
pose bones of the clip to its values at `t` seconds, with no action.
`play(scene, armature, asset)` builds the Action of the whole clip (named
after the clip; only this armature's own last clip Action is reused, never a
user Action or another armature's Action of the same name: `_clip_action`),
assigns it to the armature and sets the scene's frame range to the clip (the
rest pose leaves the range as it is): the clip
time `t` is the frame `scene.frame_start + t * scene fps`. `rest_pose`
removes the clip's Action and resets the rotation and location of the bones a
clip set. Pose-bone SCALE is never touched: the body sliders
(`body_shape_scene.py`) own it, and a clip keys rotation and location only.
The armature object records the bones a clip set (`PROP_BONES`) and the
clip's Action (`PROP_ACTION`), so a later clip or the rest pose resets them.
"""

from __future__ import annotations

import json

import bpy

from . import clips

PROP_BONES = "starbreaker_clip_bones"
PROP_ACTION = "starbreaker_clip_action"
PROP_OWNED = "starbreaker_clip_owned"  # on an Action this module made
_ROTATION, _LOCATION = "rotation_quaternion", "location"
_LINEAR = 1  # `Keyframe.interpolation` enum index of 'LINEAR' (CONSTANT, LINEAR, BEZIER, ...)


class ClipSceneError(RuntimeError):
    """The clip cannot be put on the character (a plain message)."""


def rests(armature: bpy.types.Object) -> dict[str, clips.Rest]:
    """Each bone's rest local rotation and translation (`clips.rest_local`)."""
    out: dict[str, clips.Rest] = {}
    for bone in armature.data.bones:
        parent = [list(row) for row in bone.parent.matrix_local] if bone.parent else None
        out[bone.name] = clips.rest_local([list(row) for row in bone.matrix_local], parent)
    return out


def _set_bones(armature: bpy.types.Object) -> list[str]:
    try:
        return list(json.loads(armature.get(PROP_BONES) or "[]"))
    except ValueError:
        return []


def _record(armature: bpy.types.Object, names: list[str]) -> None:
    armature[PROP_BONES] = json.dumps(sorted(set(_set_bones(armature)) | set(names)))


def _check(asset: clips.ClipAsset) -> None:
    if asset.additive:
        raise ClipSceneError(f"{asset.name} is an additive clip: it needs a base pose.")


def _channels(armature: bpy.types.Object, asset: clips.ClipAsset):
    """(pose bone, rest, tracks) of each clip bone the armature has; and the names it has not."""
    rest = rests(armature)
    found, missing = [], []
    for tracks in asset.bones:
        pose = armature.pose.bones.get(tracks.bone)
        if pose is None:
            missing.append(tracks.bone)
            continue
        found.append((pose, rest[tracks.bone], tracks))
    if not found:
        raise ClipSceneError(f"No bone of {asset.name} is on the character's armature.")
    return found, missing


def _drop_action(armature: bpy.types.Object) -> None:
    anim = armature.animation_data
    name = armature.get(PROP_ACTION)
    if anim is not None and anim.action is not None and name and anim.action.name == name:
        anim.action = None
    if PROP_ACTION in armature:
        del armature[PROP_ACTION]


def rest_pose(armature: bpy.types.Object) -> int:
    """Remove the clip's Action and reset the bones a clip set (never scale); returns the bones reset."""
    _drop_action(armature)
    names = _set_bones(armature)
    reset = 0
    for name in names:
        pose = armature.pose.bones.get(name)
        if pose is None:
            continue
        pose.rotation_quaternion = (1.0, 0.0, 0.0, 0.0)
        pose.location = (0.0, 0.0, 0.0)
        reset += 1
    if PROP_BONES in armature:
        del armature[PROP_BONES]
    return reset


def apply_pose(armature: bpy.types.Object, asset: clips.ClipAsset, t: float) -> tuple[int, list[str]]:
    """Set the pose of the clip at `t` seconds; returns (bones posed, clip bones not on the armature)."""
    _check(asset)
    found, missing = _channels(armature, asset)
    rest_pose(armature)
    for pose, rest, tracks in found:
        pose.rotation_mode = "QUATERNION"
        if tracks.rotation is not None:
            pose.rotation_quaternion = clips.pose_rotation(rest, clips.sample_rotation(tracks.rotation, t))
        if tracks.translation is not None:
            pose.location = clips.pose_location(rest, clips.sample_translation(tracks.translation, t))
    _record(armature, [pose.name for pose, _, _ in found])
    return len(found), missing


def scene_fps(scene: bpy.types.Scene) -> float:
    return scene.render.fps / scene.render.fps_base


def _clip_action(armature: bpy.types.Object, name: str) -> bpy.types.Action:
    """An empty Action for the clip `name`: this armature's own clip Action, emptied, or a new one.

    Reused only when the armature uses it now, recorded it (`PROP_ACTION`),
    this module made it (`PROP_OWNED`) and nothing else uses it: never a
    user Action or another armature's clip Action of the same name.
    """
    anim = armature.animation_data
    action = anim.action if anim is not None else None
    if (
        action is not None
        and action.library is None
        and action.get(PROP_OWNED)
        and armature.get(PROP_ACTION) == action.name
        and action.users <= 1
    ):
        for layer in action.layers:
            for strip in layer.strips:
                for bag in strip.channelbags:
                    bag.fcurves.clear()
        action.name = name
        return action
    action = bpy.data.actions.new(name)
    action[PROP_OWNED] = True
    return action


def _fill(fcurve, frames: list[float], values: list[float]) -> None:
    fcurve.keyframe_points.add(len(frames))
    co = [0.0] * (2 * len(frames))
    co[0::2], co[1::2] = frames, values
    fcurve.keyframe_points.foreach_set("co", co)
    fcurve.keyframe_points.foreach_set("interpolation", [_LINEAR] * len(frames))
    fcurve.update()


def play(scene: bpy.types.Scene, armature: bpy.types.Object, asset: clips.ClipAsset) -> tuple[int, int, list[str]]:
    """Build and assign the clip's Action, set the frame range; returns (bones, F-curves, missing bones)."""
    _check(asset)
    found, missing = _channels(armature, asset)
    action = _clip_action(armature, asset.name)  # before rest_pose: it drops the recorded Action
    rest_pose(armature)
    fps = scene_fps(scene)
    start = scene.frame_start
    anim = armature.animation_data or armature.animation_data_create()
    anim.action = action
    curves = 0
    for pose, rest, tracks in found:
        pose.rotation_mode = "QUATERNION"
        base = f'pose.bones["{bpy.utils.escape_identifier(pose.name)}"].'
        for path, track, convert in (
            (_ROTATION, tracks.rotation, lambda v: clips.pose_rotation(rest, clips.q_normalize(v))),
            (_LOCATION, tracks.translation, lambda v: clips.pose_location(rest, v)),
        ):
            if track is None:
                continue
            values = [convert(v) for v in track.values]
            if path == _ROTATION:
                values = clips.continuous(values)
            frames = [start + t * fps for t in track.times]
            for index in range(len(values[0])):
                fcurve = action.fcurve_ensure_for_datablock(armature, base + path, index=index, group_name=pose.name)
                _fill(fcurve, frames, [v[index] for v in values])
                curves += 1
    armature[PROP_ACTION] = action.name
    _record(armature, [pose.name for pose, _, _ in found])
    scene.frame_end = start + round(asset.duration * fps)
    scene.frame_set(start)
    return len(found), curves, missing
