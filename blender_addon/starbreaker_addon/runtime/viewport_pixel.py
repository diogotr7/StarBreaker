"""Supply the active rendered viewport projection to the UV pixel drivers.

Drivers share a scene's shader groups. When several regions show that scene,
use the rendered region whose view last changed. Final renders use their own
camera drivers. Keep viewport measurements out of saved scenes.
"""

from __future__ import annotations

import bpy
from bpy.app.handlers import persistent

from .constants import SCENE_VIEWPORT_PIXEL_PROP

# (perspective X, orthographic X, perspective Y, orthographic Y)
_EMPTY = (0.0, 0.0, 0.0, 0.0)
_footprints = {}
_views = {}
_active_regions = {}
_rendering = set()


def _footprint(matrix, width, height, perspective):
    # NDC spans two units across the viewport. The window matrix maps X and Y
    # to that range per unit of Z in perspective, or directly in orthographic.
    x = 2.0 / (width * abs(matrix[0][0]))
    y = 2.0 / (height * abs(matrix[1][1]))
    return (x, 0.0, y, 0.0) if perspective else (0.0, x, 0.0, y)


def _get_footprint(scene):
    return _footprints.get(scene.original.as_pointer(), _EMPTY)


def _set_footprint(scene, footprint):
    if _get_footprint(scene) == footprint:
        return
    scene_id = scene.as_pointer()
    if footprint == _EMPTY:
        _footprints.pop(scene_id, None)
    else:
        _footprints[scene_id] = footprint
    scene.update_tag()


def _update():
    context = bpy.context
    views = {}
    by_scene = {}
    for window in context.window_manager.windows:
        scene = window.scene
        scene_id = scene.as_pointer()
        if scene_id in _rendering:
            continue
        candidates = by_scene.setdefault(scene_id, {})
        for area in window.screen.areas:
            if area.type != "VIEW_3D" or area.spaces.active.shading.type != "RENDERED":
                continue
            for region in area.regions:
                if region.type != "WINDOW" or not region.width or not region.height:
                    continue
                with context.temp_override(window=window, area=area, region=region):
                    view = context.region_data
                    if view is None or not view.window_matrix[0][0] or not view.window_matrix[1][1]:
                        continue
                    # Projected camera views for panoramic lenses have no
                    # single linear step. The camera drivers handle those.
                    space = area.spaces.active
                    camera = space.camera if space.use_local_camera else scene.camera
                    if (view.view_perspective == "CAMERA" and camera and camera.type == "CAMERA"
                            and camera.data.type not in {"PERSP", "ORTHO"}):
                        continue
                    key = region.as_pointer()
                    footprint = _footprint(view.window_matrix, region.width, region.height, view.is_perspective)
                    candidates[key] = footprint
                    views[key] = (footprint, view.view_matrix.copy())
    for scene in bpy.data.scenes:
        scene_id = scene.as_pointer()
        if scene_id in _rendering:
            continue
        candidates = by_scene.get(scene_id)
        if not candidates:
            _active_regions.pop(scene_id, None)
            _set_footprint(scene, _EMPTY)
            continue
        active = _active_regions.get(scene_id)
        for key in candidates:
            if _views.get(key) != views[key]:
                active = key
        if active not in candidates:
            active = next(iter(candidates))
        _active_regions[scene_id] = active
        _set_footprint(scene, candidates[active])
    _views.clear()
    _views.update(views)
    return 0.1


@persistent
def _render_init(scene):
    _rendering.add(scene.as_pointer())
    _set_footprint(scene, _EMPTY)


@persistent
def _render_end(scene):
    _rendering.discard(scene.as_pointer())


@persistent
def _load_pre(_dummy):
    _views.clear()
    _active_regions.clear()
    _footprints.clear()
    _rendering.clear()


_HANDLERS = (
    (bpy.app.handlers.render_init, _render_init),
    (bpy.app.handlers.render_complete, _render_end),
    (bpy.app.handlers.render_cancel, _render_end),
    (bpy.app.handlers.load_pre, _load_pre),
)


def register():
    setattr(bpy.types.Scene, SCENE_VIEWPORT_PIXEL_PROP, bpy.props.FloatVectorProperty(size=4, get=_get_footprint))
    for handlers, callback in _HANDLERS:
        handlers.append(callback)
    if not bpy.app.background:
        bpy.app.timers.register(_update, persistent=True)


def unregister():
    if bpy.app.timers.is_registered(_update):
        bpy.app.timers.unregister(_update)
    for handlers, callback in _HANDLERS:
        handlers.remove(callback)
    for scene in bpy.data.scenes:
        _set_footprint(scene, _EMPTY)
    _load_pre(None)
    delattr(bpy.types.Scene, SCENE_VIEWPORT_PIXEL_PROP)
