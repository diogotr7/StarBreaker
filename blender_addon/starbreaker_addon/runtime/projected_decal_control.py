"""The Projected Decals control (WOR-3918): it shows and hides the decal objects at once, and builds nothing.

Off hides each decal object with ``hide_viewport`` and ``hide_render`` and keeps the two old values on it
(``PROP_DECALS_OFF``: [viewport, render]); on puts them back. So a decal that the active paint, the user or the
stowed gear hides stays hidden. While the control is off, whatever else shows or hides an object must change the kept
values and not the flags: ``is_hidden`` and ``set_hidden``, and ``paint_table._set_hidden`` for a paint change.
The control is of the scene, so it goes over every decal object of the file. ``importer/projected_decals.py`` calls
it for new decals, and ``package_ops`` after a load.
"""

from __future__ import annotations

from typing import Any

from .constants import (
    PROP_DECAL_PROJECTOR,
    PROP_DECALS_OFF,
    SCENE_PROJECTED_DECALS_DEFAULT,
    SCENE_PROJECTED_DECALS_PROP,
)


def sync_projected_decals(scene: Any) -> int:
    """Show or hide the decal objects as the control of ``scene`` says (no scene: nothing renders); the number of
    objects that changed."""
    if scene is None:
        return 0
    import bpy

    is_on = bool(getattr(scene, SCENE_PROJECTED_DECALS_PROP, SCENE_PROJECTED_DECALS_DEFAULT))
    changed = 0
    for obj in bpy.data.objects:
        if obj.library is not None or PROP_DECAL_PROJECTOR not in obj or (PROP_DECALS_OFF in obj) != is_on:
            continue
        if is_on:
            obj.hide_viewport, obj.hide_render = (bool(value) for value in obj[PROP_DECALS_OFF])
            del obj[PROP_DECALS_OFF]
        else:
            obj[PROP_DECALS_OFF] = [int(obj.hide_viewport), int(obj.hide_render)]
            obj.hide_viewport = obj.hide_render = True
        changed += 1
    return changed


def is_hidden(obj: Any) -> bool:
    """Hidden from the render by something else than the control."""
    kept = obj.get(PROP_DECALS_OFF)
    return bool(obj.hide_render if kept is None else kept[1])


def set_hidden(obj: Any, hide: bool) -> None:
    """Hide or show the object; one that the control hides only when the control is on again."""
    if obj.get(PROP_DECALS_OFF) is None:
        obj.hide_viewport = obj.hide_render = hide
    else:
        obj[PROP_DECALS_OFF] = [int(hide)] * 2
