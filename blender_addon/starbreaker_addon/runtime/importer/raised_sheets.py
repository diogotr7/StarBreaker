"""Raised opaque sheets cast no shadow on the surface just under them (WOR-3324).

Some ships carry paint stripes as opaque sheets a few millimetres above the panel. They are
not decals, so a ray tracer draws the shadow of that step: a thin dark line along one edge,
which the game does not show. The surface under the sheet still casts the sheet's shadow on
everything else, as the receiver does under a projected decal (``projected_decal_meshes.py``).

The exporter does the same in ``scene.blend`` (``raised_sheets.rs``, WOR-3850), for every paint: change both.
A paint change takes the copies from the paint table (``paint_table.py``) and does not run this pass.

The rule is geometric and works per material slot of a mesh: a slot is a raised sheet when at
least ``RAISED_SHEET_MIN_COVER`` of its area lies ``RAISED_SHEET_GAP_M`` above another opaque
slot of the same mesh that faces the same way. Tiny pieces and detailed parts are left out
(``RAISED_SHEET_MIN_AREA_M2``, ``RAISED_SHEET_MAX_TRIANGLES``). The slot then draws a copy of its material with
the shared ``StarBreaker Runtime Shadowless Wrapper`` in front of the output. The mesh and the
original material do not change, so other slots with that material keep their shadow.

- ``raised_sheet_slots(points, triangles, slots, opaque)`` -> the raised sheet slots.
- ``clear_raised_sheet_shadows(importer, package_root)`` -> slots that cast no shadow. Runs
  after every import and material refresh (a rebuild puts the original material back);
  idempotent.
"""

from __future__ import annotations

import json
from typing import Any

import bpy
import numpy as np

from ..constants import (
    PROP_MATERIAL_IDENTITY,
    PROP_RAISED_SHEET_SOURCE,
    PROP_SUBMATERIAL_JSON,
    RAISED_SHEET_GAP_M,
    RAISED_SHEET_MAX_TRIANGLES,
    RAISED_SHEET_MIN_AREA_M2,
    RAISED_SHEET_MIN_COVER,
)
from ..material_handoff import copy_for_addon
from ..node_utils import _refresh_group_node_sockets
from .slot_ids import is_decal_host_variant

#: The shader families of solid panels and paint. Not glass, screens, hair or skin.
_PANEL_FAMILIES = frozenset({"HardSurface", "Illum", "Layer", "LayerBlend", "LayerBlend_V2"})
#: Two surfaces face the same way when their normals are less than 60 degrees apart.
_SAME_WAY = 0.5
#: How far (metres) a ray starts past a surface it went through, so it does not meet it again.
_STEP = 1e-5


def is_opaque_panel(record: dict[str, Any]) -> bool:
    """Whether a submaterial record draws a solid surface with no holes and no blending."""
    alpha = record.get("alpha_config") or {}
    tokens = (record.get("decoded_feature_flags") or {}).get("tokens") or []
    return (
        record.get("shader_family") in _PANEL_FAMILIES
        and "DECAL" not in tokens
        and float(alpha.get("opacity", 1.0)) >= 1.0
        and not alpha.get("alpha_test")
    )


def _over_another_slot(tree: Any, point: Any, normal: Any, slot: int, slots: Any, normals: Any) -> bool:
    """Whether the first other slot that faces along ``normal`` below ``point`` is in the gap."""
    nearest, farthest = RAISED_SHEET_GAP_M
    gone = 0.0
    while gone < farthest:
        _location, _normal, index, distance = tree.ray_cast(point - normal * gone, -normal, farthest - gone)
        if index is None:
            return False
        gone += distance
        if gone >= nearest and slots[index] != slot and float(normals[index] @ normal) > _SAME_WAY:
            return True
        gone += _STEP
    return False


def raised_sheet_slots(points: Any, triangles: Any, slots: Any, opaque: set[int]) -> set[int]:
    """The slots of ``opaque`` that are raised sheets. ``points`` in metres; ``slots`` has the
    material slot of each triangle."""
    keep = np.isin(slots, list(opaque))
    triangles, slots = triangles[keep], slots[keep]
    if len(np.unique(slots)) < 2:
        return set()
    corners = points[triangles]
    normals = np.cross(corners[:, 1] - corners[:, 0], corners[:, 2] - corners[:, 0])
    areas = np.linalg.norm(normals, axis=1)  # twice the area
    solid = areas > 0.0
    corners, triangles, slots = corners[solid], triangles[solid], slots[solid]
    normals, areas = normals[solid] / areas[solid, None], areas[solid]
    centres = corners.mean(axis=1)
    faces_of = {slot: np.flatnonzero(slots == slot) for slot in np.unique(slots).tolist()}
    simple = {
        slot: faces for slot, faces in faces_of.items()
        if len(faces) <= RAISED_SHEET_MAX_TRIANGLES and 0.5 * areas[faces].sum() >= RAISED_SHEET_MIN_AREA_M2
    }
    if not simple:
        return set()

    from mathutils.bvhtree import BVHTree

    tree = BVHTree.FromPolygons(points.tolist(), triangles.tolist(), all_triangles=True)
    sheets = set()
    for slot, faces in simple.items():
        faces = faces[np.argsort(-areas[faces], kind="stable")]
        # Largest first: a hull slot is out after a few rays.
        spare = (1.0 - RAISED_SHEET_MIN_COVER) * float(areas[faces].sum())
        for face in faces.tolist():
            if not _over_another_slot(tree, centres[face], normals[face], slot, slots, normals):
                spare -= float(areas[face])
                if spare < 0.0:
                    break
        else:
            sheets.add(slot)
    return sheets


