"""The engine's auto exposure on an imported scene, set on the view only (WOR-1392).

Blender has no per-frame auto exposure. The game meters each frame it renders and
scales it by ``FrameState.exposure`` before the tone map
(``docs/game-tone-map-and-exposure.md``). Here the same rule runs once, on demand: render
the current view (the active 3D viewport, or the scene camera), read the linear scene light back from an EXR, meter it with the shared
``auto_exposure.py`` (the shader compare renders use the same function with the numbers of
game 4.10, the version of their pictures), and write the result to Color Management:

- ``view_settings.exposure`` = ``log2(exposure)`` stops. Blender applies it to the scene
  light before the view transform, where the game applies ``FrameState.exposure``.
- ``view_transform`` = ``Standard`` (the game's ``ToSRGB``), ``look`` = ``None``. The game's
  ``HuePreservingShoulder`` is linear below 0.5 and has no built-in Blender view; above 0.5
  Standard clips where the game rolls off.

The scene of a planet package has the display of the game in its compositor
(``docs/decomposed-export-contract.md``, "Display"). That display works out the exposure by the
same rule and follows the camera, so there the button turns it on and leaves the view at 0 stops:
the picture is not exposed twice. The meter takes the light on the ground from the display
(WOR-5018).

The meter render is small and cheap whatever the scene is set to (``meter_render``, WOR-2602):
at most ``METER_LONG_SIDE`` pixels on the long side, ``METER_SAMPLES`` samples with the GPU
denoiser, no compositor (the meter reads the light of the scene), persistent data so the
settle passes reuse one upload, and every viewport drawn by Cycles paused to Solid while it
runs, so the scene is never on the GPU twice. The metering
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

from .auto_exposure import ExposureParams, Metering, auto_exposure
from .constants import SCENE_ADAPTED_LUMINANCE_PROP, SCENE_MEAN_LOG_LUMINANCE_PROP
from .scene_values import set_scene_value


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


def meter_scene(scene: bpy.types.Scene, params: ExposureParams) -> Metering:
    """Render the scene camera once and meter it the way the engine does."""
    fov = camera_fov_deg(scene)
    display = _game_display(scene)
    light = display.inputs[LIGHT_ON_GROUND].default_value if display else None
    with tempfile.TemporaryDirectory() as directory:
        return auto_exposure(_render_linear(scene, Path(directory)), fov, params, light)


# The names in the compositor tree of a planet package (crates/starbreaker-nodes/src/display.rs).
LIGHT_ON_GROUND = "Light On Ground"
DISPLAY_SWITCH = "Game Display or AgX"


def _game_display(scene: bpy.types.Scene) -> bpy.types.Node | None:
    """The node with the display of the game in the compositor of a planet scene."""
    tree = scene.compositing_node_group
    return next((node for node in tree.nodes if LIGHT_ON_GROUND in node.inputs), None) if tree else None


def _show_game_display(scene: bpy.types.Scene) -> None:
    """Turn the display of the game on, for renders and in the 3D views that show ``scene``."""
    for node in scene.compositing_node_group.nodes:
        if node.label == DISPLAY_SWITCH:
            node.inputs["Switch"].default_value = True
    scene.render.use_compositing = True
    for space in _views(scene):
        space.shading.use_compositor = "ALWAYS"


def apply_view_exposure(scene: bpy.types.Scene, metering: Metering) -> bool:
    """Show ``scene`` with the exposure of the game. True: its own display of the game does that,
    so the view adds nothing. False: the metered exposure is on the view."""
    view = scene.view_settings
    view.view_transform = "Standard"
    view.look = "None"
    has_display = _game_display(scene) is not None
    if has_display:
        _show_game_display(scene)
    view.exposure = 0.0 if has_display else math.log2(metering.exposure)
    return has_display


def set_exposure_state(scene: bpy.types.Scene, adapted_luminance: float, mean_log_luminance: float) -> None:
    """Write the frame's ``ExposureState`` to the scene settings the translated graphs read."""
    set_scene_value(scene, SCENE_ADAPTED_LUMINANCE_PROP, adapted_luminance)
    set_scene_value(scene, SCENE_MEAN_LOG_LUMINANCE_PROP, mean_log_luminance)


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


def _views(scene: bpy.types.Scene | None = None):
    """Every 3D view space in every window, or only in the windows that show ``scene``."""
    wm = bpy.context.window_manager
    for window in wm.windows if wm is not None else ():
        if scene is not None and window.scene != scene:
            continue
        for area in window.screen.areas:
            if area.type == "VIEW_3D":
                yield from (space for space in area.spaces if space.type == "VIEW_3D")


@contextmanager
def meter_render(scene: bpy.types.Scene) -> Iterator[None]:
    """Bounded meter settings on ``scene`` for the ``with`` block; everything is put back.

    A Rendered viewport keeps its own copy of the scene on the GPU; setting it to Solid
    frees that copy (Blender stops a view's render engine when the shading leaves
    Rendered), so the meter render does not run out of GPU memory."""
    from .render_rule import apply_render_rule

    render, cycles = scene.render, scene.cycles
    saved = (render.resolution_percentage, render.use_persistent_data, render.use_compositing, cycles.samples,
             cycles.use_denoising, cycles.denoiser, cycles.denoising_use_gpu)
    paused = [space for space in _views() if space.shading.type == "RENDERED"]
    try:
        for space in paused:
            space.shading.type = "SOLID"
        render.resolution_percentage = meter_percentage(render.resolution_x, render.resolution_y)
        render.use_persistent_data = True
        render.use_compositing = False
        apply_render_rule(cycles, METER_SAMPLES)
        yield
    finally:
        (render.resolution_percentage, render.use_persistent_data, render.use_compositing, cycles.samples,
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


def settle_exposure_state(scene: bpy.types.Scene, params: ExposureParams = ExposureParams()) -> SettledExposure:
    """Meter the scene camera, set the exposure state from it, and repeat until it settles."""
    previous = None
    with meter_render(scene):
        for passes in range(1, SETTLE_PASSES + 1):
            metering = meter_scene(scene, params)
            set_exposure_state(scene, metering.adapted_luminance, metering.log_lum_avg)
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

