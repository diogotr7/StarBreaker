"""Body sliders probe (WOR-1673): each slider changes only its group, rigid items keep their size.

Run: blender -b --factory-startup --python-exit-code 1 --python <this> -- \
    <package scene.blend> [<package scene.blend> ...]

Each package is a character exported with `character.body`, best with armour,
a backpack and an item in a hand (rigid items). For each package and slider,
at its minimum and maximum (the others at 1):
- each bone's posed scale (on its own axes) is the rule's (`body_shape.effective`),
  with no shear; a bone outside the slider's group keeps its rotation and scale,
  and, for a slider that moves no joint (`animation_safe`), its place too;
- for such a slider, a vertex of a skinned mesh weighted only to bones that
  keep their place does not move;
- each rigid item (`body_shape_scene.rigid_items`) keeps its size and turn.
Then, all sliders set: a posed elbow and wrist give no shear and the item in
the hand keeps its size; the face shape (WOR-1672) applied to the rig before
or after the sliders gives the same pose; a save and reopen keeps the values
and the pose. Game data: never in the repository. Prints `RESULT <json>`;
exit 1 on a failed check.
"""

import json
import math
import sys
import tempfile
from pathlib import Path

import bpy
import numpy as np
from mathutils import Euler

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON_ROOT))

argv = sys.argv[sys.argv.index("--") + 1:]
SCALE_TOL = 1e-4  # relative, float32 pose matrices
PLACE_TOL = 1e-5  # metres
registered = False
failures: list[str] = []
result: dict = {}


def check(ok: bool, message: str) -> None:
    print(("ok   " if ok else "FAIL ") + message)
    if not ok:
        failures.append(message)


def open_package(path: str, export_root: str | None = None):
    global registered
    import starbreaker_addon
    from starbreaker_addon.runtime.constants import PROP_PACKAGE_ROOT

    if registered:
        starbreaker_addon.unregister()
    bpy.ops.wm.open_mainfile(filepath=path)
    starbreaker_addon.register()
    registered = True
    roots = [o for o in bpy.data.objects if o.get(PROP_PACKAGE_ROOT) and o.parent is None]
    assert len(roots) == 1, roots
    root = roots[0]
    root["starbreaker_export_root"] = export_root or str(Path(path).parents[2])
    from starbreaker_addon.character import armour_scene, state

    armour_scene.apply_outfit(bpy.context, root, None)
    state.get(bpy.context.scene).package_root = root
    return root


def set_values(root, values: dict) -> None:
    from starbreaker_addon.character import body_shape as bs
    from starbreaker_addon.character.body_shape_scene import OBJECT_PROP

    group = getattr(root, OBJECT_PROP)
    for slider in bs.SLIDERS:
        setattr(group, slider.key, float(values.get(slider.key, 1.0)))  # the update applies
    bpy.context.view_layer.update()


def pose(arm) -> dict[str, np.ndarray]:
    return {b.name: np.array(b.matrix) for b in arm.pose.bones}


def world(objs) -> dict[str, np.ndarray]:
    return {o.name: np.array(o.matrix_world) for o in objs}


def cols(m: np.ndarray) -> np.ndarray:
    return np.linalg.norm(m[:3, :3], axis=0)


def shear(m: np.ndarray) -> float:
    c = m[:3, :3] / np.linalg.norm(m[:3, :3], axis=0)
    return float(max(abs(c[:, i] @ c[:, j]) for i in range(3) for j in range(i + 1, 3)))


def skinned(arm):
    return [o for o in bpy.data.objects if o.type == "MESH"
            and any(m.type == "ARMATURE" and m.object == arm for m in o.modifiers)]


def evaluated(objs) -> dict[str, np.ndarray]:
    dg = bpy.context.evaluated_depsgraph_get()
    out = {}
    for o in objs:
        ev = o.evaluated_get(dg)
        mesh = ev.to_mesh()
        co = np.empty(len(mesh.vertices) * 3, dtype=np.float32)
        mesh.vertices.foreach_get("co", co)
        out[o.name] = co.reshape(-1, 3).astype(np.float64)
        ev.to_mesh_clear()
    return out


