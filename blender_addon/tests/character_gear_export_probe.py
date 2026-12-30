"""Blender probe: outfit changes with carried items in an open scene equal fresh exports (WOR-1447).

Run: blender -b --factory-startup --python-exit-code 1 --python <this> -- <export root>
Game data. The export root has, from `character build --json` (the commands are
in `tests/character_gear_export.sh`):

- `Packages/w2a_*`: the start character (a rifle on a back port of its core),
- `Packages/w2b_*`, `w2c_*`: fresh packages of the next outfits (a backpack
  added: the rifle on the backpack; another core),
- `swap_b.json`, `swap_c.json`, `swap_d.json`: the results of the same requests
  for package `w2a` (`d`: no armour, so the rifle has no port).

Opens each fresh `scene.blend` and records the world matrix of each mesh object
of each rigid item and loadout part (by `starbreaker_entity_name`). Then opens
`w2a` and applies the swaps in turn (`armour_scene.apply_outfit`); after each,
each mesh of each such object must be where the fresh package has it (1e-4).
After `d`, no object of the rifle and its parts is left, and the port rows name
the rifle as removed. Prints `RESULT {"faults": [...], "compared": N}`.
"""

import json
import sys
from pathlib import Path

import bpy

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON_ROOT))
export_root = Path(sys.argv[sys.argv.index("--") + 1:][0])
TOLERANCE = 1e-4


def package(name: str) -> Path:
    return next((export_root / "Packages").glob(f"{name}_LOD0_TEX*")) / "scene.blend"


def meshes_by_entity(names: set[str]) -> dict[str, dict[str, list]]:
    """Entity name to mesh data name to the world matrices of its mesh objects."""
    bpy.context.view_layer.update()
    found: dict[str, dict[str, list]] = {}
    for obj in bpy.data.objects:
        entity = obj.get("starbreaker_entity_name")
        if obj.type == "MESH" and entity in names:
            matrix = [list(row) for row in obj.matrix_world]
            found.setdefault(entity, {}).setdefault(obj.data.name.split(".")[0], []).append(matrix)
    return found


def same(a, b) -> bool:
    return all(abs(a[r][c] - b[r][c]) < TOLERANCE for r in range(4) for c in range(4))


def rigid_names(outfit: dict) -> set[str]:
    names = set()
    for item in outfit.get("rigid") or []:
        names.add(item["object"])
        names.update(p["object"] for p in item.get("loadout") or [] if p.get("mesh_asset"))
    return names


swaps = {k: json.loads((export_root / f"swap_{k}.json").read_text()) for k in "bcd"}
fresh = {}
for key in "bc":
    bpy.ops.wm.open_mainfile(filepath=str(package(f"w2{key}")))
    fresh[key] = meshes_by_entity(rigid_names(swaps[key]["outfit"]))

bpy.ops.wm.open_mainfile(filepath=str(package("w2a")))
bpy.ops.preferences.addon_enable(module="starbreaker_addon")
from starbreaker_addon.character import armour_scene, gear, gear_scene  # noqa: E402
from starbreaker_addon.runtime import package_passes  # noqa: E402

package_passes.after_a_change_of_parts = lambda context, root, objects: None  # only the places are under test
root = next(o for o in bpy.data.objects if o.get("starbreaker_package_root"))
root["starbreaker_export_root"] = str(export_root)  # the load-post timer sets it; timers do not run in -b
faults, compared = [], 0
start = meshes_by_entity({"behr_rifle_ballistic_01@wep_stocked_2"})
if not start:
    faults.append("w2a: the fresh scene has no object stamped with the rifle's package name")

RIFLE = "behr_rifle_ballistic_01@wep_stocked_2"
moved = {}  # how far the rifle moves from the start outfit: the check is not vacuous
for key in "bc":
    first = next(iter(start.get(RIFLE, {}).values()), [None])[0]
    other = next(iter(fresh[key].get(RIFLE, {}).values()), [None])[0]
    if first and other:
        moved[key] = round(sum((first[r][3] - other[r][3]) ** 2 for r in range(3)) ** 0.5, 4)
    armour_scene.apply_outfit(bpy.context, root, swaps[key]["outfit"])
    swapped = meshes_by_entity(rigid_names(swaps[key]["outfit"]))
    for entity, meshes in fresh[key].items():
        for mesh, matrices in meshes.items():
            got = swapped.get(entity, {}).get(mesh, [])
            for matrix in matrices:
                compared += 1
                if not any(same(matrix, m) for m in got):
                    faults.append(f"{key}: {entity} mesh {mesh} at {matrix[0][3]:.4f} {matrix[1][3]:.4f} "
                                  f"{matrix[2][3]:.4f}; the swap has {[(m[0][3], m[1][3], m[2][3]) for m in got]}")
    for entity in set(swapped) - set(fresh[key]):
        faults.append(f"{key}: {entity} is in the swap but not in the fresh export")

previous = gear.port_block(swaps["c"])["ports"]
armour_scene.apply_outfit(bpy.context, root, swaps["d"]["outfit"])
left = sorted(n for n in gear_scene.entity_tops(root) if "@" in n)
if left:
    faults.append(f"d: objects left after the rifle came off: {left}")
removed = gear.port_block(swaps["d"], previous)["removed"]
if not removed:
    faults.append("d: the port rows do not name the rifle as removed")
print("RESULT " + json.dumps({"faults": faults, "compared": compared, "removed": removed, "moved": moved}))
