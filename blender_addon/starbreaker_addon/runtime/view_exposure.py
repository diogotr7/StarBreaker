"""The engine's auto exposure on an imported scene, set on the view only (WOR-1392).

Blender has no per-frame auto exposure. The game meters each frame it renders and
scales it by ``FrameState.exposure`` before the tone map
(``docs/game-tone-map-and-exposure.md``). Here the same rule runs once, on demand: render
the scene camera, read the linear scene light back from an EXR, meter it with the shared
``auto_exposure.py`` (the shader compare renders use the same function), and write the
result to Color Management:

- ``view_settings.exposure`` = ``log2(exposure)`` stops. Blender applies it to the scene
  light before the view transform, where the game applies ``FrameState.exposure``.
- ``view_transform`` = ``Standard`` (the game's ``ToSRGB``), ``look`` = ``None``. The game's
  ``HuePreservingShoulder`` is linear below 0.5 and has no built-in Blender view; above 0.5
  Standard clips where the game rolls off.

Materials, emission strengths and lights are never touched: they stay the exported values.
"""

from __future__ import annotations

import math
import tempfile
from pathlib import Path

import bpy
import numpy as np

from .auto_exposure import Metering, auto_exposure


def camera_fov_deg(scene: bpy.types.Scene) -> float:
    """Horizontal field of view of the scene camera, as rendered (sensor fit and aspect included)."""
    camera = scene.camera
    if camera is None or camera.data.type != "PERSP":
        raise RuntimeError("Meter Exposure needs a perspective scene camera")
    frame = camera.data.view_frame(scene=scene)
    half_width = max(abs(corner.x) for corner in frame)
    return math.degrees(2.0 * math.atan(half_width / abs(frame[0].z)))


def _render_linear(scene: bpy.types.Scene, directory: Path) -> np.ndarray:
    """Render the scene camera; return its linear scene light, (H, W, 3).

    An EXR saved from the Render Result is not view transformed, so the current exposure
    does not feed back into the metering. The output format is put back afterwards."""
    bpy.ops.render.render()
    settings = scene.render.image_settings
    saved = settings.file_format, settings.color_mode, settings.color_depth
    path = directory / "meter.exr"
    try:
        settings.file_format, settings.color_mode, settings.color_depth = "OPEN_EXR", "RGBA", "32"
        bpy.data.images["Render Result"].save_render(str(path), scene=scene)
    finally:
        settings.file_format, settings.color_mode, settings.color_depth = saved
    image = bpy.data.images.load(str(path))
    try:
        width, height = image.size
        rgba = np.empty(width * height * 4, dtype=np.float32)
        image.pixels.foreach_get(rgba)
    finally:
        bpy.data.images.remove(image)
    return rgba.reshape(height, width, 4)[..., :3]


def meter_scene(scene: bpy.types.Scene) -> Metering:
    """Render the scene camera once and meter it the way the engine does."""
    fov = camera_fov_deg(scene)
    with tempfile.TemporaryDirectory() as directory:
        return auto_exposure(_render_linear(scene, Path(directory)), fov)


def apply_view_exposure(scene: bpy.types.Scene, metering: Metering) -> float:
    """Set the metered exposure on the view; return it in stops."""
    view = scene.view_settings
    view.view_transform = "Standard"
    view.look = "None"
    view.exposure = math.log2(metering.exposure)
    return view.exposure
