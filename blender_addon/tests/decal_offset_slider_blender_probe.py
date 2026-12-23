"""Headless Blender probe: the decal offset sliders of a small ship (WOR-3447).

Usage: ``blender -b --factory-startup --python decal_offset_slider_blender_probe.py -- <result.json>``.

Builds a package root with hull decals at 1 mm, an interior item, a limited copy at
0.3 mm and an object-container brush that uses a hull material file, as the exporter
writes them. Records the slider values and every modifier strength at the start, after
the interior slider moves, after the exterior slider moves, and after save and load.
"""

from __future__ import annotations

import json
import sys
import tempfile
from pathlib import Path
from types import SimpleNamespace

import bpy

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS.parent)]
import starbreaker_addon  # noqa: E402
from starbreaker_addon.runtime import package_ops  # noqa: E402
from starbreaker_addon.runtime.constants import (  # noqa: E402
    DECAL_OFFSET_MODIFIER_NAME,
    PROP_DECAL_OFFSET_EXTERNAL,
    PROP_DECAL_OFFSET_INTERNAL,
    PROP_MATERIAL_SIDECAR,
    PROP_PACKAGE_ROOT,
)

HULL = "Data/Objects/Spaceships/Ships/TEST/small/exterior/small_ext_TEX0.materials.json"
ITEM = "Data/Objects/Spaceships/Coolers/small_component/cool_TEX0.materials.json"
OBJECTS = {"hull": (HULL, 0.001), "cooler": (ITEM, 0.001), "copy": (ITEM, 0.0003), "brush": (HULL, 0.001)}


def state() -> dict:
    root = bpy.data.objects["root"]
    return {
        "sliders": [getattr(root, PROP_DECAL_OFFSET_EXTERNAL), getattr(root, PROP_DECAL_OFFSET_INTERNAL)],
        "strength": {name: bpy.data.objects[name].modifiers[0].strength for name in OBJECTS},
    }


def main() -> None:
    bpy.ops.wm.read_homefile(use_empty=True)
    starbreaker_addon.register()
    interior = SimpleNamespace(parent_entity_name="", name="cabin")
    package_ops._load_package_from_root = lambda _root: SimpleNamespace(scene=SimpleNamespace(interiors=[interior]))
    root = bpy.data.objects.new("root", None)
    root[PROP_PACKAGE_ROOT] = True
    anchor = bpy.data.objects.new("interior_cabin_000", None)  # the name the .blend writer gives it
    anchor.parent = root
    for obj in (root, anchor):
        bpy.context.scene.collection.objects.link(obj)
    for name, (sidecar, strength) in OBJECTS.items():
        obj = bpy.data.objects.new(name, bpy.data.meshes.new(name))
        obj[PROP_MATERIAL_SIDECAR] = sidecar
        obj.modifiers.new(DECAL_OFFSET_MODIFIER_NAME, "DISPLACE").strength = strength
        obj.parent = anchor if name == "brush" else root
        bpy.context.scene.collection.objects.link(obj)

    report = {"blender": bpy.app.version_string, "start": state()}
    setattr(root, PROP_DECAL_OFFSET_INTERNAL, 0.002)
    report["interior_moved"] = state()
    setattr(root, PROP_DECAL_OFFSET_EXTERNAL, 0.003)
    report["exterior_moved"] = state()
    with tempfile.TemporaryDirectory() as folder:
        path = str(Path(folder) / "saved.blend")
        bpy.ops.wm.save_as_mainfile(filepath=path)
        bpy.ops.wm.open_mainfile(filepath=path)
        report["reloaded"] = state()
    Path(sys.argv[sys.argv.index("--") + 1]).write_text(json.dumps(report), encoding="utf-8")


main()