def weighted_only_to(obj, keep: set[str]) -> np.ndarray:
    names = {g.index: g.name for g in obj.vertex_groups}
    ok = np.ones(len(obj.data.vertices), dtype=bool)
    for v in obj.data.vertices:
        groups = [g for g in v.groups if g.weight > 1e-6]
        ok[v.index] = bool(groups) and all(names.get(g.group) in keep for g in groups)
    return ok


def probe_package(path: str) -> dict:
    from starbreaker_addon.character import body_shape as bs
    from starbreaker_addon.character import body_shape_scene as scene
    from starbreaker_addon.character.picture import armature_of

    root = open_package(path)
    label = Path(path).parent.name
    report: dict = {}
    rig = scene.body_rig(root)
    check(rig is not None, f"{label}: the package has a body mapping")
    arm = armature_of(root)
    report["groups"] = rig.groups
    report["axes"] = {n: "XYZ"[a] for n, a in rig.axes.items()}
    report["animation_safe"] = {s.key: bs.animation_safe(rig, s.key) for s in bs.SLIDERS}
    items = scene.rigid_items(arm)
    report["rigid_items"] = sorted(f"{o.name} on {o.parent_bone}" for o in items)
    check(len(items) > 0, f"{label}: rigid items on bones: {report['rigid_items']}")
    meshes = skinned(arm)
    set_values(root, {})
    base_pose, base_items, base_mesh = pose(arm), world(items), evaluated(meshes)
    sizes: dict = {}
    for slider in bs.SLIDERS:
        for value in (slider.minimum, slider.maximum):
            set_values(root, {slider.key: value})
            got, items_now = pose(arm), world(items)
            wanted, _ = rig.effective({slider.key: value})
            group = set(rig.groups[slider.key])
            bad_scale = max(float(np.max(np.abs(cols(got[n]) / np.array(wanted[n]) - 1))) for n in got)
            check(bad_scale < SCALE_TOL, f"{label} {slider.key}={value}: bone scales are the rule's (worst {bad_scale:.2e})")
            worst_shear = max(shear(m) for m in got.values())
            check(worst_shear < 1e-4, f"{label} {slider.key}={value}: no shear ({worst_shear:.2e})")
            changed = {n for n in got if np.max(np.abs(np.array(wanted[n]) - 1)) > 1e-9}
            outside = [n for n in got if n not in changed]
            turn = max((float(np.max(np.abs(got[n][:3, :3] - base_pose[n][:3, :3]))) for n in outside), default=0.0)
            check(turn < 1e-5, f"{label} {slider.key}={value}: {len(outside)} bones outside the group keep turn and scale ({turn:.2e})")
            check(changed >= group, f"{label} {slider.key}={value}: the group changes")
            if bs.animation_safe(rig, slider.key):
                move = max((float(np.linalg.norm(got[n][:3, 3] - base_pose[n][:3, 3])) for n in outside), default=0.0)
                check(move < PLACE_TOL, f"{label} {slider.key}={value}: bones outside the group keep their place ({move * 1e3:.4f} mm)")
                if slider.kind != "uniform":
                    keep = set(outside)
                    now = evaluated(meshes)
                    for o in meshes:
                        mask = weighted_only_to(o, keep)
                        if len(now[o.name]) != len(mask) or len(base_mesh[o.name]) != len(mask):
                            continue  # hidden (covered) or zone-cut: the modifier stack changes its vertices
                        if mask.any():
                            d = float(np.linalg.norm(now[o.name][mask] - base_mesh[o.name][mask], axis=1).max())
                            check(d < PLACE_TOL, f"{label} {slider.key}={value}: {o.name}: {int(mask.sum())} vertices outside the group stay ({d * 1e3:.4f} mm)")
            for o in items:
                ratio = cols(items_now[o.name]) / cols(base_items[o.name])
                turn = float(np.max(np.abs(items_now[o.name][:3, :3] / cols(items_now[o.name]) - base_items[o.name][:3, :3] / cols(base_items[o.name]))))
                sizes[f"{slider.key}={value} {o.name}"] = float(np.max(np.abs(ratio - 1)))
                check(np.max(np.abs(ratio - 1)) < SCALE_TOL and turn < 1e-4,
                      f"{label} {slider.key}={value}: {o.name} keeps its size ({np.max(np.abs(ratio - 1)):.2e}) and turn")
    report["worst_item_size_change"] = max(sizes.values()) if sizes else None

    # All sliders, and a pose: no shear, the hand item keeps its size.
    every = {s.key: (s.maximum if i % 2 else s.minimum) for i, s in enumerate(bs.SLIDERS)}
    set_values(root, every)
    rest_items = world(items)
    for name in [n for g in ("arms", "legs") for n in rig.groups[g]] + [p for o in items for p in [o.parent_bone]]:
        b = arm.pose.bones[name]
        b.rotation_mode = "XYZ"
        b.rotation_euler = Euler((0.4, 0.3, math.radians(60)))
    bpy.context.view_layer.update()
    posed = pose(arm)
    worst_shear = max(shear(m) for m in posed.values())
    check(worst_shear < 1e-4, f"{label} all sliders, posed limbs: no shear ({worst_shear:.2e})")
    posed_items = world(items)
    for o in items:
        ratio = cols(posed_items[o.name]) / cols(rest_items[o.name])
        check(np.max(np.abs(ratio - 1)) < SCALE_TOL, f"{label} all sliders, posed: {o.name} keeps its size ({np.max(np.abs(ratio - 1)):.2e})")
    report["posed_shear"] = worst_shear
    for b in arm.pose.bones:
        b.rotation_euler = Euler((0, 0, 0))
    bpy.context.view_layer.update()

    report["face_and_body"] = face_and_body(path, every, label)
    report["save"] = save_and_reopen(path, every, label)
    return report


