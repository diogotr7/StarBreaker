"""Face shape probe (WOR-1672): the live face shape equals the baked export.

Run: blender -b --factory-startup --python-exit-code 1 --python <this> -- \
    <package A scene.blend> <package B scene.blend> <output folder>

A and B are two characters of the same sex exported with `character.face_shape`.
For each package: the face shape at the file's weights gives the baked
positions (head, eyes, teeth, each fitted part) within 0.1 mm and the baked
custom normals within NORMAL_LIMIT_DEGREES; a random face and back again
gives them again (shape keys too); "Apply face shape to rig" for a random face
and back gives the baked rest bones. Cross check: B with A's weights gives A's
baked head, eyes, teeth, shared fitted parts and rest bones (one export of the
face; the other made live). Times the live update and the settle step. Game
data: never in the repository. Prints `RESULT <json>`; exit 1 on a failed check.
"""

import json
import sys
import time
from pathlib import Path

import bpy
import numpy as np

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON_ROOT))

argv = sys.argv[sys.argv.index("--") + 1:]
blend_a, blend_b, out_dir = argv[0], argv[1], Path(argv[2])
out_dir.mkdir(parents=True, exist_ok=True)
LIMIT_M = 1e-4  # 0.1 mm (the step's test)
NORMAL_LIMIT_DEGREES = 1.0
registered = False
failures: list[str] = []
result: dict = {}


def check(ok: bool, message: str) -> None:
    print(("ok   " if ok else "FAIL ") + message)
    if not ok:
        failures.append(message)


def open_package(path: str):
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
    root["starbreaker_export_root"] = str(Path(path).parents[2])
    from starbreaker_addon.character import armour_scene

    armour_scene.apply_outfit(bpy.context, root, None)  # hides the covered items, as after an import
    return root


def positions(obj) -> np.ndarray:
    out = np.empty(len(obj.data.vertices) * 3, dtype=np.float32)
    obj.data.vertices.foreach_get("co", out)
    return out.reshape(-1, 3).astype(np.float64)


def corner_normals(obj) -> np.ndarray:
    out = np.empty(len(obj.data.corner_normals) * 3, dtype=np.float32)
    obj.data.corner_normals.foreach_get("vector", out)
    return out.reshape(-1, 3).astype(np.float64)


def keys(obj) -> np.ndarray | None:
    k = obj.data.shape_keys
    if k is None:
        return None
    blocks = []
    for block in k.key_blocks:
        out = np.empty(len(block.data) * 3, dtype=np.float32)
        block.data.foreach_get("co", out)
        blocks.append(out)
    return np.stack(blocks).reshape(len(blocks), -1, 3).astype(np.float64)


def bones(root) -> dict[str, np.ndarray]:
    from starbreaker_addon.character.picture import armature_of

    arm = armature_of(root)
    return {b.name: np.array(arm.matrix_world @ b.head_local) for b in arm.data.bones}


def snapshot(root, shape) -> dict:
    from starbreaker_addon.character import face_shape_scene as scene

    snap = {}
    for mesh in shape.meshes:
        for obj in scene.mesh_objects(root, mesh):
            entity = "(head)" if mesh is shape.meshes[0] else mesh.entity  # the head is named by its package
            snap[obj.name] = {"entity": entity, "positions": positions(obj),
                              "normals": corner_normals(obj) if mesh.kind == "shaped" else None, "keys": keys(obj)}
    return {"meshes": snap, "bones": bones(root)}


def worst(a: np.ndarray, b: np.ndarray) -> float:
    return float(np.linalg.norm(a - b, axis=-1).max()) if a.size else 0.0


def angle(a: np.ndarray, b: np.ndarray) -> float:
    cos = np.clip(np.sum(a * b, axis=1) / (np.linalg.norm(a, axis=1) * np.linalg.norm(b, axis=1)), -1, 1)
    return float(np.degrees(np.arccos(cos)).max()) if a.size else 0.0


