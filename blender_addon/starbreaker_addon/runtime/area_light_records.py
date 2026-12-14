"""Which ``scene.json`` light record a lamp object renders (bpy-free; ``importer/area_lights.py``).

A lamp is found by its source name (``starbreaker_source_node_name``, else its object name without
Blender's ``.NNN`` suffix) among the lights of the interior container whose anchor holds it, then
among the root entity's and children's lights: ``scene.blend`` parents root-entity lamps under an
interior anchor too (the Clipper's ``ext_lighting_body_*`` under ``base_ext_lg``).
"""

from __future__ import annotations

import re
from typing import Any

_BLENDER_SUFFIX = re.compile(r"\.\d{3,}$")
ENTITIES = None  # owner key of the root entity's and children's lights


def source_name(stored: Any, object_name: str) -> str:
    return str(stored or _BLENDER_SUFFIX.sub("", object_name))


def light_records_by_owner(scene: Any) -> dict[Any, dict[str, dict[str, Any]]]:
    """Light records (``raw``) by name: per interior index, and ``ENTITIES`` for the root and children."""
    owners: dict[Any, dict[str, dict[str, Any]]] = {ENTITIES: {}}
    for record in [scene.root_entity, *scene.children]:
        for light in record.lights:
            owners[ENTITIES].setdefault(light.name, light.raw)
    for index, interior in enumerate(scene.interiors):
        owners[index] = {light.name: light.raw for light in interior.lights}
    return owners


def lamp_record(records: dict[Any, dict[str, dict[str, Any]]], owner: int | None, name: str) -> dict[str, Any] | None:
    """The record of the lamp ``name`` under interior ``owner`` (``None``: under no interior anchor)."""
    if owner is not None and name in records.get(owner, {}):
        return records[owner][name]
    return records[ENTITIES].get(name)
