"""The finished materials of the Game match mode that the exporter wrote in the file (WOR-3857, WOR-3858).

The probe pass (``importer/environment_probes.py``) and the fog pass (``importer/fog_volumes.py``) take their
materials from here at each switch of the lighting mode. They make none. On the package root (``docs/decomposed-export-contract.md``):

- ``starbreaker_game_match_materials``, a JSON text: the number of the material of each probe box and
  each fog volume with light, by the id of its object, and ``places``, the place of each interior.
- ``starbreaker_game_match_registry``: a pointer to a text whose custom properties are number as text -> pointer to the
  material. Blender gives the render what an object points at, but not what a text points at (WOR-4551). In an older file
  it is a group on the root, which reads the same. The fog pass adds
  ``realistic:<id>``, the material that a fog volume has in the Realistic mode: no object uses it in
  Game match. The pointers are users, so Blender keeps the materials on save, clean-up and append.

Each material is in the space of its object, so the light goes with a ship that the user moves, turns or duplicates
(``moves_with_ship`` in the table, WOR-4289). It also has the probes of the other interiors that reach it, so
``way_home`` checks that the interiors are together as the exporter put them. In a file without ``moves_with_ship``
the materials hold places in the world, and each interior must be in its first place. The exporter puts no ``starbreaker_material_writer`` on these materials: the
schema of the table says if they are current. No bpy at import.
"""

from __future__ import annotations

import json
from collections import Counter
from typing import Any, Callable, Iterable

import numpy as np

from .constants import (
    BRUSH_TRANSFORM_ROUNDTRIP_TOLERANCE,
    PROP_FOG_VOLUME_AMBIENT,
    PROP_FOG_VOLUME_ID,
    PROP_GAME_MATCH_MATERIALS,
    PROP_GAME_MATCH_REGISTRY,
)
from .container_scope import own_objects, own_registry

#: The version of ``blend_assembly/game_match.rs`` that this add-on reads.
TABLE_SCHEMA = 2
NO_TABLE, MOVED = "no_materials_in_file", "interior_moved"
PROBES, FOG = "environment_probes", "fog_volumes"
REALISTIC_PREFIX = "realistic:"


def _table(package_root: Any) -> dict[str, Any] | None:
    if not hasattr(package_root.get(PROP_GAME_MATCH_REGISTRY), "items"):
        return None  # the user can delete the text: the property has no value then
    raw = package_root.get(PROP_GAME_MATCH_MATERIALS)
    table = json.loads(raw) if raw is not None else {}
    return table if table.get("schema") == TABLE_SCHEMA else None


def _is_near(here: np.ndarray, place: np.ndarray, reach: float) -> bool:
    """``reach``: the largest distance in the matrices. The rounding of a place grows with it, that of a turn does not."""
    limit = BRUSH_TRANSFORM_ROUNDTRIP_TOLERANCE
    difference = np.abs(here - place)
    return bool((difference[:3, :3] <= limit).all() and (difference[:3, 3] <= limit * max(1.0, reach)).all())


def way_home(package_root: Any, anchor_of: Callable[[int], Any]) -> tuple[np.ndarray, str | None]:
    """The matrix from where the ship is to where the exporter put it, and why the Game match materials cannot be used:
    ``NO_TABLE``, or ``MOVED`` for an interior (``anchor_of`` its index) that is not in its place in the ship. With a reason,
    and for a ship in its first place, the matrix is the identity. Needs a fresh ``matrix_world``."""
    stay = np.eye(4)
    table = _table(package_root)
    if table is None:
        return stay, NO_TABLE
    anchors = [anchor_of(index) for index, _ in table["places"]]
    if None in anchors:
        return stay, MOVED
    here = [np.array(anchor.matrix_world, dtype=float) for anchor in anchors]
    places = [np.array([*place, 0.0, 0.0, 0.0, 1.0]).reshape(4, 4) for _, place in table["places"]]
    reach = max((float(np.abs(matrix[:3, 3]).max()) for matrix in [*here, *places]), default=0.0)

    def is_right(home: np.ndarray) -> bool:
        return all(_is_near(home @ matrix, place, reach) for matrix, place in zip(here, places))

    if is_right(stay):
        return stay, None
    if table.get("moves_with_ship"):
        home = places[0] @ np.linalg.inv(here[0])
        if is_right(home):
            return home, None
    return stay, MOVED


def _is_usable(material: Any) -> bool:
    """False for a material that was removed, emptied or linked from another file."""
    return material is not None and material.library is None and material.node_tree is not None and len(material.node_tree.nodes) > 0


def _usable_with_one_id(pairs: Iterable[tuple[str, Any]]) -> dict[str, Any]:
    """The usable materials by id. An id that two objects have does not say which material is whose."""
    pairs = list(pairs)
    count = Counter(key for key, _ in pairs)
    return {key: material for key, material in pairs if count[key] == 1 and _is_usable(material)}


def stored_materials(package_root: Any, part: str) -> dict[str, Any]:
    """The Game match materials of ``part`` (``PROBES`` or ``FOG``) by the id of their object. Only for a package with
    no reason from ``way_home``."""
    registry = package_root[PROP_GAME_MATCH_REGISTRY]
    return _usable_with_one_id((key, registry.get(str(number))) for key, number in _table(package_root)[part])


def keep_realistic_fog(package_root: Any) -> dict[str, Any]:
    """The Realistic material of each fog volume by its id. It puts those that an object shows now into the registry."""
    if _table(package_root) is None:
        return {}
    shown = ((obj[PROP_FOG_VOLUME_ID], obj.material_slots[0].material) for obj in own_objects(package_root)
             if obj.get(PROP_FOG_VOLUME_ID) and not obj.get(PROP_FOG_VOLUME_AMBIENT) and obj.material_slots)
    shown = {f"{REALISTIC_PREFIX}{key}": material for key, material in _usable_with_one_id(shown).items()}
    registry = package_root[PROP_GAME_MATCH_REGISTRY]
    if any(registry.get(name) != material for name, material in shown.items()):
        registry = own_registry(package_root, PROP_GAME_MATCH_REGISTRY)
        for name, material in shown.items():
            registry[name] = material
    return {name.removeprefix(REALISTIC_PREFIX): material for name, material in registry.items()
            if name.startswith(REALISTIC_PREFIX) and _is_usable(material)}
