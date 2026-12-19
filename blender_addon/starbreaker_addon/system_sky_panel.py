"""Lighting settings: the system sky choice and the system star lamp (WOR-2463).

Registers the scene settings, their update callbacks and the panel rows. The
work is in ``runtime/system_sky.py``; this module only links it to the UI.
An export folder without ``Data/skyboxes.json`` shows the Export System Skies
button (``skybox_export.py``, WOR-2494). Choosing a system sets the star lamp's
colour and strength to that system star's game data; the direction stays the
user's setting. It then meters the view with the game's auto exposure (WOR-2591,
``runtime/view_exposure.expose_view``): the sky keeps the game's radiance and the
exposure brings it to the game's brightness. A direction change waits until the
drag of the direction ball stops (WOR-2600).
"""

from __future__ import annotations

import bpy
from bpy.props import BoolProperty, EnumProperty, FloatProperty, FloatVectorProperty

from . import skybox_export
from .runtime.constants import (
    SCENE_STAR_COLOR_PROP,
    SCENE_STAR_DIRECTION_PROP,
    SCENE_STAR_LAMP_PROP,
    SCENE_STAR_STRENGTH_PROP,
    SCENE_SYSTEM_SKY_PROP,
)
from .runtime.system_sky import (
    PACKAGE_WORLD,
    apply_system_sky,
    settle_star_direction,
    sync_star_lamp,
    system_sky_items,
    system_skies,
    system_star,
)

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
    if package is None:
        return
    system = getattr(scene, SCENE_SYSTEM_SKY_PROP)
    apply_system_sky(context, package, system)
    star = system_star(package.export_root, system)
    if star is not None:
        # The game-data defaults of the lamp; each set runs _star_update.
        setattr(scene, SCENE_STAR_COLOR_PROP, star.color)
        setattr(scene, SCENE_STAR_STRENGTH_PROP, star.lamp_strength)
    if system != PACKAGE_WORLD:
        _expose(context)


def _expose(context) -> None:
    from .runtime.view_exposure import expose_view  # numpy; loaded on first use

    try:
        settled = expose_view(context)
    except RuntimeError as exc:  # an orthographic view or camera: the panel choice still stands
        print(f"StarBreaker: System Sky auto exposure skipped: {exc}")
        return
    if settled is None:
        print("StarBreaker: System Sky auto exposure needs a perspective 3D view or a scene camera")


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
        tuple(getattr(scene, SCENE_STAR_COLOR_PROP)),
    )


def _direction_update(scene, _context):
    # One update per drag step, and each lamp change restarts the render: apply on drag end.
    settle_star_direction(scene, lambda settled: _star_update(settled, None))


def draw(layout, context, package) -> None:
    scene = context.scene
    skies = system_skies(package.export_root) if package is not None else None
    export = skybox_export.STARBREAKER_OT_export_system_skies.bl_idname
    if skies is None:
        layout.label(text="No system skies in this export folder yet", icon="INFO")
        layout.operator(export, text="Export System Skies", icon="WORLD")
    else:
        row = layout.row(align=True)
        row.prop(scene, SCENE_SYSTEM_SKY_PROP, text="System Sky")
        row.operator(export, text="", icon="FILE_REFRESH")
    layout.prop(scene, SCENE_STAR_LAMP_PROP, text="Star Lamp")
    if getattr(scene, SCENE_STAR_LAMP_PROP):
        if skies is None:
            layout.label(text="Export System Skies for the star's game-data light", icon="INFO")
        elif getattr(scene, SCENE_SYSTEM_SKY_PROP) == PACKAGE_WORLD:
            layout.label(text="Choose a System Sky for the star's game-data light", icon="INFO")
        layout.prop(scene, SCENE_STAR_STRENGTH_PROP, text="Strength")
        layout.prop(scene, SCENE_STAR_COLOR_PROP, text="Color")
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
        description=(
            "Sun lamp strength (irradiance, W/m²). Choosing a System Sky sets it from the "
            "system star's game data (pi x the star's first intensity)"
        ),
        default=0.0,
        min=0.0,
        update=_star_update,
    ),
    SCENE_STAR_COLOR_PROP: lambda: FloatVectorProperty(
        name="Star Color",
        description="Sun lamp colour. Choosing a System Sky sets it from the system star's game data",
        subtype="COLOR",
        size=3,
        min=0.0,
        default=(1.0, 1.0, 1.0),  # Blender's own lamp colour until a system is chosen
        update=_star_update,
    ),
    SCENE_STAR_DIRECTION_PROP: lambda: FloatVectorProperty(
        name="Star Direction",
        description="Where the star is: the lit side of the ball is the lit side of the ship "
        "(top: +Z, front: +X, right: +Y)",
        subtype="DIRECTION",
        size=3,
        default=(0.0, 1.0, 0.0),  # ball lit from the top: the star overhead
        update=_direction_update,
    ),
}


def register() -> None:
    skybox_export.register()
    for name, make in _PROPS.items():
        setattr(bpy.types.Scene, name, make())


def unregister() -> None:
    for name in _PROPS:
        if hasattr(bpy.types.Scene, name):
            delattr(bpy.types.Scene, name)
    skybox_export.unregister()
