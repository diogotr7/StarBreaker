"""Record the fields of a new camera, a new sun lamp and their objects for ``starbreaker-nodes``.

Run it with Blender 5.1; it writes ``crates/starbreaker-nodes/data/view_objects.json``:

    blender -b --factory-startup --python-exit-code 1 --python blender_addon/scripts/view_object_data.py
"""

from __future__ import annotations

import json
import sys
import tempfile
from pathlib import Path
from typing import Any

import bpy

sys.path.insert(0, str(Path(__file__).resolve().parent))
from blend_dna import BlendFile, Struct  # noqa: E402

TARGET = Path(__file__).resolve().parents[2] / "crates/starbreaker-nodes/data/view_objects.json"


def _set_fields(value: Any) -> Any:
    """``value`` without its pointers and without the fields that are 0."""
    if isinstance(value, dict):
        if "pointer_to" in value:
            return None
        return {key: item for key, field in value.items() if (item := _set_fields(field)) is not None} or None
    return value if (any(value) if isinstance(value, list) else value) else None


def _fields(block: Struct) -> dict[str, Any]:
    return {key: item for key, field in block.plain().items() if key != "id" and (item := _set_fields(field)) is not None}


camera = bpy.data.objects.new("camera", bpy.data.cameras.new("camera"))
light = bpy.data.objects.new("light", bpy.data.lights.new("light", "SUN"))
with tempfile.TemporaryDirectory() as folder:
    path = Path(folder) / "new.blend"
    bpy.data.libraries.write(str(path), {camera, light}, compress=False)
    file = BlendFile(path)
    camera_object, light_object = (_fields(block) for block in file.blocks("OB"))
    record = {
        "blender": list(bpy.app.version[:2]),
        "camera": _fields(file.blocks("CA")[0]),
        "camera_object": camera_object,
        "light": _fields(file.blocks("LA")[0]),
        "light_object": light_object,
    }
TARGET.write_text(json.dumps(record, indent=1) + "\n")
