"""Game pose and animation probe (WOR-2076): a clip on an exported character, rigid items and skins still bound.

Run (game data: never in the repository; not run by unittest):
    STARBREAKER_CLIPS_ROOT=<export root> STARBREAKER_CLIPS_PACKAGE=<package folder name> \
    STARBREAKER_CLIPS_ASSET=<export root>/Data/animations/.../<clip>.clip.json \
    STARBREAKER_CLIPS_OUT=<folder for the PNGs> \
    blender -b --factory-startup --python-exit-code 1 --python tests/character_clips_probe.py

Opens `<root>/Packages/<package>/scene.blend`, registers the add-on and makes
its package root the scene's character (as the other character probes do).
Then, with the add-on's own code (`clips_ops.put_on`, `clips_scene.rest_pose`):
1. Apply pose, the clip's middle frame: Workbench front view `pose.png`.
2. Play animation: the Action's F-curves, the frame range; the middle frame
   of the range is rendered to `play_mid.png`.
3. Rest pose: no clip Action, `rest.png`.
After each step every rigid item (an object parented to an armature bone)
still follows its bone (world matrix = armature, pose bone, bone tail, parent
inverse, own matrix), every mesh with an Armature modifier still names the
armature, and the posed skins differ from the rest. Pose-bone scales (the body
sliders') never change. Prints `RESULT <json>`; exit 1 on a failed check.
"""

import json
import os
import shutil
import sys
from pathlib import Path

import bpy
import numpy as np
from mathutils import Matrix

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON_ROOT))

ROOT = os.environ["STARBREAKER_CLIPS_ROOT"]
PACKAGE = os.environ["STARBREAKER_CLIPS_PACKAGE"]
ASSET = os.environ["STARBREAKER_CLIPS_ASSET"]
OUT = Path(os.environ["STARBREAKER_CLIPS_OUT"])
PLACE_TOL = 1e-4  # metres, float32 matrices
failures: list[str] = []
result: dict = {}


def check(ok: bool, message: str) -> None:
    print(("ok   " if ok else "FAIL ") + message)
    if not ok:
        failures.append(message)


def open_package():
    import starbreaker_addon
    from starbreaker_addon.runtime.constants import PROP_EXPORT_ROOT, PROP_PACKAGE_ROOT

    bpy.ops.wm.open_mainfile(filepath=str(Path(ROOT) / "Packages" / PACKAGE / "scene.blend"))
    starbreaker_addon.register()
    roots = [o for o in bpy.data.objects if o.get(PROP_PACKAGE_ROOT) and o.parent is None]
    assert len(roots) == 1, roots
    root = roots[0]
    root[PROP_EXPORT_ROOT] = ROOT
    from starbreaker_addon.character import armour_scene, state

    armour_scene.apply_outfit(bpy.context, root, None)
    state.get(bpy.context.scene).package_root = root
    return root


def rigid_items(arm):
    return [o for o in bpy.data.objects if o.parent == arm and o.parent_type == "BONE"]


def skinned(arm):
    return [o for o in bpy.data.objects if o.type == "MESH"
            and any(m.type == "ARMATURE" and m.object == arm for m in o.modifiers)]


def vertices(objs) -> dict[str, np.ndarray]:
    dg = bpy.context.evaluated_depsgraph_get()
    out = {}
    for o in objs:
        if o.hide_get() or o.hide_viewport:
            continue
        ev = o.evaluated_get(dg)
        mesh = ev.to_mesh()
        co = np.empty(len(mesh.vertices) * 3, dtype=np.float32)
        mesh.vertices.foreach_get("co", co)
        out[o.name] = co.reshape(-1, 3)
        ev.to_mesh_clear()
    return out