def face_and_body(path: str, every: dict, label: str) -> dict:
    """The face shape on the rig and the body sliders, in both orders, give the same pose."""
    from starbreaker_addon.character import face_shape as fs
    from starbreaker_addon.character import face_shape_scene as fscene
    from starbreaker_addon.character.picture import armature_of

    def run(sliders_first: bool):
        root = open_package(path)
        shape = fscene.face_shape(root)
        if shape is None:
            return None
        random = fs.random_weights(np.random.default_rng(11), shape.selectable, shape.regions, symmetric=True)
        if sliders_first:
            set_values(root, every)
        fscene.show(root, random)
        fscene.apply_to_rig(bpy.context, root)
        if not sliders_first:
            set_values(root, every)
        bpy.context.view_layer.update()
        arm = armature_of(root)
        heads = {b.name: np.array(b.head_local) for b in arm.data.bones}
        return pose(arm), heads, {b.name: b.inherit_scale for b in arm.data.bones}

    a, b = run(True), run(False)
    if a is None or b is None:
        check(False, f"{label}: the package has face shape data")
        return {}
    diff = max(float(np.max(np.abs(a[0][n] - b[0][n]))) for n in a[0])
    rest = max(float(np.linalg.norm(a[1][n] - b[1][n])) for n in a[1])
    check(diff < 1e-5, f"{label}: face on the rig before or after the body sliders: same pose ({diff:.2e})")
    check(rest < 1e-6, f"{label}: same rest positions ({rest:.2e})")
    check(set(a[2].values()) == {"ALIGNED"} == set(b[2].values()), f"{label}: every bone keeps ALIGNED scale inheritance")
    return {"pose_difference": diff, "rest_difference_m": rest}


def save_and_reopen(path: str, every: dict, label: str) -> dict:
    from starbreaker_addon.character import body_shape_scene as scene
    from starbreaker_addon.character.picture import armature_of

    root = open_package(path)
    set_values(root, every)
    before = pose(armature_of(root))
    with tempfile.TemporaryDirectory(dir=Path(path).parent) as tmp:
        saved = str(Path(tmp) / "saved.blend")
        bpy.ops.wm.save_as_mainfile(filepath=saved, copy=True, relative_remap=True)
        root = open_package(saved, export_root=str(Path(path).parents[2]))
        got = scene.values(root)
        after = pose(armature_of(root))
    check(all(abs(got[k] - v) < 1e-6 for k, v in every.items()), f"{label}: a saved file keeps the slider values")
    diff = max(float(np.max(np.abs(before[n] - after[n]))) for n in before)
    check(diff < 1e-5, f"{label}: a saved file keeps the body pose ({diff:.2e})")
    return {"pose_difference": diff}


for package in argv:
    result[Path(package).parent.name] = probe_package(package)
result["failures"] = failures
print("RESULT " + json.dumps(result, default=str))
if failures:
    sys.exit(1)
