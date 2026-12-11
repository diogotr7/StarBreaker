"""Run in Blender: many projectors on one receiver material stay within the Cycles shader stack.

``blender -b --factory-startup --python projected_decal_limit_blender_probe.py -- <result.json>``

A synthetic package (the helpers of ``projected_decal_blender_probe.py``) has one interior
with ``COUNT`` projectors, all of whose boxes cross one plane. Every projector chained into
one material holds values on the Cycles SVM stack (255 slots), so past a count the shader
does not compile and renders black (WOR-1623: the hangar walls). The probe composes them,
checks that the material holds at most ``PROJECTOR_COMPOSE_LIMIT`` and that the others are
noted on their Empties and counted in the report, and renders the lit plane: it must not be
black. ``test_projected_decal_blender.py`` runs this file and also fails on a Cycles
"out of SVM stack space" line in Blender's output.
"""

from __future__ import annotations

import json
import sys
import tempfile
from pathlib import Path

import bpy
from mathutils import Matrix, Vector

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS.parent), str(TESTS)]

import projected_decal_blender_probe as probe  # noqa: E402
import starbreaker_addon  # noqa: E402
from starbreaker_addon.manifest import PackageBundle  # noqa: E402
from starbreaker_addon.runtime import constants  # noqa: E402
from starbreaker_addon.runtime.constants import (  # noqa: E402
    PROP_PACKAGE_ROOT, PROP_PROJECTOR_ID, PROP_PROJECTOR_RECEIVER_NOTES, PROP_PROJECTOR_RECEIVERS,
    PROP_PROJECTOR_REPORT, PROP_SCENE_PATH,
)
from starbreaker_addon.runtime.importer import PackageImporter  # noqa: E402

#: Well past the count that overflows the stack with this receiver (about 40-60 composes).
COUNT = 80
NOTE = "projector_receiver_compose_limit"


def write_package(root: Path) -> Path:
    for name, rgba in probe.TEXELS.items():
        probe.write_png(root / "Data" / "Textures" / f"{name}.png", rgba)
    for name, payload in (("a", probe.sidecar("a_diff", "a_ddna", "%NORMAL_MAP", (0, 0, 0))),
                          ("b", probe.sidecar("b_diff", "b_ddna", "%NORMAL_MAP", (3, 1, 1)))):
        path = root / "Data" / "Materials" / f"{name}_TEX0.materials.json"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(payload), encoding="utf-8")
    # Boxes of half size 0.3 centred on the plane (scene origin), spread a little in X.
    projectors = [probe.projector(136 * (i + 1), (0.01 * i - 0.4, 0.0, 0.0), [0.0, 0.0, 0.0, 1.0], 0.3, "ab"[i % 2])
                  for i in range(COUNT)]
    scene = {"version": 2, "package_rule": {"package_dir": "Packages/limit"}, "root_entity": {"entity_name": "limit"},
             "interiors": [{"name": "room", "container_transform": probe.rows(Matrix.Identity(4)), "placements": [],
                            "lights": [], "projectors": projectors}]}
    path = root / "Packages" / "limit" / "scene.json"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(scene), encoding="utf-8")
    for name in ("palettes", "liveries"):
        (path.parent / f"{name}.json").write_text(json.dumps({name: []}), encoding="utf-8")
    return path


def main(result_path: str) -> None:
    bpy.ops.wm.read_factory_settings(use_empty=True)
    starbreaker_addon.register()
    scene = bpy.context.scene
    scene.render.engine = "CYCLES"
    scene.cycles.device, scene.cycles.samples, scene.cycles.use_denoising = "CPU", 4, False
    scene.render.resolution_x = scene.render.resolution_y = 4
    scene.render.image_settings.file_format, scene.render.image_settings.color_depth = "OPEN_EXR", "32"
    camera = bpy.data.objects.new("camera", bpy.data.cameras.new("camera"))
    camera.location, camera.data.lens = (0.0, 0.0, 3.0), 200.0  # looks down at the plane centre
    scene.collection.objects.link(camera)
    scene.camera = camera
    sun = bpy.data.objects.new("sun", bpy.data.lights.new("sun", "SUN"))
    scene.collection.objects.link(sun)

    directory = tempfile.TemporaryDirectory(dir=bpy.app.tempdir or None)
    scene_path = write_package(Path(directory.name))
    package = PackageBundle.load(scene_path)
    package_root = bpy.data.objects.new("StarBreaker limit", None)
    package_root[PROP_PACKAGE_ROOT] = True
    package_root[PROP_SCENE_PATH] = str(scene_path)
    scene.collection.objects.link(package_root)
    anchor = bpy.data.objects.new("interior_room_000", None)
    anchor.parent = package_root
    scene.collection.objects.link(anchor)
    shared = probe.receiver_material("Receiver Translated")
    probe.add_mesh("plane", "Plane", Vector((0.0, 0.0, 0.0)), shared, package_root, size=4.0)
    bpy.context.view_layer.update()

    importer = PackageImporter(bpy.context, package, package_root=package_root, create_template_collection=False)
    importer.apply_projected_decals(package_root)
    checks = []

    def check(name: str, ok: bool, detail: object = "") -> None:
        checks.append({"name": name, "ok": bool(ok), "detail": str(detail)})

    limit = getattr(constants, "PROJECTOR_COMPOSE_LIMIT", None)
    composes = [n for n in shared.node_tree.nodes if n.get("starbreaker_projector_role") == "compose"]
    check("a compose limit is defined", isinstance(limit, int) and 0 < limit < COUNT, limit)
    check("the material holds the limit", limit is not None and len(composes) == limit, len(composes))
    empties = sorted((o for o in package_root.children_recursive if o.get(PROP_PROJECTOR_ID)),
                     key=lambda e: json.loads(e["starbreaker_projector_source"])["record_offset"])
    check("one empty per projector", len(empties) == COUNT, len(empties))
    noted = [e for e in empties if {"reason": NOTE, "material": shared.name} in json.loads(e[PROP_PROJECTOR_RECEIVER_NOTES])]
    received = [e for e in empties if json.loads(e[PROP_PROJECTOR_RECEIVERS])]
    check("projectors past the limit are noted", limit is not None and len(noted) == COUNT - limit, len(noted))
    check("the first ones in scene.json order compose", limit is not None and received == empties[:limit],
          [e.name for e in received[:3]])
    check("noted projectors are not receivers of the material", not set(e.name for e in noted) & set(e.name for e in received))
    report = json.loads(package_root[PROP_PROJECTOR_REPORT])
    check("report counts the projectors past the limit", report.get("receiver_notes", {}).get(NOTE) == COUNT - (limit or 0),
          report.get("receiver_notes"))

    importer.apply_projected_decals(package_root)
    again = [n for n in shared.node_tree.nodes if n.get("starbreaker_projector_role") == "compose"]
    check("a repeat run keeps the same chain", len(again) == len(composes), len(again))

    path = str(Path(bpy.app.tempdir) / "projected_limit.exr")
    scene.render.filepath = path
    bpy.ops.render.render(write_still=True)
    image = bpy.data.images.load(path, check_existing=False)
    pixels = list(image.pixels)
    brightest = max(max(pixels[i:i + 3]) for i in range(0, len(pixels), 4))
    check("the lit receiver is not black", brightest > 0.01, brightest)
    Path(result_path).write_text(json.dumps({"blender": bpy.app.version_string, "checks": checks}), encoding="utf-8")
    directory.cleanup()


if __name__ == "__main__":
    main(sys.argv[sys.argv.index("--") + 1])
