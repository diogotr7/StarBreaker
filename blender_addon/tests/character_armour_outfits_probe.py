"""Outfit swaps against fresh GLB exports (WOR-1444): the visible faces match.

Run: blender -b --factory-startup --python-exit-code 1 --python <this> -- \
    <package scene.blend> <swap result json> <glb> [<swap result json> <glb> ...]

Each swap result is `character build --package <the package> --wear <outfit>
--outfit --json`; each GLB is `armour export --gender <the same> --wear
<outfit>` of the same outfit, made apart from the package. The GLB writer
leaves out the faces of covered zones and the covered objects itself, so it is
an independent check of the zone modifier and the hiding in
`armour_scene.apply_outfit`. The probe opens the package, then puts on each
outfit in turn (a chain of swaps in one scene) and, after each, counts the
visible triangles of each item (evaluated: after the zone and Armature
modifiers; 0 when hidden) by its entity name, and the triangles of each GLB
mesh by name. An item with no faces left must be absent from the GLB. The GLB
names the head by its geometry (the package names it after the package), and
has no rigid items: those are left out here (`character_armour_swap_probe.py`
checks them against a fresh package). Game
data: never in the repository. Prints `RESULT <json>`; exit 1 on a difference.
"""

import json
import re
import struct
import sys
from pathlib import Path

import bpy

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON_ROOT))

import starbreaker_addon  # noqa: E402
from starbreaker_addon.character import armour, armour_scene  # noqa: E402
from starbreaker_addon.runtime.constants import PROP_PACKAGE_ROOT  # noqa: E402

argv = sys.argv[sys.argv.index("--") + 1:]
blend, pairs = argv[0], list(zip(argv[1::2], argv[2::2]))


def glb_triangles(path: str) -> dict[str, int]:
    data = Path(path).read_bytes()
    length = struct.unpack("<I", data[12:16])[0]
    gltf = json.loads(data[20:20 + length])
    found: dict[str, int] = {}
    for node in gltf.get("nodes") or []:
        if "mesh" not in node:
            continue
        mesh = gltf["meshes"][node["mesh"]]
        count = sum(gltf["accessors"][p["indices"]]["count"] // 3 for p in mesh["primitives"])
        name = str(node.get("name") or mesh.get("name"))
        found[name] = found.get(name, 0) + count
    return found


def names(outfit: dict, scene: dict) -> dict[str, str]:
    """Mesh asset to entity name: the outfit's items, the head and its children."""
    root = scene.get("root_entity") or {}
    head = str(root.get("mesh_asset"))
    found = {head: re.sub(r"_LOD\d+$", "", Path(head).stem)}
    for child in scene.get("children") or []:
        found[str(child.get("mesh_asset"))] = str(child.get("entity_name"))
    for asset, item in armour.items(outfit).items():
        found[asset] = str(item.get("object"))
    return found


def scene_triangles(root, outfit: dict, scene: dict) -> dict[str, int]:
    depsgraph = bpy.context.evaluated_depsgraph_get()
    depsgraph.update()
    by_name = names(outfit, scene)
    found: dict[str, int] = {}
    rigid = {str(r.get("mesh_asset")) for r in outfit.get("rigid") or []}
    for asset, anchor in armour_scene._anchors(root).items():
        if asset in rigid:
            continue
        count = 0
        for obj in armour_scene._meshes(anchor):
            if obj.hide_get() or obj.hide_render:
                continue
            evaluated = obj.evaluated_get(depsgraph)
            mesh = evaluated.to_mesh()
            mesh.calc_loop_triangles()
            count += len(mesh.loop_triangles)
            evaluated.to_mesh_clear()
        name = by_name.get(asset, asset)
        found[name] = found.get(name, 0) + count
    return found


bpy.ops.wm.open_mainfile(filepath=blend)
starbreaker_addon.register()
roots = [o for o in bpy.data.objects if o.get(PROP_PACKAGE_ROOT) and o.parent is None]
assert len(roots) == 1, roots
root = roots[0]
root["starbreaker_export_root"] = str(Path(blend).parents[2])
scene_json = armour_scene._scene_json(root)
armour_scene.apply_outfit(bpy.context, root, None)

faults, outfits = [], []
for swap_path, glb in pairs:
    result = json.loads(Path(swap_path).read_text())
    outfit = result["outfit"]
    armour_scene.apply_outfit(bpy.context, root, outfit)
    swapped = scene_triangles(root, outfit, scene_json)
    fresh = glb_triangles(glb)
    for name in sorted(set(swapped) | set(fresh)):
        a, b = swapped.get(name, 0), fresh.get(name, 0)
        if a != b:
            faults.append(f"{Path(swap_path).name} {name}: swap {a} glb {b}")
    outfits.append({
        "swap": Path(swap_path).name,
        "worn": [p["class"] for p in armour.items(outfit).values() if p.get("class")],
        "head_covered": bool(outfit.get("head_covered")),
        "rigid_left_out": len(outfit.get("rigid") or []),
        "triangles_swap": sum(swapped.values()),
        "triangles_glb": sum(fresh.values()),
        "items_visible": sorted(n for n, c in swapped.items() if c),
    })

print("RESULT " + json.dumps({"outfits": outfits, "faults": faults}))
sys.exit(1 if faults else 0)
