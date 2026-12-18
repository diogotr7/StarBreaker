"""Lighting settings: the system sky choice and the system star lamp (WOR-2463).

Registers the scene settings, their update callbacks and the panel rows. The
work is in ``runtime/system_sky.py``; this module only links it to the UI.
"""

from __future__ import annotations

import bpy
from bpy.props import BoolProperty, EnumProperty, FloatProperty, FloatVectorProperty

from .runtime.constants import (
    SCENE_STAR_DIRECTION_PROP,
    SCENE_STAR_LAMP_PROP,
    SCENE_STAR_STRENGTH_PROP,
    SCENE_SYSTEM_SKY_PROP,
)
from .runtime.system_sky import apply_system_sky, sync_star_lamp, system_sky_items, system_skies

# Blender keeps only the strings of a dynamic enum alive while Python holds them.
_ITEMS: list[tuple[str, str, str]] = []


def _package(context):
    from .ui import _selected_package  # ui imports this module

    return _selected_package(context)


def _sky_items(_scene, context):
    package = _package(context) if context is not None else None
    _ITEMS[:] = system_sky_items(package.export_root if package is not None else None)
    return _ITEMS


def _sky_update(scene, context):
    package = _package(context)
    if package is not None:
        apply_system_sky(context, package, getattr(scene, SCENE_SYSTEM_SKY_PROP))


def _zero_direction(scene) -> bool:
    return not any(getattr(scene, SCENE_STAR_DIRECTION_PROP))


def _star_update(scene, _context):
    enabled = getattr(scene, SCENE_STAR_LAMP_PROP)
    if enabled and _zero_direction(scene):
        return  # a zero vector has no direction: the panel shows the error, the lamp waits
    sync_star_lamp(
        scene,
        enabled,
        getattr(scene, SCENE_STAR_STRENGTH_PROP),
        tuple(getattr(scene, SCENE_STAR_DIRECTION_PROP)),
    )


def draw(layout, context, package) -> None:
    scene = context.scene
    skies = system_skies(package.export_root) if package is not None else None
    if skies is None:
        layout.label(text="System Sky: no Data/skyboxes.json (starbreaker skybox export)")
    else:
        layout.prop(scene, SCENE_SYSTEM_SKY_PROP, text="System Sky")
    layout.prop(scene, SCENE_STAR_LAMP_PROP, text="Star Lamp")
    if getattr(scene, SCENE_STAR_LAMP_PROP):
        layout.label(text="No star data in the skybox index yet: set it here", icon="INFO")
        layout.prop(scene, SCENE_STAR_STRENGTH_PROP, text="Strength")
        layout.prop(scene, SCENE_STAR_DIRECTION_PROP, text="Direction")
        if _zero_direction(scene):
            layout.label(text="Direction is zero: the lamp is not updated", icon="ERROR")


_PROPS = {
    SCENE_SYSTEM_SKY_PROP: lambda: EnumProperty(
        name="System Sky",
        description=(
            "The world background: the package's own world, or the sky of a star system "
            "from Data/skyboxes.json (systems whose sky baked)"
        ),
        items=_sky_items,
        update=_sky_update,
    ),
    SCENE_STAR_LAMP_PROP: lambda: BoolProperty(
        name="Star Lamp",
        description="A sun lamp for the system star",
        default=False,
        update=_star_update,
    ),
    SCENE_STAR_STRENGTH_PROP: lambda: FloatProperty(
        name="Star Strength",
        description="Sun lamp strength (irradiance, W/m²). No game data default yet",
        default=0.0,
        min=0.0,
        update=_star_update,
    ),
    SCENE_STAR_DIRECTION_PROP: lambda: FloatVectorProperty(
        name="Star Direction",
        description="The way the starlight travels, from the star toward the scene",
        subtype="DIRECTION",
        size=3,
        default=(0.0, 0.0, -1.0),
        update=_star_update,
    ),
}


def register() -> None:
    for name, make in _PROPS.items():
        setattr(bpy.types.Scene, name, make())


def unregister() -> None:
    for name in _PROPS:
        if hasattr(bpy.types.Scene, name):
            delattr(bpy.types.Scene, name)
