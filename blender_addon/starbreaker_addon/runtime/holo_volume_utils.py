"""bpy-free reading of ``ui_bindings[].holo_volume`` (contract: UI bindings table, WOR-2200).

A ``Sphere3D`` map/radar display (``UIMapEntityComponentParams.frameType``) has no screen mesh:
the engine builds the hologram at the binding's ``helper_name`` from ``displayParams``
(``radius``, ``position``, ``orientation``). ``importer/holo_volumes.py`` builds it as one card
at that helper carrying the binding's canvas (``generated_image_path``) (WOR-2208).

- ``sphere3d_bindings``: the (entity name, binding) pairs to build, from the scene records.
- ``card_frame``: the card's 4x4 frame (rows) in the helper's frame: ``T(position) · R``, with
  ``R = Rz(z) · Ry(y) · Rx(x)`` of ``orientation_deg`` (CryEngine ``Matrix33::CreateRotationXYZ``
  of a ``Deg3``, Z-up).
- ``card_vertices``: the card quad in its own frame: the XY plane, normal +Z, width ``2 · radius``
  and height ``width / aspect`` (the canvas aspect). The canvas reads with its right edge on −X and
  its top on −Y. Fitted on the Gladius ``int_cockpit`` capture: there the card (every
  ``Sphere3D`` radar in DataCore has orientation ``(-105, 0, 180)``) faces the pilot, tilted 15°
  back, and its ``0°`` / range labels read upright and not mirrored below the ring.
- ``is_helper_object``: whether a Blender object stands for the helper node ``helper``.
- ``card_submaterial``: the submaterial the card is drawn with, from the card material's sidecar
  (``holo_volume.card_material_sidecar``, WOR-2220/WOR-2223).
"""

from __future__ import annotations

import math
import re
from typing import Any

SPHERE3D = "Sphere3D"
_BLENDER_SUFFIX = re.compile(r"\.\d{3,}$")
# scene.blend names a source empty `{instance}_{ancestor index}_{node}` (blend_assembly.rs
# `scene_source_empty_name`), with a `_NNN` suffix when the name is taken.
_SCENE_EMPTY_PREFIX = re.compile(r".+_\d+$")
_UNIQUE_SUFFIX = re.compile(r"_\d{3}$")


def sphere3d_bindings(records: list[Any]) -> list[tuple[str, dict[str, Any]]]:
    """``(entity_name, binding)`` of each binding whose ``holo_volume`` is a ``Sphere3D`` with a
    helper, a radius and a canvas image."""
    found: list[tuple[str, dict[str, Any]]] = []
    for record in records:
        for binding in getattr(record, "ui_bindings", None) or []:
            holo = binding.get("holo_volume") if isinstance(binding, dict) else None
            if not isinstance(holo, dict) or holo.get("frame_type") != SPHERE3D:
                continue
            if not binding.get("helper_name") or not binding.get("generated_image_path"):
                continue
            if not isinstance(holo.get("radius"), (int, float)) or holo["radius"] <= 0:
                continue
            found.append((record.entity_name, binding))
    return found


def _rotation_xyz(degrees: list[float]) -> list[list[float]]:
    """``Rz(z) · Ry(y) · Rx(x)``, rows."""
    x, y, z = (math.radians(value) for value in degrees)
    cx, sx, cy, sy, cz, sz = math.cos(x), math.sin(x), math.cos(y), math.sin(y), math.cos(z), math.sin(z)
    return [
        [cz * cy, cz * sy * sx - sz * cx, cz * sy * cx + sz * sx],
        [sz * cy, sz * sy * sx + cz * cx, sz * sy * cx - cz * sx],
        [-sy, cy * sx, cy * cx],
    ]


def card_frame(holo: dict[str, Any]) -> list[list[float]]:
    """The card's frame in the helper's frame (4x4 rows): ``T(position) · R(orientation_deg)``."""
    rotation = _rotation_xyz(list(holo.get("orientation_deg") or (0.0, 0.0, 0.0)))
    position = list(holo.get("position") or (0.0, 0.0, 0.0))
    return [[*rotation[row], float(position[row])] for row in range(3)] + [[0.0, 0.0, 0.0, 1.0]]


def card_vertices(radius: float, aspect: float) -> list[tuple[tuple[float, float, float], tuple[float, float]]]:
    """The quad's corners ``(xyz, uv)`` (Blender UV: v up), counter-clockwise about +Z."""
    half_w = radius
    half_h = radius / aspect
    corners = ((-half_w, -half_h), (half_w, -half_h), (half_w, half_h), (-half_w, half_h))
    # Canvas right on −X, canvas top on −Y.
    return [((x, y, 0.0), (0.5 - x / (2 * half_w), 0.5 - y / (2 * half_h))) for x, y in corners]


def is_helper_object(object_name: str, source_node_name: str | None, helper: str) -> bool:
    """The object is the helper node ``helper``: its source node name (import path), or its
    scene.blend name ``{instance}_{index}_{helper}`` (optionally ``_NNN`` / ``.NNN``)."""
    if source_node_name:
        return _BLENDER_SUFFIX.sub("", source_node_name) == helper
    name = _BLENDER_SUFFIX.sub("", object_name)
    for candidate in (name, _UNIQUE_SUFFIX.sub("", name)):
        if candidate == helper:
            return True
        prefix, separator, node = candidate.rpartition(f"_{helper}")
        if separator and not node and _SCENE_EMPTY_PREFIX.fullmatch(prefix):
            return True
    return False


def card_submaterial(sidecar: Any) -> Any:
    """The one submaterial of the card material's sidecar, or ``None`` when it has not exactly one
    (the card is one surface: a material set gives no rule to pick one)."""
    submaterials = list(getattr(sidecar, "submaterials", None) or [])
    return submaterials[0] if len(submaterials) == 1 else None