def compare(label: str, root, shape, want: dict, by_entity: bool = False, with_keys: bool = True) -> dict:
    got = snapshot(root, shape)
    report = {}
    if by_entity:
        wanted = {v["entity"]: v for v in want["meshes"].values()}
        pairs = [(v["entity"], v, wanted.get(v["entity"])) for v in got["meshes"].values()]
    else:
        pairs = [(name, v, want["meshes"].get(name)) for name, v in got["meshes"].items()]
    for name, g, w in pairs:
        if w is None or len(w["positions"]) != len(g["positions"]):
            continue
        e = worst(g["positions"], w["positions"])
        report[name] = round(e * 1e3, 5)
        check(e < LIMIT_M, f"{label}: {name} positions {e * 1e3:.5f} mm")
        if g["normals"] is not None and w["normals"] is not None:
            a = angle(g["normals"], w["normals"])
            report[name + " normals"] = round(a, 4)
            check(a < NORMAL_LIMIT_DEGREES, f"{label}: {name} normals {a:.4f} degrees")
        if with_keys and g["keys"] is not None and w["keys"] is not None:
            e = worst(g["keys"], w["keys"])
            report[name + " keys"] = round(e * 1e3, 5)
            check(e < LIMIT_M, f"{label}: {name} {len(g['keys'])} shape keys {e * 1e3:.5f} mm")
    common = [n for n in got["bones"] if n in want["bones"]]
    e = max((float(np.linalg.norm(got["bones"][n] - want["bones"][n])) for n in common), default=0.0)
    report["bones"] = round(e * 1e3, 5)
    check(e < LIMIT_M, f"{label}: {len(common)} rest bones {e * 1e3:.5f} mm")
    check(len(report) > 2, f"{label}: compared {len(report)} items")
    return report


def timed(fn, repeat: int = 3) -> float:
    best = float("inf")
    for _ in range(repeat):
        start = time.perf_counter()
        fn()
        best = min(best, time.perf_counter() - start)
    return round(best * 1e3, 1)


def run_package(path: str) -> tuple[dict, list]:
    from starbreaker_addon.character import face_shape as fs
    from starbreaker_addon.character import face_shape_scene as scene

    root = open_package(path)
    shape = scene.face_shape(root)
    check(shape is not None, f"{Path(path).parent.name}: face shape data")
    baked = snapshot(root, shape)
    file_weights = shape.file_weights()
    label = Path(path).parent.name
    scene.show(root, file_weights, live=False)
    report = {"file": compare(f"{label} file weights", root, shape, baked)}

    rng = np.random.default_rng(7)
    random = fs.random_weights(rng, shape.selectable, shape.regions, symmetric=True)
    report["live_ms"] = timed(lambda: scene.show(root, random))
    report["settle_ms"] = timed(lambda: scene.settle(root), repeat=1)
    moved = snapshot(root, shape)
    head = baked["meshes"][next(iter(baked["meshes"]))]
    report["random_head_move_mm"] = round(worst(moved["meshes"][next(iter(moved["meshes"]))]["positions"], head["positions"]) * 1e3, 3)
    check(report["random_head_move_mm"] > 1.0, f"{label}: a random face moves the head ({report['random_head_move_mm']} mm)")
    report["rig_bones_moved"] = scene.apply_to_rig(bpy.context, root)
    rig_moved = max(float(np.linalg.norm(v - baked["bones"][n])) for n, v in bones(root).items())
    check(rig_moved > 1e-3, f"{label}: apply to rig moves {report['rig_bones_moved']} bones (up to {rig_moved * 1e3:.2f} mm)")

    scene.show(root, file_weights)
    scene.settle(root)
    scene.apply_to_rig(bpy.context, root)
    report["back"] = compare(f"{label} random face and back", root, shape, baked)
    return report, file_weights


