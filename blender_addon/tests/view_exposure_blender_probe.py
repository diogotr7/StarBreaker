"""Run in Blender: the add-on's Auto Exposure operator (WOR-1392), on a real render.

``blender -b --factory-startup --python view_exposure_blender_probe.py -- <result.json>
[<scene.blend> <camera.json> ...]``

Without ``scene.blend``: the factory scene (cube, light, camera), Cycles CPU, 96 x 54,
8 samples. With it: that scene, one row per camera file of the camera solve
(``scripts/shader_compare/camera_spec.py``), Cycles on the GPU when there is one, 960 x 540,
64 samples.

Each row starts from a view exposure of +5 stops and a non-Standard view transform, runs
``starbreaker.meter_exposure``, then meters a second render of its own with the shared
``auto_exposure`` (the compare tool's rule) and records both. It also records a digest of
every material node tree and every light before and after: metering must not touch them.

On the factory scene, a ``view`` row (WOR-2447) meters a 3D view built from the scene
camera (the viewport's lens, its matrix, the render size) with ``meter_view``: the
temporary camera must frame what the scene camera frames, give the same exposure, and
leave the scene camera and the data as they were.
"""

from __future__ import annotations

import hashlib
import json
import sys
import tempfile
from pathlib import Path
from types import SimpleNamespace

import bpy
import numpy as np

ADDON = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON))
sys.path.insert(0, str(ADDON / "scripts" / "shader_compare"))

import starbreaker_addon  # noqa: E402

starbreaker_addon.register()
from starbreaker_addon.runtime.auto_exposure import auto_exposure  # noqa: E402
from starbreaker_addon.runtime.view_exposure import (  # noqa: E402
    VIEW_ZOOM, camera_fov_deg, meter_view, view_as_scene_camera, view_frame)

args = sys.argv[sys.argv.index("--") + 1:]
result_path = Path(args[0])
blend, camera_files = (args[1], args[2:]) if len(args) > 1 else (None, [])


def _value(socket) -> object:
    value = getattr(socket, "default_value", None)
    try:
        return [round(float(v), 6) for v in value]
    except TypeError:
        return None if value is None else repr(value)


def digest() -> str:
    """Every material node, its inputs and links, and every light's power and colour."""
    rows = []
    for material in sorted(bpy.data.materials, key=lambda m: m.name):
        tree = material.node_tree
        if tree is None:
            continue
        for node in sorted(tree.nodes, key=lambda n: n.name):
            rows.append((material.name, node.name, node.bl_idname,
                         [(s.identifier, _value(s)) for s in node.inputs]))
        rows.extend(sorted((material.name, l.from_node.name, l.from_socket.identifier,
                            l.to_node.name, l.to_socket.identifier) for l in tree.links))
    for light in sorted(bpy.data.lights, key=lambda d: d.name):
        rows.append((light.name, light.type, round(light.energy, 6), list(light.color)))
    return hashlib.sha256(repr(rows).encode()).hexdigest()


def linear_render(scene: bpy.types.Scene, directory: Path) -> np.ndarray:
    bpy.ops.render.render()
    settings = scene.render.image_settings
    settings.file_format, settings.color_mode, settings.color_depth = "OPEN_EXR", "RGBA", "32"
    path = directory / "probe.exr"
    bpy.data.images["Render Result"].save_render(str(path), scene=scene)
    image = bpy.data.images.load(str(path))
    width, height = image.size
    rgba = np.empty(width * height * 4, dtype=np.float32)
    image.pixels.foreach_get(rgba)
    bpy.data.images.remove(image)
    return rgba.reshape(height, width, 4)[..., :3]


def row(scene: bpy.types.Scene, name: str) -> dict:
    scene.view_settings.view_transform = "AgX"
    scene.view_settings.exposure = 5.0
    before = digest()
    status = bpy.ops.starbreaker.meter_exposure()
    after = digest()
    with tempfile.TemporaryDirectory() as directory:
        metering = auto_exposure(linear_render(scene, Path(directory)), camera_fov_deg(scene))
    return {"shot": name, "status": sorted(status), "stops": scene.view_settings.exposure,
            "want_stops": float(np.log2(metering.exposure)), "metering": metering.as_dict(),
            "view_transform": scene.view_settings.view_transform, "look": scene.view_settings.look,
            "untouched": before == after}


def view_row(scene: bpy.types.Scene) -> dict:
    """Meter a 3D view that looks where the scene camera looks."""
    camera = scene.camera

    def space(perspective: str) -> SimpleNamespace:
        return SimpleNamespace(lens=camera.data.lens * VIEW_ZOOM, clip_start=camera.data.clip_start,
                               clip_end=camera.data.clip_end,
                               region_3d=SimpleNamespace(view_perspective=perspective,
                                                         view_matrix=camera.matrix_world.inverted()))

    region = SimpleNamespace(width=scene.render.resolution_x, height=scene.render.resolution_y)
    frame = view_frame(space("PERSP"), region)
    want_corners = [list(c) for c in camera.data.view_frame(scene=scene)]
    with view_as_scene_camera(scene, frame) as temporary:
        corners = [list(c) for c in temporary.data.view_frame(scene=scene)]
        moved = max(abs(a - b) for ra, rb in zip(temporary.matrix_world, camera.matrix_world)
                    for a, b in zip(ra, rb))
    counts = len(bpy.data.objects), len(bpy.data.cameras)
    settled = meter_view(scene, frame)
    return {"frame_error": max(abs(a - b) for ca, cb in zip(corners, want_corners) for a, b in zip(ca, cb)),
            "matrix_error": moved, "stops": float(np.log2(settled.metering.exposure)),
            "camera_view_meters_scene_camera": view_frame(space("CAMERA"), region) is None,
            "restored": scene.camera == camera and counts == (len(bpy.data.objects), len(bpy.data.cameras))
            and (scene.render.resolution_x, scene.render.resolution_y) == (region.width, region.height)}


scene = bpy.context.scene
rows = []
view = None
if blend is None:
    scene.render.engine = "CYCLES"
    scene.cycles.device = "CPU"
    scene.cycles.samples = 8
    scene.cycles.use_denoising = False  # a 96x54 metering of the factory scene: values, not a picture
    scene.render.resolution_x, scene.render.resolution_y = 96, 54
    scene.render.resolution_percentage = 100
    rows.append(row(scene, "factory"))
    view = view_row(scene)
else:
    bpy.ops.wm.open_mainfile(filepath=blend)
    from camera_spec import load_camera  # noqa: E402
    from render_shots import enable_gpu, make_camera  # noqa: E402
    from starbreaker_addon.runtime.render_rule import apply_render_rule  # noqa: E402

    scene = bpy.context.scene
    scene.render.engine = "CYCLES"
    scene.cycles.device = "CPU" if enable_gpu() == "CPU" else "GPU"
    apply_render_rule(scene.cycles, 64)  # as render_shots.py (WOR-1986); enable_gpu turned the GPU on
    scene.render.resolution_x, scene.render.resolution_y = 960, 540
    scene.render.resolution_percentage = 100
    for path in camera_files:
        shot = load_camera(Path(path))
        scene.camera = make_camera(scene, shot)
        result = row(scene, shot.name)
        result["solved_fov_deg"] = shot.fov_deg
        result["fov_deg"] = camera_fov_deg(scene)
        rows.append(result)

result_path.write_text(json.dumps({"blender": bpy.app.version_string, "scene": blend or "factory",
                                   "rows": rows, "view": view}, indent=2), encoding="utf-8")
