"""Run in Blender: many projectors on one receiver material all draw (WOR-1630).

``blender -b --factory-startup --python projected_decal_limit_blender_probe.py -- <result.json>``

A synthetic package (the helpers of ``projected_decal_blender_probe.py``) has one interior
with ``GRID`` projectors in separate boxes and ``STACK`` projectors in one box, all on one
plane with one shared material. Chained into that material they overflowed the Cycles shader
stack and rendered black (WOR-1623). Each projector now draws on its own decal mesh, so all of
them draw; only a decal material whose overlapping chain passes ``PROJECTOR_COMPOSE_LIMIT``
leaves the earliest ones out (noted). The probe renders the top of the stack: it must not be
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
    PROP_DECAL_PROJECTOR, PROP_PACKAGE_ROOT, PROP_PROJECTOR_ID, PROP_PROJECTOR_RECEIVER_NOTES, PROP_PROJECTOR_RECEIVERS,
    PROP_PROJECTOR_REPORT, PROP_SCENE_PATH,
)
from starbreaker_addon.runtime.importer import PackageImporter  # noqa: E402

#: Separate boxes on the plane, and boxes stacked at its centre (well past the chain limit).
GRID, STACK = 60, 20
NOTE = "projector_overlap_compose_limit"


def write_package(root: Path) -> Path:
    for name, rgba in probe.TEXELS.items():
        probe.write_png(root / "Data" / "Textures" / f"{name}.png", rgba)
    for name, payload in (("a", probe.sidecar("a_diff", "a_ddna", "%NORMAL_MAP", (0, 0, 0))),
                          ("b", probe.sidecar("b_diff", "b_ddna", "%NORMAL_MAP", (3, 1, 1)))):
        path = root / "Data" / "Materials" / f"{name}_TEX0.materials.json"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(payload), encoding="utf-8")
    # Half size 0.12, 0.35 and 0.3 apart (a 10 x 6 grid) on the 4 m plane, clear of the stack (half 0.3).
    # scene.json is Y up: the plane (Blender XY) is scene XZ.
    grid = [(0.35 * (i % 10) - 1.6, 0.0, 0.3 * (i // 10) + 0.3) for i in range(GRID)]
    places = grid + [(0.0, 0.0, -0.8)] * STACK
    projectors = [probe.projector(136 * (i + 1), place, [0.0, 0.0, 0.0, 1.0], 0.12 if i < GRID else 0.3, "ab"[i % 2])
                  for i, place in enumerate(places)]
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
    camera.data.lens = 200.0  # looks down at the top of the stack (placed below)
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

    limit = constants.PROJECTOR_COMPOSE_LIMIT
    count = GRID + STACK

    def decals() -> list:
        return [o for o in package_root.children_recursive if o.get(PROP_DECAL_PROJECTOR)]

    check("the shared material composes nothing", not any(n.get("starbreaker_projector") for n in shared.node_tree.nodes))
    empties = sorted((o for o in package_root.children_recursive if o.get(PROP_PROJECTOR_ID)),
                     key=lambda e: json.loads(e["starbreaker_projector_source"])["record_offset"])
    check("one empty per projector", len(empties) == count, len(empties))
    drawn = sorted(o[PROP_DECAL_PROJECTOR] for o in decals())
    check("every projector draws on one decal mesh", drawn == sorted(e[PROP_PROJECTOR_ID] for e in empties), len(drawn))
    received = [e for e in empties if [r["object"] for r in json.loads(e[PROP_PROJECTOR_RECEIVERS])] == ["Plane"]]
    check("every projector lists the plane as its receiver", len(received) == count, len(received))
    noted = [e for e in empties if any(n["reason"] == NOTE for n in json.loads(e[PROP_PROJECTOR_RECEIVER_NOTES]))]
    check("only stacked projectors past the limit are noted", noted == empties[GRID + limit:], [e.name for e in noted])
    chains = {o[PROP_DECAL_PROJECTOR]: len(probe.chain_keys(o.data.materials[0])) for o in decals()}
    check("a separate box composes itself only", all(chains[e[PROP_PROJECTOR_ID]] == 1 for e in empties[:GRID]))
    check("a stacked box composes the boxes under it, up to the limit",
          [chains[e[PROP_PROJECTOR_ID]] for e in empties[GRID:]] == [min(i + 1, limit) for i in range(STACK)],
          [chains[e[PROP_PROJECTOR_ID]] for e in empties[GRID:]])
    report = json.loads(package_root[PROP_PROJECTOR_REPORT])
    check("report counts every decal mesh and the cut chains", (report.get("decal_meshes"), report["receiver_notes"].get(NOTE))
          == (count, STACK - limit), report)
    before = (len(decals()), len(bpy.data.materials), len(bpy.data.meshes), len(bpy.data.node_groups))
    importer.apply_projected_decals(package_root)
    after = (len(decals()), len(bpy.data.materials), len(bpy.data.meshes), len(bpy.data.node_groups))
    check("a repeat run builds the same and leaks nothing", after == before, (after, before))

    camera.location = empties[-1].matrix_world.translation + Vector((0.0, 0.0, 3.0))
    path = str(Path(bpy.app.tempdir) / "projected_limit.exr")
    scene.render.filepath = path
    bpy.ops.render.render(write_still=True)
    image = bpy.data.images.load(path, check_existing=False)
    pixels = list(image.pixels)
    brightest = max(max(pixels[i:i + 3]) for i in range(0, len(pixels), 4))
    check("the top of the stack is not black", brightest > 0.01, brightest)
    Path(result_path).write_text(json.dumps({"blender": bpy.app.version_string, "checks": checks}), encoding="utf-8")
    directory.cleanup()


if __name__ == "__main__":
    main(sys.argv[sys.argv.index("--") + 1])
