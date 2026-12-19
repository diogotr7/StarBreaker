"""The engine's auto exposure on an imported scene, set on the view only (WOR-1392).

Blender has no per-frame auto exposure. The game meters each frame it renders and
scales it by ``FrameState.exposure`` before the tone map
(``docs/game-tone-map-and-exposure.md``). Here the same rule runs once, on demand: render
the current view (the active 3D viewport, or the scene camera), read the linear scene light back from an EXR, meter it with the shared
``auto_exposure.py`` (the shader compare renders use the same function), and write the
result to Color Management:

- ``view_settings.exposure`` = ``log2(exposure)`` stops. Blender applies it to the scene
  light before the view transform, where the game applies ``FrameState.exposure``.
- ``view_transform`` = ``Standard`` (the game's ``ToSRGB``), ``look`` = ``None``. The game's
  ``HuePreservingShoulder`` is linear below 0.5 and has no built-in Blender view; above 0.5
  Standard clips where the game rolls off.

Choosing a System Sky meters the view the same way (``expose_view``, WOR-2591): a sky-only
view needs the game's +4 to +6.5 stops of auto exposure, which the sky strength (1.0, the
game's radiance) must not carry. Realistic and Game match alike.

The meter render is small and cheap whatever the scene is set to (``meter_render``, WOR-2602):
at most ``METER_LONG_SIDE`` pixels on the long side, ``METER_SAMPLES`` samples with the GPU
denoiser, persistent data so the settle passes reuse one upload, and every viewport drawn by
Cycles paused to Solid while it runs, so the scene is never on the GPU twice. The metering
is a mean over solid angle, so it does not depend on the pixel count.

Metering also sets the frame's exposure state on the scene (``settle_exposure_state``, WOR-1547):
the ``view`` inputs ``adapted_luminance`` and ``mean_log_luminance`` of the translated
graphs, through which a DBA_GLOBAL screen cancels the exposure as in the game. Materials,
emission strengths and lights are never touched: they stay the exported values.
"""

from __future__ import annotations

import math
import tempfile
from contextlib import contextmanager
from dataclasses import dataclass
from typing import Iterator
from pathlib import Path

import bpy
import numpy as np

from .auto_exposure import Metering, auto_exposure
from .constants import SCENE_ADAPTED_LUMINANCE_PROP, SCENE_MEAN_LOG_LUMINANCE_PROP


def camera_fov_deg(scene: bpy.types.Scene) -> float:
    """Horizontal field of view of the scene camera, as rendered (sensor fit and aspect included)."""
    camera = scene.camera
    if camera is None or camera.data.type != "PERSP":
        raise RuntimeError("Auto Exposure needs a perspective scene camera")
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


def set_exposure_state(scene: bpy.types.Scene, adapted_luminance: float, mean_log_luminance: float) -> None:
    """Write the frame's ``ExposureState`` to the scene settings the translated graphs read."""
    scene[SCENE_ADAPTED_LUMINANCE_PROP] = adapted_luminance
    scene[SCENE_MEAN_LOG_LUMINANCE_PROP] = mean_log_luminance


# The settle loop: a DBA_GLOBAL screen's light depends on the adapted luminance, and the
# metering sees that light. The game reaches the fixed point over frames (its time
# adaptation); here the scene is metered again until the adapted luminance moves less
# than SETTLE_STOPS, at most SETTLE_PASSES renders. When screens fill most of the frame
# the loop gain nears 1 and it may not settle in time: ``SettledExposure.settled`` says so.
# Host constants, not game data.
SETTLE_STOPS = 0.05
SETTLE_PASSES = 4

# The meter render (WOR-2602): a mean log luminance needs a small denoised image, not the
# scene's picture settings (an imported scene has 512 samples). Host constants, not game data.
METER_LONG_SIDE = 256
METER_SAMPLES = 16


