"""Blender side of ``fleet_compare.py`` (WOR-4017): finish an exported ship with the add-on, or read what was saved.

    blender -b --factory-startup --python-exit-code 1 --python fleet_compare_blender.py -- '<json>'

``{"do": "build", "addon": <folder>, "scene": <scene.blend>, "out": <folder>, "finished": bool, "paints": [<palette id>]}``
opens the scene, runs what the add-on does on a load in the Realistic mode and saves ``own.blend``. Then it changes to each
paint and back, and saves each state (``<paint>.blend``, ``back.blend``). ``finished`` says whether the exporter made the
materials: a scene that is not what the caller expects is an error, so an old way is never a new way by mistake.

``{"do": "read", "files": {<.blend>: <.json>}}`` writes the snapshot of each file (``ready_file_snapshot.py``),
with no add-on.

The saved states do not have the marks of the exporter and the paint table. They are the intended
difference between the two ways. What only the other paints use has no user then, and is purged.
"""

from __future__ import annotations

import json
from pathlib import Path
import sys
import time

import bpy

READY, WRITER = "starbreaker_ready", "starbreaker_material_writer"
MARKS = {READY, WRITER, "starbreaker_source_mesh", "starbreaker_source_mesh_shape", "starbreaker_active_paint"}


def plain(value):
    """A custom property that can be written back once its owner lost it."""
    if isinstance(value, bpy.types.ID):  # a pointer has items() too: the properties of what it points to
        return value
    if hasattr(value, "items"):
        return dict(value.items())
    return list(value) if hasattr(value, "__len__") and not isinstance(value, str) else value


def save(path: Path) -> None:
    """Save without the marks; the session keeps them."""
    kept = []
    for owner in (*bpy.data.materials, *bpy.data.objects, *bpy.data.meshes):
        if owner.library is not None:
            continue
        for name in list(owner.keys()):
            table = isinstance(owner, bpy.types.Object) and name.startswith("starbreaker_paint") and name != "starbreaker_paint_user_hidden"
            if name in MARKS or table and name != "starbreaker_paint_variant_sidecar":
                kept.append((owner, name, plain(owner[name])))
                del owner[name]
    bpy.ops.wm.save_as_mainfile(filepath=str(path), copy=True)
    for owner, name, value in kept:
        owner[name] = value


def note_files(addon: str) -> set[str]:
    """From now on, the files of the add-on that have a function that runs (``starbreaker_addon/...``)."""
    ran, monitoring, root = set(), sys.monitoring, Path(addon)

    def started(code, _offset):
        path = Path(code.co_filename)
        if path.is_relative_to(root):
            ran.add(path.relative_to(root).as_posix())
        return monitoring.DISABLE  # once for each function: no cost after that

    monitoring.use_tool_id(monitoring.PROFILER_ID, "fleet_compare")
    monitoring.register_callback(monitoring.PROFILER_ID, monitoring.events.PY_START, started)
    monitoring.set_events(monitoring.PROFILER_ID, monitoring.events.PY_START)
    return ran


def build(job: dict) -> None:
    sys.path.insert(0, job["addon"])
    out = Path(job["out"])
    bpy.ops.wm.open_mainfile(filepath=job["scene"])
    import starbreaker_addon
    from starbreaker_addon.runtime import package_ops

    starbreaker_addon.register()
    root, = [obj for obj in bpy.data.objects if obj.get("starbreaker_package_root")]
    written = sum(material.get(WRITER) is not None for material in bpy.data.materials)
    if (bool(written), READY in root) != (job["finished"],) * 2:
        raise RuntimeError(f"{written} materials of the exporter, pass marks {READY in root}: expected finished = {job['finished']}")
    times, ran = {}, note_files(job["addon"])

    def step(name: str, call) -> None:
        start = time.time()
        call()
        times[name] = round(time.time() - start, 1)
        save(out / f"{name}.blend")

    if job["finished"]:
        from starbreaker_addon.runtime.package_passes import complete_package

        step("own", lambda: complete_package(bpy.context, root))
    else:  # an add-on that still has the material builder
        step("own", lambda: package_ops.refresh_materials_for_package_root(bpy.context, root, only_unloaded=True))
    if job["paints"]:
        from starbreaker_addon.runtime import paint_table

        own = paint_table.active_paint_id(root)
        for name, paint in (*job["paints"].items(), ("back", own)):
            step(name, lambda: package_ops.apply_paint_to_package_root(bpy.context, root, paint))
    print("RAN", json.dumps(sorted(ran)))
    print("TIMES", json.dumps(times))


def read(job: dict) -> None:
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    from ready_file_snapshot import Snapshot

    for source, target in job["files"].items():
        bpy.ops.wm.open_mainfile(filepath=source, load_ui=False)
        bpy.data.orphans_purge(do_recursive=True)
        with open(target, "w", encoding="utf-8") as handle:
            handle.write(json.dumps(Snapshot().take()))  # json.dump writes piece by piece: 3 times slower


if __name__ == "__main__":
    task = json.loads(sys.argv[sys.argv.index("--") + 1])
    {"build": build, "read": read}[task["do"]](task)
