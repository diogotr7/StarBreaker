"""The scene values that a shader reads at render time and the user can set (WOR-4100).

An Attribute node of type View Layer reads the custom property of the scene first, and a setting
that the add-on registers only when the scene has no such property (Blender 5.1 and 5.3). The
exporter writes the custom properties (``crates/starbreaker-nodes/src/scene_value.rs``), so
``scene.blend`` is right without the add-on. ``scene_value_property`` makes a setting that is a
view of the custom property: the slider, Auto Exposure and the shader use one value.
"""

from __future__ import annotations

from typing import Any


def set_scene_value(scene: Any, name: str, value: float) -> None:
    """Write the value that the shaders read. Python writes a custom property without a tag, and
    a rendered view then keeps the old value. An animation writes to Blender's own copy of the
    scene (``is_evaluated``), which must not be tagged."""
    scene[name] = value
    if not scene.is_evaluated:
        scene.update_tag()


def scene_value(scene: Any, name: str, default: float) -> float:
    """The value of the custom property. A file from before WOR-4100 has none: Blender 5 keeps the
    value that the user gave the slider apart, with the settings of the add-ons."""
    value = scene.get(name)
    if value is None:
        settings = getattr(scene, "bl_system_properties_get", lambda: None)()
        value = settings.get(name) if settings is not None else None
    return default if value is None else value


def scene_value_property(prop: str, *, default: float, **options: Any) -> Any:
    """A ``FloatProperty`` for ``bpy.types.Scene.<prop>`` that reads and writes the custom property."""
    from bpy.props import FloatProperty

    return FloatProperty(
        default=default,
        get=lambda scene: scene_value(scene, prop, default),
        set=lambda scene, value: set_scene_value(scene, prop, value),
        **options,
    )
