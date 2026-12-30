"""Blender side of ``fleet_compare.py`` (WOR-4017): finish an exported ship with the add-on, or read what was saved.

    blender -b --factory-startup --python-exit-code 1 --python fleet_compare_blender.py -- '<json>'

``{"do": "build", "addon": <folder>, "scene": <scene.blend>, "out": <folder>, "finished": bool, "paints": {<name>: <palette id>},
  "every": bool, "named": {<name>: [<part>]}}``
opens the scene, runs what the add-on does on a load in the Realistic mode and saves ``own.blend``. Then it changes to each
paint and back, and saves each state (``<paint>.blend``, ``back.blend``). ``finished`` says whether the exporter made the
materials: a scene that is not what the caller expects is an error, so an old way is never a new way by mistake.
A finished scene gets the cheap check of its paint table first (``fleet_compare_table.py``). ``every``: each paint change runs with
no material builder and no closing pass. One that needs them is noted, and done again with them. After the first paint,
``old_glow.blend`` has a glow copy of the paint before, left on purpose.

``{"do": "read", "files": {<.blend>: <.json>}}`` writes the snapshot of each file (``ready_file_snapshot.py``),
with no add-on.

The saved states do not have the marks of the exporter and the paint table. They are the intended
difference between the two ways. What only the other paints use has no user then, and is purged. The hidden decals and the
offset modifiers of the other paints go too (``fleet_compare_other_paint.py``). The list of the shared glow is made before the
save, as the add-on does after a load, so it is compared too.
"""

from __future__ import annotations

import gc
import json
from pathlib import Path
import sys
import time

import bpy

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fleet_compare_other_paint import NOTE, OFFSET_MODIFIER, kept_for_another_paint, lift_kept, paint_number, plain_offsets  # noqa: E402

READY, WRITER = "starbreaker_ready", "starbreaker_material_writer"
MARKS = {READY, WRITER, "starbreaker_source_mesh", "starbreaker_source_mesh_shape", "starbreaker_active_paint"}
HULL = -1  # as in fleet_compare.py


def plain(value):
    """A custom property that can be written back once its owner lost it."""
    if isinstance(value, bpy.types.ID):  # a pointer has items() too: the properties of what it points to
        return value
    if hasattr(value, "items"):
        return dict(value.items())
    return list(value) if hasattr(value, "__len__") and not isinstance(value, str) else value


def note_other_paints(root) -> list:
    """Note on each object what it keeps for another paint; ``read`` leaves that out. Returns the objects with a note."""
    paint, noted = paint_number(root.get("starbreaker_paints"), root.get("starbreaker_active_paint")), []
    for obj in bpy.data.objects:
        modifier = obj.modifiers.get(OFFSET_MODIFIER)
        note = kept_for_another_paint(obj, paint, hide_render=obj.hide_render, hide_viewport=obj.hide_viewport) or (
            modifier and lift_kept(obj, paint, modifier.vertex_group, modifier.show_render or modifier.show_viewport))
        if note:
            obj[NOTE] = note
            noted.append(obj)
    return noted


def save(path: Path, root) -> None:
    """Save without the marks; the session keeps them."""
    kept, noted = [], note_other_paints(root)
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
    for obj in noted:
        del obj[NOTE]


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
    from fleet_compare_table import BuilderRan, GlowCopy, check_table, no_builder

    if job["finished"]:
        print("TABLE", json.dumps(check_table(root, Path(job["scene"]))))
    times, ran, builders, broken = {}, note_files(job["addon"]), {}, None

    def step(name: str, call, strict: bool = False) -> None:
        start = time.time()
        if strict:
            try:
                with no_builder():
                    call()
            except BuilderRan as error:
                builders[name], start = str(error), time.time()
                call()
        else:
            call()
        times[name] = round(time.time() - start, 2)
        # The exporter writes no list of the shared glow for a table of paints. An add-on before WOR-4563 made it in the question.
        if "starbreaker_shared_glow_control" not in root:
            getattr(package_ops, "refresh_shared_glow_targets", package_ops.shared_glow_control_enabled)(root)
        save(out / f"{name}.blend", root)

    if job["finished"]:
        from starbreaker_addon.runtime.package_passes import complete_package

        step("own", lambda: complete_package(bpy.context, root))
    else:  # an add-on that still has the material builder
        step("own", lambda: package_ops.refresh_materials_for_package_root(bpy.context, root, only_unloaded=True))
    if job["paints"]:
        from starbreaker_addon.runtime import paint_table

        own = paint_table.active_paint_id(root)
        every, named = job.get("every", False), job.get("named", {})
        for name, paint in (*job["paints"].items(), ("back", own)):
            glow = GlowCopy(root, {HULL, *named[name]}) if every and not times.keys() - {"own"} else None
            step(name, lambda: package_ops.apply_paint_to_package_root(bpy.context, root, paint), every)
            if glow is not None and glow.place is not None:
                broken = glow.leave()
                save(out / "old_glow.blend", root)
                glow.take_away()
        if every:
            print("STRICT", json.dumps({"builders": builders, "old_glow": broken}))
    print("RAN", json.dumps(sorted(ran)))
    print("TIMES", json.dumps(times))


def read(job: dict) -> None:
    from ready_file_snapshot import Snapshot

    gc.disable()  # as ready_file_snapshot.py: a snapshot is millions of small objects, and each full collection walks them all
    for source, target in job["files"].items():
        bpy.ops.wm.open_mainfile(filepath=source, load_ui=False)
        for obj in [obj for obj in bpy.data.objects if obj.get(NOTE) == "decal"]:
            bpy.data.objects.remove(obj)
        bpy.data.orphans_purge(do_recursive=True)
        with open(target, "w", encoding="utf-8") as handle:
            handle.write(json.dumps(plain_offsets(Snapshot().take())))  # json.dump writes piece by piece: 3 times slower


if __name__ == "__main__":
    task = json.loads(sys.argv[sys.argv.index("--") + 1])
    {"build": build, "read": read}[task["do"]](task)