def _mesh_sheets(obj: Any, opaque: frozenset[int]) -> set[int]:
    mesh = obj.data
    points = np.empty(3 * len(mesh.vertices), np.float64)
    mesh.vertices.foreach_get("co", points)
    mesh.calc_loop_triangles()
    count = len(mesh.loop_triangles)
    triangles, polygons = np.empty(3 * count, np.int32), np.empty(count, np.int32)
    mesh.loop_triangles.foreach_get("vertices", triangles)
    mesh.loop_triangles.foreach_get("polygon_index", polygons)
    materials = np.empty(len(mesh.polygons), np.int32)
    mesh.polygons.foreach_get("material_index", materials)
    scale = max(abs(s) for s in obj.matrix_world.to_scale())
    return raised_sheet_slots(points.reshape(-1, 3) * scale, triangles.reshape(-1, 3), materials[polygons], set(opaque))


def _shadowless_copy(importer: Any, material: Any) -> Any:
    """A copy of ``material`` that shadow rays pass through, or None when it has no surface."""
    output = material.node_tree.get_output_node("ALL") if material.node_tree is not None else None
    if output is None or not output.inputs["Surface"].is_linked:
        return None
    clone = copy_for_addon(material)
    clone.name = f"{material.name}__raised_sheet"
    clone[PROP_RAISED_SHEET_SOURCE] = material.name
    # Not the material a rebuild looks up by its identity.
    if clone.get(PROP_MATERIAL_IDENTITY) is not None:
        del clone[PROP_MATERIAL_IDENTITY]
    tree = clone.node_tree
    surface = tree.get_output_node("ALL").inputs["Surface"]
    wrapper = tree.nodes.new("ShaderNodeGroup")
    wrapper.node_tree = importer._ensure_runtime_shadowless_wrapper_group()
    _refresh_group_node_sockets(wrapper)
    wrapper.label = "StarBreaker Raised Sheet"
    wrapper.location = (surface.node.location.x - 180, surface.node.location.y - 140)
    tree.links.new(surface.links[0].from_socket, wrapper.inputs["Shader"])
    tree.links.new(wrapper.outputs["Shader"], surface)
    return clone


def _opaque_slots(obj: Any, opaque_of: dict[str, bool]) -> frozenset[int]:
    """The slots of ``obj`` that draw a solid panel; ``opaque_of`` caches by material name."""
    out = set()
    for index, slot in enumerate(obj.material_slots):
        material = slot.material
        if material is None or is_decal_host_variant(material):
            continue
        if material.name not in opaque_of:
            payload = material.get(PROP_SUBMATERIAL_JSON)
            opaque_of[material.name] = isinstance(payload, str) and is_opaque_panel(json.loads(payload))
        if opaque_of[material.name]:
            out.add(index)
    return frozenset(out)


def clear_raised_sheet_shadows(importer: Any, package_root: Any) -> int:
    """Give each raised sheet slot under ``package_root`` a material that casts no shadow."""
    opaque_of: dict[str, bool] = {}
    sheets_of: dict[tuple, set[int]] = {}  # linked meshes are read once
    copies: dict[str, Any] = {}
    cleared = 0
    for obj in [package_root, *package_root.children_recursive]:
        if getattr(obj, "type", None) != "MESH":
            continue
        opaque = _opaque_slots(obj, opaque_of)
        if len(opaque) < 2:
            continue
        key = (obj.data.as_pointer(), opaque, tuple(round(abs(s), 6) for s in obj.matrix_world.to_scale()))
        if key not in sheets_of:
            sheets_of[key] = _mesh_sheets(obj, opaque)
        for index in sheets_of[key]:
            slot = obj.material_slots[index]
            material = slot.material
            if material.get(PROP_RAISED_SHEET_SOURCE) is None:
                if material.name not in copies:
                    copies[material.name] = _shadowless_copy(importer, material)
                if copies[material.name] is None:
                    continue
                slot.link = "OBJECT"  # the mesh is linked: an edit there is lost (WOR-1367)
                slot.material = copies[material.name]
            cleared += 1
    return cleared