def bound(arm, items, meshes, label: str) -> dict:
    """Each rigid item follows its bone; each skin still uses the armature."""
    worst = 0.0
    loose = []
    for o in items:
        bone = arm.data.bones.get(o.parent_bone)
        if bone is None or o.parent != arm:
            loose.append(o.name)
            continue
        pose = arm.pose.bones[bone.name]
        want = arm.matrix_world @ pose.matrix @ Matrix.Translation((0.0, bone.length, 0.0)) \
            @ o.matrix_parent_inverse @ o.matrix_basis
        worst = max(worst, float(np.max(np.abs(np.array(o.matrix_world) - np.array(want)))))
    unbound = [o.name for o in meshes if not any(m.type == "ARMATURE" and m.object == arm for m in o.modifiers)]
    check(not loose, f"{label}: every rigid item ({len(items)}) is on a bone of the armature {loose}")
    check(worst < PLACE_TOL, f"{label}: every rigid item follows its bone (worst {worst:.2e})")
    check(not unbound, f"{label}: every armour mesh ({len(meshes)}) keeps its Armature modifier {unbound}")
    return {"rigid_items": len(items), "rigid_worst": worst, "skins": len(meshes), "unbound": unbound}


def shot(name: str) -> str:
    from starbreaker_addon.character import picture

    bpy.context.view_layer.update()
    rendered = picture.render(bpy.context.scene, state_root())
    target = OUT / name
    shutil.copyfile(rendered, target)
    return str(target)


def state_root():
    from starbreaker_addon.character import state

    return state.get(bpy.context.scene).package_root


def moved(before: dict, after: dict) -> float:
    return max((float(np.max(np.linalg.norm(after[n] - before[n], axis=1))) for n in before
                if n in after and len(after[n]) == len(before[n]) and len(before[n])), default=0.0)


def main() -> None:
    from starbreaker_addon.character import clips, clips_ops, clips_scene
    from starbreaker_addon.character.picture import armature_of

    OUT.mkdir(parents=True, exist_ok=True)
    root = open_package()
    scene = bpy.context.scene
    arm = armature_of(root)
    check(arm is not None, "the character has an armature")
    asset = clips.load_asset(ASSET)
    items, meshes = rigid_items(arm), skinned(arm)
    scales = {b.name: tuple(b.scale) for b in arm.pose.bones}
    rest_vertices = vertices(meshes)
    result["clip"] = {"name": asset.name, "frames": asset.frames, "fps": asset.fps, "bones": len(asset.bones)}
    result["bound_before"] = bound(arm, items, meshes, "before")

    frame = asset.frames // 2
    result["pose_message"] = clips_ops.put_on(scene, ASSET, clips_ops.POSE, frame)
    posed = json.loads(arm.get(clips_scene.PROP_BONES) or "[]")
    result["bones_posed"] = len(posed)
    check(len(posed) > 0, f"Apply pose set {len(posed)} bones")
    check(arm.animation_data is None or arm.animation_data.action is None, "Apply pose makes no action")
    bpy.context.view_layer.update()
    result["pose_skin_move_m"] = moved(rest_vertices, vertices(meshes))
    check(result["pose_skin_move_m"] > 1e-3, f"the skins follow the pose ({result['pose_skin_move_m']:.3f} m)")
    result["bound_pose"] = bound(arm, items, meshes, "pose")
    result["pose_png"] = shot("pose.png")

    result["play_message"] = clips_ops.put_on(scene, ASSET, clips_ops.PLAY, 0)
    action = arm.animation_data.action
    curves = sum(len(bag.fcurves) for layer in action.layers for strip in layer.strips for bag in strip.channelbags)
    result["action"] = {"name": action.name, "fcurves": curves}
    result["frame_range"] = [scene.frame_start, scene.frame_end]
    check(action.name == asset.name and curves > 0, f"the action {action.name} has {curves} F-curves")
    scene.frame_set((scene.frame_start + scene.frame_end) // 2)
    result["bound_play"] = bound(arm, items, meshes, "play, middle frame")
    result["play_mid_png"] = shot("play_mid.png")

    result["rest_reset"] = clips_scene.rest_pose(arm)
    check(arm.animation_data.action is None, "Rest pose removes the clip action")
    bpy.context.view_layer.update()
    result["rest_skin_move_m"] = moved(rest_vertices, vertices(meshes))
    check(result["rest_skin_move_m"] < PLACE_TOL, f"Rest pose gives the rest back ({result['rest_skin_move_m']:.2e} m)")
    result["bound_rest"] = bound(arm, items, meshes, "rest")
    check(scales == {b.name: tuple(b.scale) for b in arm.pose.bones}, "no pose-bone scale changed")
    result["rest_png"] = shot("rest.png")


main()
result["failures"] = failures
print("RESULT " + json.dumps(result, default=str))
if failures:
    sys.exit(1)