def main() -> None:
    from starbreaker_addon.character import face_shape_scene as scene

    result["a"], weights_a = run_package(blend_a)
    root = open_package(blend_a)
    shape = scene.face_shape(root)
    baked_a = snapshot(root, shape)
    result["b"], _ = run_package(blend_b)

    root = open_package(blend_b)
    shape = scene.face_shape(root)
    scene.show(root, weights_a, live=False)
    scene.settle(root)
    scene.apply_to_rig(bpy.context, root)
    result["b_with_a_weights"] = compare("B with A's weights", root, shape, baked_a, by_entity=True)

    # A save keeps the edited meshes (made local) and the weights.
    saved = out_dir / "face_shape_saved.blend"
    bpy.ops.wm.save_as_mainfile(filepath=str(saved), relative_remap=True, copy=True)
    head_mesh = shape.meshes[0]
    want = positions(scene.mesh_objects(root, head_mesh)[0])
    bpy.ops.wm.open_mainfile(filepath=str(saved))
    from starbreaker_addon.runtime.constants import PROP_PACKAGE_ROOT

    root = next(o for o in bpy.data.objects if o.get(PROP_PACKAGE_ROOT) and o.parent is None)
    obj = next(o for o in root.children_recursive if o.type == "MESH" and o.get("starbreaker_entity_name") == head_mesh.entity)
    e = worst(positions(obj), want)
    check(e < 1e-6 and bool(root.get(scene.PROP_WEIGHTS)), f"saved file keeps the face ({e * 1e3:.5f} mm)")
    result["ui"] = ui_checks(blend_b)


def ui_checks(path: str) -> dict:
    """The panel's rows and buttons: a weight drag with symmetry, Random, Reset, Apply to rig."""
    from starbreaker_addon.character import face_shape_ops as ops
    from starbreaker_addon.character import face_shape_scene as scene
    from starbreaker_addon.character import state

    root = open_package(path)
    state.get(bpy.context.scene).package_root = root
    shape = scene.face_shape(root)
    baked = snapshot(root, shape)
    check(ops.fill_rows(root), "rows fill from the file")
    rows = getattr(root, ops.OBJECT_PROP)
    check(len(rows.parts) == shape.num_regions, f"{len(rows.parts)} rows for {shape.num_regions} face parts")
    sided = next(r for r in shape.regions if r.symmetry is not None)
    part = rows.parts[sided.index]
    if not part.slots:
        bpy.ops.starbreaker.face_shape_add_head(part=sided.index)
    head_obj = scene.mesh_objects(root, shape.meshes[0])[0]
    before = positions(head_obj)
    part.slots[0].weight = 0.25 if part.slots[0].weight > 0.5 else 1.0  # the update callback: a drag
    if len(part.slots) == 1:  # one head normalises to 1 whatever its weight: add a second to change the face
        bpy.ops.starbreaker.face_shape_add_head(part=sided.index)
        part.slots[1].weight = 1.0
    mirror = rows.parts[sided.symmetry]
    check([(s.head, round(s.weight, 6)) for s in mirror.slots] == [(s.head, round(s.weight, 6)) for s in part.slots],
          f"symmetry: {shape.regions[sided.symmetry].name} follows {sided.name}")
    moved = worst(positions(head_obj), before)
    check(moved > 1e-4, f"a weight change moves the head ({moved * 1e3:.3f} mm)")
    check(bpy.ops.starbreaker.face_shape_random() == {"FINISHED"}, "Random")
    check(all(len(p.slots) >= 1 for p in rows.parts), "Random fills each face part")
    check(bpy.ops.starbreaker.face_shape_apply_rig() == {"FINISHED"}, "Apply face shape to rig (random face)")
    check(bpy.ops.starbreaker.face_shape_reset() == {"FINISHED"}, "Reset to the file")
    check(bpy.ops.starbreaker.face_shape_apply_rig() == {"FINISHED"}, "Apply face shape to rig (file face)")
    got, want = ops.rows_weights(root), shape.file_weights()
    check([len(p) for p in got] == [len(p) for p in want]
          and all(a[0] == b[0] and abs(a[1] - b[1]) < 1e-6 for x, y in zip(got, want) for a, b in zip(x, y)),
          "Reset writes the file's weights into the rows")
    report = compare("panel buttons and back to the file", root, shape, baked)
    bpy.ops.starbreaker.face_shape_pick_head(part=0, slot=-1, all_heads=False, head=str(shape.selectable[0]))
    check(all([(h, w) for h, w in p] == [(shape.selectable[0], 1.0)] for p in ops.rows_weights(root)), "Start from: one head for all parts")
    return report


try:
    main()
except Exception as error:  # report, then fail
    import traceback

    traceback.print_exc()
    failures.append(f"error: {error}")
print("RESULT " + json.dumps({"result": result, "failures": failures}))
if failures:
    sys.exit(1)
