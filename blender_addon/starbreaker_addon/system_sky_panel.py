"""Lighting settings: the system sky choice and the system star lamp (WOR-2463).

Registers the scene settings, their update callbacks and the panel rows. The
work is in ``runtime/system_sky.py``; this module only links it to the UI.
An export folder without ``Data/skyboxes.json`` shows the Export System Skies
button (``skybox_export.py``, WOR-2494). Choosing a system sets the star lamp's
colour and strength to that system star's game data; the direction stays the
user's setting. A system choice leaves the Colour Management exposure alone (the
Auto Exposure button is its own action) and, when the scene has no sun lamp of its
own, turns the Star Lamp on (WOR-2621; WOR-2591 ran auto exposure here). A
direction change waits until the drag of the direction ball stops (WOR-2600).
The Fill Light (WOR-2622,
``runtime/fill_light.py``) is a disc in the world nodes with the same direction
ball; a System Sky change puts it into the new world.
"""

from __future__ import annotations

import bpy
from bpy.props import BoolProperty, EnumProperty, FloatProperty, FloatVectorProperty

from . import skybox_export
from .runtime.constants import (
    SCENE_FILL_COLOR_PROP,
    SCENE_FILL_DIRECTION_PROP,
    SCENE_FILL_LIGHT_PROP,
    SCENE_FILL_STRENGTH_PROP,
    SCENE_STAR_COLOR_PROP,
    SCENE_STAR_DIRECTION_PROP,
    SCENE_STAR_LAMP_PROP,
    SCENE_STAR_STRENGTH_PROP,
    SCENE_SYSTEM_SKY_PROP,
)
from .runtime.fill_light import sync_fill_light
from .runtime.system_sky import (
    PACKAGE_WORLD,
    apply_system_sky,
    scene_has_sun,
    settle_direction,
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
    _fill_update(scene, context)  # the new world has no disc yet
    star = system_star(package.export_root, system)
    if star is not None:
        # The game-data defaults of the lamp; each set runs _star_update.
        setattr(scene, SCENE_STAR_COLOR_PROP, star.color)
        setattr(scene, SCENE_STAR_STRENGTH_PROP, star.lamp_strength)
    if system != PACKAGE_WORLD and not scene_has_sun(scene):
        setattr(scene, SCENE_STAR_LAMP_PROP, True)  # runs _star_update: the sky alone lights nothing


def _zero_direction(scene, prop=SCENE_STAR_DIRECTION_PROP) -> bool:
    return not any(getattr(scene, prop))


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
    settle_direction(scene, "star", lambda settled: _star_update(settled, None))


def _fill_update(scene, _context):
    enabled = getattr(scene, SCENE_FILL_LIGHT_PROP)
    if enabled and _zero_direction(scene, SCENE_FILL_DIRECTION_PROP):
        return  # as the star lamp: the panel shows the error, the disc waits
    sync_fill_light(
        scene,
        enabled,
        getattr(scene, SCENE_FILL_STRENGTH_PROP),
        tuple(getattr(scene, SCENE_FILL_DIRECTION_PROP)),
        tuple(getattr(scene, SCENE_FILL_COLOR_PROP)),
    )


def _fill_direction_update(scene, _context):
    settle_direction(scene, "fill", lambda settled: _fill_update(settled, None))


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
    layout.prop(scene, SCENE_FILL_LIGHT_PROP, text="Fill Light")
    if getattr(scene, SCENE_FILL_LIGHT_PROP):
        layout.prop(scene, SCENE_FILL_STRENGTH_PROP, text="Strength")
        layout.prop(scene, SCENE_FILL_COLOR_PROP, text="Color")
        layout.prop(scene, SCENE_FILL_DIRECTION_PROP, text="Direction")
        if _zero_direction(scene, SCENE_FILL_DIRECTION_PROP):
            layout.label(text="Direction is zero: the fill light is not updated", icon="ERROR")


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
    SCENE_FILL_LIGHT_PROP: lambda: BoolProperty(
        name="Fill Light",
        description="A second light: a bright disc in the world nodes, not seen by the camera",
        default=False,
        update=_fill_update,
    ),
    SCENE_FILL_STRENGTH_PROP: lambda: FloatProperty(
        name="Fill Strength",
        description="Fill light strength (irradiance, W/m², as a sun lamp)",
        default=1.0,  # a user light with no game data: Blender's own sun lamp strength
        min=0.0,
        update=_fill_update,
    ),
    SCENE_FILL_COLOR_PROP: lambda: FloatVectorProperty(
        name="Fill Color",
        description="Fill light colour",
        subtype="COLOR",
        size=3,
        min=0.0,
        default=(1.0, 1.0, 1.0),  # white, as asked; Blender's own lamp colour
        update=_fill_update,
    ),
    SCENE_FILL_DIRECTION_PROP: lambda: FloatVectorProperty(
        name="Fill Direction",
        description="Where the fill light is: the lit side of the ball is the lit side of the ship "
        "(top: +Z, front: +X, right: +Y)",
        subtype="DIRECTION",
        size=3,
        default=(0.0, 0.0, 1.0),  # ball lit from the front: the ship's +X side
        update=_fill_direction_update,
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
