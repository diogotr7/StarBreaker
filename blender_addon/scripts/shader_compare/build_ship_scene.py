"""Run in Blender: one ship in the light-only hangar (WOR-1320).

    blender -b --factory-startup <ship package>/scene.blend \
        --python blender_addon/scripts/shader_compare/build_ship_scene.py -- \
        <rig.blend> <out.blend> [--yaw-deg 0] [--paint <palette id>]

Steps: build the ship's materials with the add-on (Refresh Materials, the way a user
opens a package: every object keeps its authored palette), apply ``--paint`` the way the
add-on's paint switch does (the exterior only, with the paint's own material sidecar from
``paints.json``; WOR-1337), append the rig of ``build_hangar_rig.py``, turn the ship by
``--yaw-deg`` about +Z, stand its lowest vertex on the floor (z = 0), and save. The world
gives no light: all light comes from the hangar's lights.

The saved .blend is the one space of the compare: run the camera solve on it, and give
the solved camera files to ``render_shots.py``. The placement is kept on the scene
(``sc_ship_placement``), so a later rebuild can use the same yaw.
"""

from __future__ import annotations

import json
import math
import sys
from pathlib import Path

import bpy
import numpy as np
from mathutils import Matrix, Vector

HERE = Path(__file__).resolve().parent
ADDON_PARENT = HERE.parents[1]
sys.path.insert(0, str(HERE))
from build_hangar_rig import RIG_COLLECTION  # noqa: E402

PLACEMENT_PROP = "sc_ship_placement"


def parse_args() -> dict:
    argv = sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else []
    if len(argv) < 2:
        raise SystemExit(__doc__)
    opts = {"rig": Path(argv[0]), "output": Path(argv[1]), "yaw-deg": "0", "paint": None}
    rest = iter(argv[2:])
    for flag in rest:
        if flag.startswith("--") and flag[2:] in opts:
            opts[flag[2:]] = next(rest)
        else:
            raise SystemExit(f"unknown argument {flag}")
    return opts


def apply_materials(context, root, package_ops, paints: dict, paint_id: str | None) -> int:
    """Authored palettes on every object, then the paint on the exterior only.

    A palette id given to the refresh would override every object's palette, the interior
    too, and would not use the paint's exterior material sidecar (WOR-1337)."""
    if paint_id is not None and paint_id not in paints:
        raise SystemExit(f"the package has no paint {paint_id!r}; its paints: {sorted(paints)}")
    applied = package_ops.refresh_materials_for_package_root(context, root, None)
    if paint_id is not None:
        applied += package_ops.apply_paint_to_package_root(context, root, paint_id)
    return applied


def build_materials(paint_id: str | None):
    sys.path.insert(0, str(ADDON_PARENT))
    import starbreaker_addon

    starbreaker_addon.register()
    from starbreaker_addon.manifest import PackageBundle
    from starbreaker_addon.runtime import package_ops
    from starbreaker_addon.runtime.constants import PROP_PACKAGE_ROOT

    roots = [o for o in bpy.data.objects if o.get(PROP_PACKAGE_ROOT)]
    if len(roots) != 1:
        raise SystemExit(f"expected one package root in the ship file, found {len(roots)}")
    paints = PackageBundle.load(package_ops.resolve_package_scene_path(roots[0])).paints
    applied = apply_materials(bpy.context, roots[0], package_ops, paints, paint_id)
    return roots[0], applied


def append_rig(rig_path: Path) -> bpy.types.Collection:
    with bpy.data.libraries.load(str(rig_path), link=False) as (src, dst):
        if RIG_COLLECTION not in src.collections:
            raise SystemExit(f"{rig_path} has no collection {RIG_COLLECTION!r}")
        dst.collections = [RIG_COLLECTION]
    rig = dst.collections[0]
    bpy.context.scene.collection.children.link(rig)
    return rig


def subtree(root: bpy.types.Object) -> list[bpy.types.Object]:
    out, todo = [], [root]
    while todo:
        obj = todo.pop()
        out.append(obj)
        todo.extend(obj.children)
    return out


def lowest_z(objects: list[bpy.types.Object], depsgraph) -> float:
    """The lowest world z of any evaluated vertex. A box corner is only a lower bound
    (a turned part's box reaches below its mesh), so the boxes only order the search."""
    meshes = [o.evaluated_get(depsgraph) for o in objects if o.type == "MESH" and not o.hide_render]
    boxed = sorted(((min((o.matrix_world @ Vector(c)).z for c in o.bound_box), o) for o in meshes),
                   key=lambda item: item[0])
    low = math.inf
    for box_low, obj in boxed:
        if box_low >= low:
            break  # no vertex of this or any later object can be lower
        mesh = obj.data
        if not mesh.vertices:
            continue
        co = np.empty(len(mesh.vertices) * 3, dtype=np.float64)
        mesh.vertices.foreach_get("co", co)
        row = np.array(obj.matrix_world.row[2])  # world z = row 2 . (x, y, z, 1)
        low = min(low, float((co.reshape(-1, 3) @ row[:3]).min() + row[3]))
    return low


def place_ship(root: bpy.types.Object, yaw_deg: float) -> dict:
    """Turn the ship about +Z and stand its lowest vertex on z = 0."""
    root.matrix_world = Matrix.Rotation(math.radians(yaw_deg), 4, "Z") @ root.matrix_world
    bpy.context.view_layer.update()
    low = lowest_z(subtree(root), bpy.context.evaluated_depsgraph_get())
    if low == math.inf:
        raise SystemExit("the ship has no rendered mesh")
    root.matrix_world = Matrix.Translation((0.0, 0.0, -low)) @ root.matrix_world
    return {"ship_yaw_deg": yaw_deg, "lifted_m": -low}


def no_world_light(scene: bpy.types.Scene) -> None:
    world = scene.world or bpy.data.worlds.new("SC no light")
    scene.world = world
    world.use_nodes = True
    background = next((n for n in world.node_tree.nodes if n.type == "BACKGROUND"), None)
    if background is not None:
        background.inputs["Strength"].default_value = 0.0


def main() -> None:
    opts = parse_args()
    root, applied = build_materials(opts["paint"])
    append_rig(opts["rig"])
    placed = place_ship(root, float(opts["yaw-deg"]))
    scene = bpy.context.scene
    scene[PLACEMENT_PROP] = json.dumps(placed)
    no_world_light(scene)
    scene.render.engine = "CYCLES"
    out = opts["output"].resolve()
    out.parent.mkdir(parents=True, exist_ok=True)
    bpy.ops.wm.save_as_mainfile(filepath=str(out), relative_remap=True)  # keeps the linked libraries found
    print("SC_SCENE_REPORT " + json.dumps({"materials_applied": applied, "paint": opts["paint"], **placed,
                                          "output": str(out)}))


if __name__ == "__main__":
    main()
