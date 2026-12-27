"""An appended ship knows its export folder, in Blender (WOR-4080).

``blender -b --factory-startup --python-exit-code 1 --python append_export_root_blender_probe.py -- <folder>``

Two exports of one package, with the empty export root and the relative scene path that the exporter writes, are appended
each way that Blender has, and refreshed. ``<folder>/result.json`` gets what was found. Nothing is rendered. All data is synthetic.
"""
from __future__ import annotations

import json
import sys
from pathlib import Path

import bpy

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS.parent), str(TESTS)]
import material_handoff_blender_probe as handoff  # noqa: E402
import starbreaker_addon  # noqa: E402
from starbreaker_addon.manifest import PackageBundle  # noqa: E402
from starbreaker_addon.runtime import package_ops  # noqa: E402
from starbreaker_addon.runtime.constants import PROP_EXPORT_ROOT, PROP_SCENE_PATH  # noqa: E402
from starbreaker_addon.runtime.importer import PackageImporter  # noqa: E402

SHIP = "Ship"


def export(root: Path) -> str:
    """The scene.blend of an export, as the exporter leaves it: it records no export root."""
    scene_path = handoff.fixture(root)
    bpy.ops.wm.read_homefile(app_template="", use_empty=True)
    PackageImporter(bpy.context, PackageBundle.load(scene_path)).import_scene()
    package_root = handoff.package()[0]
    ship = bpy.data.collections.new(SHIP)
    bpy.context.scene.collection.children.link(ship)
    for obj in (package_root, *package_root.children_recursive):
        ship.objects.link(obj)
        obj[PROP_SCENE_PATH], obj[PROP_EXPORT_ROOT] = scene_path.relative_to(root).as_posix(), ""
    blend = str(scene_path.with_name("scene.blend"))
    bpy.ops.wm.save_as_mainfile(filepath=blend)
    return blend


def by_collection(blend: str) -> None:
    bpy.ops.wm.append(directory=f"{blend}/Collection/", filename=SHIP)


def by_objects(blend: str) -> None:
    with bpy.data.libraries.load(blend) as (source, _target):
        names = list(source.objects)
    bpy.ops.wm.append(directory=f"{blend}/Object/", filename=names[0], files=[{"name": name} for name in names])


def by_script(blend: str) -> None:
    with bpy.data.libraries.load(blend, link=False) as (source, target):
        target.objects = list(source.objects)
    for obj in target.objects:
        bpy.context.scene.collection.objects.link(obj)


def ships(way, blends: list[str], opened: str | None = None) -> list[dict]:
    """Append each file, and refresh the ships that this brought in."""
    if opened:
        bpy.ops.wm.open_mainfile(filepath=opened)
    else:
        bpy.ops.wm.read_homefile(app_template="", use_empty=True)
    rows = []
    for blend in blends:
        before = set(bpy.data.objects)
        way(blend)
        root = next(obj for obj in set(bpy.data.objects) - before if obj.get("starbreaker_package_root"))
        try:
            found = package_ops.resolve_package_scene_path(root)
            package_ops.refresh_materials_for_package_root(bpy.context, root)
            rows.append({"export": found.parents[2].name, "meshes": sum(obj.type == "MESH" for obj in root.children_recursive)})
        except RuntimeError as error:
            rows.append({"error": str(error)})
    return rows


def main() -> None:
    folder = Path(sys.argv[sys.argv.index("--") + 1]).resolve()
    starbreaker_addon.register()
    blends = [export(folder / name) for name in ("one", "two")]
    report = {"blender": bpy.app.version_string}
    for way in (by_collection, by_objects, by_script):
        report[way.__name__] = ships(way, blends)
    report["into_the_other_export"] = ships(by_script, blends[1:], opened=blends[0])
    starbreaker_addon.unregister()
    report["without_the_event"] = ships(by_script, blends[:1])
    (folder / "result.json").write_text(json.dumps(report, indent=1), encoding="utf-8")


if __name__ == "__main__":
    main()
