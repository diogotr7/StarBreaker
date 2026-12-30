"""Open package files with finished and empty slots in Blender and complete them (WOR-3217, WOR-3924).

``blender -b --factory-startup --python-exit-code 1 --python material_handoff_blender_probe.py -- <folder>``

Each case takes the synthetic ship of ``probe_package.py``, empties some slots, writes the mark, saves the file, opens it
again and runs ``complete_package`` as the load timer does. ``<folder>/result.json`` gets what was found. Nothing is rendered.
"""
from __future__ import annotations

import json
import sys
from pathlib import Path

import bpy

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS.parent), str(TESTS)]
import probe_package as ship  # noqa: E402
import starbreaker_addon  # noqa: E402
from starbreaker_addon.runtime import package_passes  # noqa: E402


def slots(mesh) -> list[dict]:
    return [{"nodes": len(slot.material.node_tree.nodes), "writer": slot.material.get(ship.WRITER),
             "identity": slot.material.get(ship.IDENTITY), "digest": ship.digest(slot.material)} for slot in mesh.material_slots]


def main(folder: Path) -> None:
    scene_path = ship.export(folder / "export")
    source = scene_path.with_name("scene.blend")
    starbreaker_addon.register()
    ship.ship(scene_path)
    bpy.context.scene.cycles.transparent_max_bounces = 8
    bpy.ops.wm.save_as_mainfile(filepath=str(source))

    def load() -> dict:
        root, mesh = ship.package()
        before, count = slots(mesh), len(bpy.data.materials)
        ran = package_passes.complete_package(bpy.context, root)
        return {"ran": sorted(ran), "before": before, "after": slots(mesh), "new_materials": len(bpy.data.materials) - count,
                "depth": bpy.context.scene.cycles.transparent_max_bounces,
                "ready": json.loads(root[ship.READY]) if ship.READY in root else None}

    def case(empty: tuple[int, ...], ready: str | None) -> dict:
        bpy.ops.wm.open_mainfile(filepath=str(source))
        root, mesh = ship.package()
        for index in empty:
            mesh.material_slots[index].material = material = bpy.data.materials.new(f"ship:{ship.SLOTS[index]}")
            material.node_tree.nodes.clear()
        del root[ship.READY]
        if ready is not None:
            root[ship.READY] = ready
        bpy.ops.wm.save_as_mainfile(filepath=str(source.with_name("case.blend")))
        return reopened()

    def reopened() -> dict:
        bpy.ops.wm.save_mainfile()
        bpy.ops.wm.open_mainfile(filepath=bpy.data.filepath)
        return load()

    is_open = ("transparent_depth",)
    result = {
        "no_mark": case((1,), None),
        "older_version": case((1,), ship.ready_mark(is_open, material_version=0)),
        "finished": case((), ship.ready_mark()),
        "open_pass": case((), ship.ready_mark(is_open)),
        "open_pass_reopened": reopened(),
        "empty_slot": case((1,), ship.ready_mark(is_open)),
        "empty_slot_reopened": reopened(),
    }
    (folder / "result.json").write_text(json.dumps(result, indent=1), encoding="utf-8")


if __name__ == "__main__":
    main(Path(sys.argv[sys.argv.index("--") + 1]).resolve())
