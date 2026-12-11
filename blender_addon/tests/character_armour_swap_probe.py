"""Swap parity probe (WOR-1444): an outfit swap in the scene equals a fresh export.

Run: blender -b --factory-startup --python-exit-code 1 --python <this> -- \
    <package A scene.blend> <swap result json> <package B scene.blend>

Package A is a character in outfit A; the swap result is `character build
--package A --wear <outfit B> --outfit --json`; package B is a fresh package
in outfit B (same character source). The probe opens A, puts its own outfit on
(zones), then the swap's outfit (`armour_scene.apply_outfit`), and describes
each item by mesh asset: the visible faces (evaluated, after the zone and
Armature modifiers), the sum of the evaluated vertex positions in world space
(binding and bone placement), the material of each slot, hidden or not, and
the slot anchor bones (`armour_scene.slot_anchors`). Then
it opens B, puts its own outfit on, describes it the same way and compares.
Game data: never in the repository. Prints `RESULT <json>`; exit 1 on a
difference.
"""

import json
import re
import sys
import time
from pathlib import Path

import bpy
import numpy as np

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON_ROOT))

argv = sys.argv[sys.argv.index("--") + 1:]
blend_a, swap_json, blend_b = argv[0], json.loads(Path(argv[1]).read_text()), argv[2]
registered = False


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
    from starbreaker_addon.runtime.package_ops import refresh_materials_for_package_root

    refresh_materials_for_package_root(bpy.context, root)
    return root


def describe(root) -> dict:
    from starbreaker_addon.character import armour_scene

    depsgraph = bpy.context.evaluated_depsgraph_get()
    depsgraph.update()
    found = {}
    for asset, anchor in armour_scene._anchors(root).items():
        meshes = []
        for obj in armour_scene._meshes(anchor):
            evaluated = obj.evaluated_get(depsgraph)
            mesh = evaluated.to_mesh()
            co = np.zeros(len(mesh.vertices) * 3)
            mesh.vertices.foreach_get("co", co)
            world = np.array(evaluated.matrix_world)
            points = co.reshape(-1, 3) @ world[:3, :3].T + world[:3, 3]
            visible = not obj.hide_get() and not obj.hide_render
            meshes.append({
                "faces": len(mesh.polygons) if visible else 0,
                "position_sum": [round(float(v), 2) for v in points.sum(axis=0)] if visible else None,
                "materials": [s.material.name if s.material else None for s in obj.material_slots],
            })
            evaluated.to_mesh_clear()
        # The head and its items are the character's own files, in a folder
        # named after the package: the same files for A and B.
        own = re.sub(r"^Data/Characters/(?!Pieces/)[^/]+/", "Data/Characters/<character>/", asset)
        found[own] = sorted(meshes, key=lambda m: (m["faces"], m["materials"]))
    return found


def compare(a: dict, b: dict) -> list[str]:
    faults = []
    for asset in sorted(set(a) | set(b)):
        if asset not in a or asset not in b:
            faults.append(f"{asset}: only in {'the swap' if asset in a else 'the fresh export'}")
            continue
        for index, (ma, mb) in enumerate(zip(a[asset], b[asset])):
            for key in ("faces", "materials"):
                if ma[key] != mb[key]:
                    faults.append(f"{asset}[{index}] {key}: swap {ma[key]} fresh {mb[key]}")
            pa, pb = ma["position_sum"], mb["position_sum"]
            if (pa is None) != (pb is None) or (pa and max(abs(x - y) for x, y in zip(pa, pb)) > 0.05 * max(1, ma["faces"]) ** 0.5):
                faults.append(f"{asset}[{index}] position_sum: swap {pa} fresh {pb}")
        if len(a[asset]) != len(b[asset]):
            faults.append(f"{asset}: {len(a[asset])} meshes in the swap, {len(b[asset])} fresh")
    return faults


from starbreaker_addon.character import armour_scene  # noqa: E402  (after sys.path)

root = open_package(blend_a)
armour_scene.apply_outfit(bpy.context, root, None)
start = time.perf_counter()
added = armour_scene.apply_outfit(bpy.context, root, swap_json["outfit"])
swap_seconds = time.perf_counter() - start
swapped = describe(root)
start = time.perf_counter()
anchors_swap = armour_scene.slot_anchors(root, swap_json["outfit"])
anchor_seconds = time.perf_counter() - start
bones_swap = {b.name for b in armour_scene.picture.armature_of(root).data.bones}

root = open_package(blend_b)
from starbreaker_addon.character import armour_scene  # noqa: E402,F811  (the module again after the reopen)

armour_scene.apply_outfit(bpy.context, root, None)
fresh = describe(root)
anchors_fresh = armour_scene.slot_anchors(root, json.loads(root[armour_scene.PROP_OUTFIT]))
bones_fresh = {b.name for b in armour_scene.picture.armature_of(root).data.bones}

faults = compare(swapped, fresh)
missing_bones = sorted(bones_fresh - bones_swap)
if missing_bones:
    faults.append(f"bones missing after the swap: {missing_bones[:10]}")
if anchors_swap != anchors_fresh or not anchors_swap:
    faults.append(f"slot anchors: swap {anchors_swap} fresh {anchors_fresh}")
result = {
    "anchors": anchors_swap,
    "anchor_seconds": round(anchor_seconds, 2),
    "added": added,
    "swap_seconds": round(swap_seconds, 2),
    "items": len(fresh),
    "faces_swap": sum(m["faces"] for ms in swapped.values() for m in ms),
    "faces_fresh": sum(m["faces"] for ms in fresh.values() for m in ms),
    "faults": faults,
}
print("RESULT " + json.dumps(result))
sys.exit(1 if faults else 0)