def meter_percentage(width: int, height: int) -> int:
    """The resolution percentage that keeps the long side at most ``METER_LONG_SIDE``."""
    return min(100, 100 * METER_LONG_SIDE // max(width, height))


def _rendered_views():
    """Every 3D view space drawn by a render engine, in every window."""
    wm = bpy.context.window_manager
    for window in wm.windows if wm is not None else ():
        for area in window.screen.areas:
            if area.type == "VIEW_3D":
                for space in area.spaces:
                    if space.type == "VIEW_3D" and space.shading.type == "RENDERED":
                        yield space


@contextmanager
def meter_render(scene: bpy.types.Scene) -> Iterator[None]:
    """Bounded meter settings on ``scene`` for the ``with`` block; everything is put back.

    A Rendered viewport keeps its own copy of the scene on the GPU; setting it to Solid
    frees that copy (Blender stops a view's render engine when the shading leaves
    Rendered), so the meter render does not run out of GPU memory."""
    from .render_rule import apply_render_rule

    render, cycles = scene.render, scene.cycles
    saved = (render.resolution_percentage, render.use_persistent_data, cycles.samples,
             cycles.use_denoising, cycles.denoiser, cycles.denoising_use_gpu)
    paused = list(_rendered_views())
    try:
        for space in paused:
            space.shading.type = "SOLID"
        render.resolution_percentage = meter_percentage(render.resolution_x, render.resolution_y)
        render.use_persistent_data = True
        apply_render_rule(cycles, METER_SAMPLES)
        yield
    finally:
        (render.resolution_percentage, render.use_persistent_data, cycles.samples,
         cycles.use_denoising, cycles.denoiser, cycles.denoising_use_gpu) = saved
        for space in paused:
            space.shading.type = "RENDERED"


@dataclass(frozen=True)
class SettledExposure:
    """The last metering of the settle loop, the renders it took, and whether it settled."""

    metering: Metering
    passes: int
    settled: bool

    def as_dict(self) -> dict:
        return {"adapted_luminance": round(self.metering.adapted_luminance, 6), "passes": self.passes,
                "settled": self.settled, "prepass": self.metering.as_dict()}


def settle_exposure_state(scene: bpy.types.Scene) -> SettledExposure:
    """Meter the scene camera, set the exposure state from it, and repeat until it settles."""
    previous = None
    with meter_render(scene):
        for passes in range(1, SETTLE_PASSES + 1):
            metering = meter_scene(scene)
            set_exposure_state(scene, metering.adapted_luminance, metering.log_lum_metered)
            if previous is not None and abs(math.log2(metering.adapted_luminance / previous)) < SETTLE_STOPS:
                return SettledExposure(metering, passes, True)
            previous = metering.adapted_luminance
    return SettledExposure(metering, SETTLE_PASSES, False)


# Blender's 3D view draws a perspective view as a camera with the view's lens on a 36 mm
# sensor, auto fit, at twice the size (CAMERA_PARAM_ZOOM_INIT_PERSP in
# BKE_camera_params_from_view3d): the frame of a 36 mm camera with half the lens.
# Host constants of Blender, not game data.
VIEW_SENSOR_MM = 36.0
VIEW_ZOOM = 2.0


@dataclass(frozen=True)
class ViewFrame:
    """A perspective 3D view as plain values: what it sees and its size in pixels."""

    view_matrix: object  # mathutils.Matrix, world to view
    lens: float  # the 3D view's focal length, mm
    clip_start: float
    clip_end: float
    width: int
    height: int


def view_frame(space, region) -> ViewFrame | None:
    """The view to meter in a 3D viewport: ``None`` when it looks through the scene camera.

    ``space`` is a ``SpaceView3D``, ``region`` its ``WINDOW`` region."""
    region_3d = space.region_3d
    if region_3d.view_perspective == "CAMERA":
        return None
    if region_3d.view_perspective != "PERSP":
        raise RuntimeError("Auto Exposure needs a perspective view (the game camera is perspective)")
    return ViewFrame(region_3d.view_matrix.copy(), space.lens, space.clip_start, space.clip_end,
                     region.width, region.height)


@contextmanager
def view_as_scene_camera(scene: bpy.types.Scene, frame: ViewFrame) -> Iterator[bpy.types.Object]:
    """Make a camera that frames ``frame`` the scene camera, rendering at the view's size.

    The scene camera, the resolution and the data are put back afterwards."""
    data = bpy.data.cameras.new("StarBreaker Meter View")
    data.type = "PERSP"
    data.sensor_fit = "AUTO"
    data.sensor_width = VIEW_SENSOR_MM
    data.lens = frame.lens / VIEW_ZOOM
    data.clip_start, data.clip_end = frame.clip_start, frame.clip_end
    camera = bpy.data.objects.new(data.name, data)
    camera.matrix_world = frame.view_matrix.inverted()
    render = scene.render
    saved = scene.camera, render.resolution_x, render.resolution_y, render.pixel_aspect_x, render.pixel_aspect_y
    scene.collection.objects.link(camera)
    try:
        scene.camera = camera
        render.resolution_x, render.resolution_y = frame.width, frame.height
        render.pixel_aspect_x = render.pixel_aspect_y = 1.0
        yield camera
    finally:
        scene.camera, render.resolution_x, render.resolution_y, render.pixel_aspect_x, render.pixel_aspect_y = saved
        bpy.data.objects.remove(camera)
        bpy.data.cameras.remove(data)


def meter_view(scene: bpy.types.Scene, frame: ViewFrame | None) -> SettledExposure:
    """Settle the exposure state on ``frame``, or on the scene camera when it is ``None``."""
    if frame is None:
        return settle_exposure_state(scene)
    with view_as_scene_camera(scene, frame):
        return settle_exposure_state(scene)


def screen_view(context: bpy.types.Context):
    """The 3D viewport to meter: the context's own, else the first in the screen.

    Returns ``(space, region)`` (a ``SpaceView3D`` and its ``WINDOW`` region), or
    ``(None, None)`` when the screen has no 3D viewport (a background run)."""
    areas = [context.area] if context.area is not None else []
    if context.screen is not None:
        areas += list(context.screen.areas)
    for area in areas:
        if area.type == "VIEW_3D":
            region = next((r for r in area.regions if r.type == "WINDOW"), None)
            if region is not None:
                return area.spaces.active, region
    return None, None


def expose_view(context: bpy.types.Context) -> SettledExposure | None:
    """Meter the 3D viewport (or the scene camera without one) and set the view exposure.

    ``None`` when there is nothing to meter: no perspective viewport and no scene camera."""
    scene = context.scene
    space, region = screen_view(context)
    frame = None
    if space is not None and space.region_3d.view_perspective == "PERSP":
        frame = view_frame(space, region)
    elif scene.camera is None:
        return None
    settled = meter_view(scene, frame)
    apply_view_exposure(scene, settled.metering)
    return settled
