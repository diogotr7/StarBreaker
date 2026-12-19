"""Count relief POM faces by the material each one draws (WOR-1582, rewritten on WOR-1586).

A relief face is a face on a mesh slot whose mesh material is a relief host clone
(``relief_pom_host_material.RELIEF_POM_HOST_MODE``, WOR-1388) or a translated relief-only
POM decal drawn as the multiply overlay (``relief_pom_overlay.RELIEF_POM_MULTIPLY_MODE``,
WOR-1378). The material the object slot actually draws sorts it:

- ``on_clone``: the clone (relief drawn on its host).
- ``overlay``: the overlay (no translated host under it).
- ``plain_host``: anything else, e.g. the host itself after a repaint override. The relief
  is lost: the face renders flat (WOR-1549, WOR-1580). The done line is 0.

    blender -b <scene.blend> --python blender_addon/scripts/shader_compare/relief_probe.py -- <out.json>

Prints ``SC_RELIEF {...}``; writes the totals and the top plain-host objects.
"""

import json
import sys
from collections import Counter
from pathlib import Path

import bpy

CLONE_PROP, CLONE_MODE = "starbreaker_mesh_decal_variant_mode", "relief_pom_host_v1"
OVERLAY_PROP, OVERLAY_MODE = "starbreaker_mesh_decal_material_mode", "relief_pom_multiply_v1"


def kind(material) -> str | None:
    if material is None:
        return None
    if material.get(CLONE_PROP) == CLONE_MODE:
        return "clone"
    if material.get(OVERLAY_PROP) == OVERLAY_MODE:
        return "overlay"
    return None


def main() -> None:
    out = Path(sys.argv[sys.argv.index("--") + 1])
    totals = Counter()
    plain_by_object = Counter()
    objects = Counter()
    for obj in bpy.data.objects:
        if obj.type != "MESH" or obj.data is None:
            continue
        mesh_materials = list(obj.data.materials)
        relief_slots = {i: kind(m) for i, m in enumerate(mesh_materials) if kind(m)}
        if not relief_slots:
            continue
        faces = Counter(p.material_index for p in obj.data.polygons if p.material_index in relief_slots)
        for slot, count in faces.items():
            drawn = obj.material_slots[slot].material if slot < len(obj.material_slots) else None
            drawn_kind = kind(drawn)
            key = {"clone": "on_clone", "overlay": "overlay"}.get(drawn_kind, "plain_host")
            totals[key] += count
            objects[key] += 1
            if key == "plain_host":
                plain_by_object[obj.name] += count
    report = {"faces": {k: totals.get(k, 0) for k in ("on_clone", "plain_host", "overlay")},
              "object_slots": dict(objects),
              "plain_host_top": plain_by_object.most_common(10),
              "file": bpy.data.filepath}
    out.write_text(json.dumps(report, indent=1))
    print("SC_RELIEF " + json.dumps(report["faces"]))


if __name__ == "__main__":
    main()
