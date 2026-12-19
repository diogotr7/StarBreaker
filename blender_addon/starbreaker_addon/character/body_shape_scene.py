"""The body sliders on the character in the scene (WOR-1673).

`body_shape.py` has the rule; this module puts its result on the armature.
`apply(root)` gives every bone `ALIGNED` scale inheritance (no shear under a
non-uniform parent), writes each bone's pose scale from the slider values on
the package root (`Object.starbreaker_body_shape`, `body_shape_ops.py`) and
then cancels the scale on each rigid item (`cancel_rigid`).

Rigid items: an object parented to a bone of the character's armature (a
helmet, backpack, weapon, piercing; the `.blend` writer and
`gear_scene.place` parent them so, skinned pieces use the Armature modifier
instead). A bone child takes the bone's scale; its parent inverse becomes
"back from the tail to the head" (as written) times the inverse of the
bone's scale (`unscale`), so the item keeps its size and its offset from
the bone's head. Pose scales survive the game's animations: a clip keys
rotation and location only.

The armature data is made local first if it is linked (a save would drop
the edit otherwise; blender_addon/AGENTS.md, WOR-1367).
"""

from __future__ import annotations

import json

import bpy
from mathutils import Matrix

from . import body_shape as bs
from .face_shape_scene import scene_path
from .picture import armature_of

OBJECT_PROP = "starbreaker_body_shape"

_blocks: dict[str, tuple[float, dict | None]] = {}
_rigs: dict[tuple, bs.BodyRig] = {}


class BodyShapeSceneError(RuntimeError):
    """The body sliders cannot be put on the character (a plain message)."""


def body_block(root: bpy.types.Object | None) -> dict | None:
    """The `character.body` block of the package of `root` (read once per file change), or None."""
    path = scene_path(root)
    try:
        mtime = path.stat().st_mtime if path else None
    except OSError:
        mtime = None
    if mtime is None:
        return None
    cached = _blocks.get(str(path))
    if cached is None or cached[0] != mtime:
        scene = json.loads(path.read_text(encoding="utf-8"))
        block = ((scene.get("root_entity") or {}).get("character") or {}).get("body")
        cached = (mtime, block)
        _blocks[str(path)] = cached
    return cached[1]


def skeleton(armature: bpy.types.Object) -> bs.Skeleton:
    parents: dict[str, str | None] = {}
    heads: dict[str, tuple] = {}
    for bone in armature.data.bones:  # parents first
        parents[bone.name] = bone.parent.name if bone.parent else None
        head = bone.head_local if bone.parent is None else bone.parent.matrix_local.inverted() @ bone.head_local
        heads[bone.name] = tuple(head)
    return bs.Skeleton(parents, heads)


def body_rig(root: bpy.types.Object | None) -> bs.BodyRig | None:
    """The slider groups of the character of `root`, or None (no body block: an older package)."""
    block = body_block(root)
    armature = armature_of(root)
    if not block or armature is None:
        return None
    key = (armature.data.name_full, len(armature.data.bones), json.dumps(block, sort_keys=True))
    rig = _rigs.get(key)
    if rig is None:
        try:
            rig = bs.BodyRig(bs.joints_of(block), skeleton(armature))
        except bs.BodyShapeError as exc:
            raise BodyShapeSceneError(str(exc)) from exc
        _rigs[key] = rig
    return rig


def values(root: bpy.types.Object) -> dict[str, float]:
    state = getattr(root, OBJECT_PROP, None)
    return {s.key: float(getattr(state, s.key, 1.0)) for s in bs.SLIDERS} if state is not None else {}


def unscale(armature: bpy.types.Object, bone_name: str) -> Matrix:
    """The inverse of a bone's pose scale on its own axes (its pose scales, ancestors included: ALIGNED)."""
    bone = armature.pose.bones.get(bone_name)
    sx = sy = sz = 1.0
    while bone is not None:
        sx, sy, sz = sx * bone.scale[0], sy * bone.scale[1], sz * bone.scale[2]
        bone = bone.parent
    return Matrix.Diagonal((1.0 / sx, 1.0 / sy, 1.0 / sz, 1.0))


def rigid_items(armature: bpy.types.Object) -> list[bpy.types.Object]:
    return [o for o in armature.children if o.parent_type == "BONE" and o.parent_bone in armature.data.bones]


def cancel_rigid(armature: bpy.types.Object) -> int:
    """Each rigid item keeps its size (see the module doc); returns the items set."""
    items = rigid_items(armature)
    for obj in items:
        bone = armature.data.bones[obj.parent_bone]
        obj.matrix_parent_inverse = Matrix.Translation((0.0, -bone.length, 0.0)) @ unscale(armature, bone.name)
    return len(items)


def apply(root: bpy.types.Object) -> int:
    """Put the slider values of `root` on its armature; returns the bones whose scale changed."""
    rig = body_rig(root)
    armature = armature_of(root)
    if rig is None or armature is None:
        return 0
    if armature.data.library is not None:
        armature.data = armature.data.copy()
    for bone in armature.data.bones:
        if bone.inherit_scale != "ALIGNED":
            bone.inherit_scale = "ALIGNED"
    changed = 0
    for name, scale in bs.pose_scales(rig, values(root)).items():
        pose = armature.pose.bones.get(name)
        if pose is not None and any(abs(a - b) > 1e-7 for a, b in zip(pose.scale, scale)):
            pose.scale = scale
            changed += 1
    cancel_rigid(armature)
    return changed
