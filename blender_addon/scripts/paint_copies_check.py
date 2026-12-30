"""Two copies of a painted ship in one file: a paint change of one does not touch the other (WOR-3919, point 4 of the paint proof).

    blender -b --factory-startup --python-exit-code 1 --python paint_copies_check.py -- <scene.blend> <palette id> <folder> [<addon>]

Append the ship of the exporter two times, complete each (WOR-3898: the scene gets the depth and the sky of the ship), save, clean up, open,
change the paint of one copy with no closing pass, undo. ``<addon>``: the ``blender_addon`` folder to test. Exit code: 0 all good.
"""

from __future__ import annotations

import json
from pathlib import Path
import sys

import bpy

SCRIPTS = Path(__file__).resolve().parent
sys.path.insert(0, str(SCRIPTS))
from fleet_compare_table import missing_files, no_builder  # noqa: E402
from ready_file_check import Comparison  # noqa: E402
from ready_file_snapshot import Snapshot  # noqa: E402


def scene_values() -> dict:
    scene = bpy.context.scene
    return {"transparent_max_bounces": scene.cycles.transparent_max_bounces, "sky": scene.world and scene.world.get("starbreaker_skybox_environment")}


def look(names: list[list[str]]) -> list[dict]:
    """The content of each copy: its objects and all that they use."""
    whole = Snapshot().take()
    return [whole | {"content": {"objects": {name: whole["content"]["objects"][name] for name in copy}}} for copy in names]


def rows(before: dict, after: dict) -> list[dict]:
    return Comparison(before, after).rows


def main() -> int:
    scene, paint, folder, *addon = sys.argv[sys.argv.index("--") + 1:]
    sys.path.insert(0, addon[0] if addon else str(SCRIPTS.parent))
    import starbreaker_addon
    from starbreaker_addon.runtime import package_ops, package_passes, paint_table
    from starbreaker_addon.runtime.constants import PROP_EXPORT_ROOT, PROP_SCENE_PATH

    starbreaker_addon.register()
    bpy.ops.wm.open_mainfile(filepath=scene)
    wanted = scene_values()
    bpy.ops.wm.read_homefile(app_template="", use_empty=True)
    report, checks = {"blender": bpy.app.version_string, "ship": wanted, "empty_scene": scene_values()}, {}
    for _ in range(2):
        before = set(bpy.data.objects)
        with bpy.data.libraries.load(scene, link=False) as (source, target):
            target.objects = list(source.objects)
        for obj in set(bpy.data.objects) - before:
            bpy.context.scene.collection.objects.link(obj)
    roots = sorted(obj.name for obj in bpy.data.objects if obj.get("starbreaker_package_root"))
    checks["two copies"] = len(roots) == 2
    report["no_export_root"] = {}
    for name in roots:
        try:
            package_ops.resolve_package_scene_path(bpy.data.objects[name])
        except RuntimeError as error:  # a failed check; set the folder by hand, as the message says, so that the other checks can run
            report["no_export_root"][name] = str(error)
            above = len(Path(bpy.data.objects[name][PROP_SCENE_PATH]).parts) - 1
            bpy.data.objects[name][PROP_EXPORT_ROOT] = str(Path(scene).resolve().parents[above])
    checks["an appended ship knows its export"] = not report["no_export_root"]
    for name in roots:
        package_passes.complete_package(bpy.context, bpy.data.objects[name], appended=True)
    report["after_append"] = scene_values()
    checks["the scene has the depth and the sky of the ship"] = report["after_append"] == wanted
    file = str(Path(folder) / f"copies-{bpy.app.version_string}.blend")
    bpy.ops.wm.save_as_mainfile(filepath=file)
    bpy.ops.outliner.orphans_purge(do_local_ids=True, do_linked_ids=True, do_recursive=True)
    bpy.ops.wm.save_mainfile()
    bpy.ops.wm.open_mainfile(filepath=file)
    bpy.context.preferences.edit.use_global_undo = True

    root = lambda number: bpy.data.objects[roots[number]]
    registries = [set(root(n)[paint_table.PROP_PAINT_REGISTRY].values()) for n in (0, 1)]
    report["paint_materials"] = [len(registry) for registry in registries]
    checks["each copy has its own paint materials"] = not registries[0] & registries[1]
    for n in (0, 1):
        paint_table._read(root(n))  # raises when the clean-up took a part or a material
    checks["no picture is missing"] = not missing_files(bpy.data.images)
    names = [[obj.name for obj in paint_table.own_objects(root(n))] for n in (0, 1)]
    start = look(names)
    bpy.context.view_layer.objects.active = root(0)
    bpy.context.view_layer.update()
    bpy.ops.ed.undo_push(message="start")
    with no_builder():
        checks["the change ran"] = bpy.ops.starbreaker.apply_paint("EXEC_DEFAULT", True, paint_id=paint) == {"FINISHED"}
    changed = look(names)
    report["changed_places"] = len(rows(start[0], changed[0]))
    checks["the first copy has the paint"] = report["changed_places"] > 0 and paint_table.active_paint_id(root(0)) == paint
    other = rows(start[1], changed[1])
    checks["the other copy did not change"] = not other
    bpy.ops.ed.undo()
    undone = look(names)
    back = [rows(start[n], undone[n]) for n in (0, 1)]
    checks["one undo puts back all"] = back == [[], []]
    report |= {"checks": checks, "objects": [len(copy) for copy in names], "other_rows": other[:10], "undo_rows": [found[:10] for found in back]}
    print("COPIES", json.dumps(report))
    return 0 if all(checks.values()) else 1


if __name__ == "__main__":
    raise SystemExit(main())
