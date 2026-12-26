"""The finished materials of the Game match mode that the exporter wrote in the file (WOR-3857, WOR-3858).

The probe pass (``importer/environment_probes.py``) and the fog pass (``importer/fog_volumes.py``) make
their objects at each switch of the lighting mode. They take the materials from here and build only one
that is not here. On the package root (``docs/decomposed-export-contract.md``):

- ``starbreaker_game_match_materials``, a JSON text: the number of the material of each probe box and
  each fog volume with light, by the id of its object, and ``places``, the place of each interior.
- ``starbreaker_game_match_registry``: number as text -> pointer to the material. The fog pass adds
  ``realistic:<id>``, the material that a fog volume has in the Realistic mode: no object uses it in
  Game match. The pointers are users, so Blender keeps the materials on save, clean-up and append.

The Game match materials hold places in the world. When an interior is not where the exporter put it (the
user moved the ship), ``stored_materials`` gives none and the passes build them for the new place. A file
with no table works as before. The exporter puts no ``starbreaker_material_writer`` on these materials: the
schema of the table says if they are current. No bpy at import.
"""

from __future__ import annotations

import json
import math
from collections import Counter
from typing import Any, Callable, Iterable

from .constants import (
    BRUSH_TRANSFORM_ROUNDTRIP_TOLERANCE,
    PROP_FOG_VOLUME_AMBIENT,
    PROP_FOG_VOLUME_ID,
    PROP_GAME_MATCH_MATERIALS,
    PROP_GAME_MATCH_REGISTRY,
)

#: Raise it here and in ``blend_assembly/game_match.rs`` when the add-on builds one of these materials in
#: another way: the passes then build them for an older file.
TABLE_SCHEMA = 2
PROBES, FOG = "environment_probes", "fog_volumes"
REALISTIC_PREFIX = "realistic:"


def _table(package_root: Any) -> dict[str, Any] | None:
    raw = package_root.get(PROP_GAME_MATCH_MATERIALS)
    table = json.loads(raw) if raw is not None else {}
    return table if table.get("schema") == TABLE_SCHEMA else None


def _is_at(anchor: Any, place: list[float]) -> bool:
    if anchor is None:
        return False
    here = [value for row in list(anchor.matrix_world)[:3] for value in row]
    limit = BRUSH_TRANSFORM_ROUNDTRIP_TOLERANCE
    return all(math.isclose(a, b, rel_tol=limit, abs_tol=limit) for a, b in zip(here, place, strict=True))


def _is_usable(material: Any) -> bool:
    """False for a material that was removed, emptied or linked from another file."""
    return material is not None and material.library is None and material.node_tree is not None and len(material.node_tree.nodes) > 0


def _usable_with_one_id(pairs: Iterable[tuple[str, Any]]) -> dict[str, Any]:
    """The usable materials by id. An id that two objects have does not say which material is whose."""
    pairs = list(pairs)
    count = Counter(key for key, _ in pairs)
    return {key: material for key, material in pairs if count[key] == 1 and _is_usable(material)}


def stored_materials(package_root: Any, part: str, anchor_of: Callable[[int], Any]) -> dict[str, Any]:
    """The Game match materials of ``part`` (``PROBES`` or ``FOG``) by the id of their object. Empty when
    an interior (``anchor_of`` its index) has moved. Needs a fresh ``matrix_world``."""
    table = _table(package_root)
    if table is None or not all(_is_at(anchor_of(index), place) for index, place in table["places"]):
        return {}
    registry = package_root[PROP_GAME_MATCH_REGISTRY]
    return _usable_with_one_id((key, registry.get(str(number))) for key, number in table[part])


def keep_realistic_fog(package_root: Any) -> dict[str, Any]:
    """The Realistic material of each fog volume by its id. Call it before the fog objects are removed: it
    puts those that an object shows now into the registry."""
    if _table(package_root) is None:
        return {}
    registry = package_root[PROP_GAME_MATCH_REGISTRY]
    shown = ((obj[PROP_FOG_VOLUME_ID], obj.material_slots[0].material) for obj in package_root.children_recursive
             if obj.get(PROP_FOG_VOLUME_ID) and not obj.get(PROP_FOG_VOLUME_AMBIENT) and obj.material_slots)
    for key, material in _usable_with_one_id(shown).items():
        registry[f"{REALISTIC_PREFIX}{key}"] = material
    return {name.removeprefix(REALISTIC_PREFIX): material for name, material in registry.items()
            if name.startswith(REALISTIC_PREFIX) and _is_usable(material)}
