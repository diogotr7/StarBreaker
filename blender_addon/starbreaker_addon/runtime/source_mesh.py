"""The mesh of an object before the pass for decals over another object changed it (WOR-3853).

That pass of the exporter cuts decal faces, adds slots and sets ``starbreaker_decal_host_*`` values. Its result
depends on the materials of the paint or the items of the outfit, so the changed mesh points to the mesh it
came from (``PROP_SOURCE_MESH``): a change of the outfit goes back to that one (``character/finished_items.py``),
and a paint has a mesh of its own (``paint_table.py``, WOR-3848).

A mesh that the user edited after the pass is never replaced: ``PROP_SOURCE_MESH_SHAPE`` is a digest of all
that the pass left and a user can edit (``_shape``).

- ``has_source(obj)``, ``is_edited(mesh)``.
- ``put_back_sources(changes, objects)`` -> the replaced meshes.
"""

from __future__ import annotations

import hashlib
from typing import Any, Iterable

import bpy
import numpy as np

from .constants import PROP_SOURCE_MESH, PROP_SOURCE_MESH_SHAPE


def has_source(obj: Any) -> bool:
    return obj.type == "MESH" and obj.data.get(PROP_SOURCE_MESH) is not None


def is_edited(mesh: Any) -> bool:
    """True when the user changed a mesh that a pass of the exporter made."""
    return mesh.get(PROP_SOURCE_MESH_SHAPE) != _shape(mesh)


def put_back_sources(changes: Any, objects: list[Any]) -> list[Any]:
    """Give each object a new copy of its source mesh; the meshes that this replaced. ``changes``
    (``paint_changes.Changes``) can put them back."""
    replaced = []
    for mesh in _changed_meshes(objects):
        if is_edited(mesh):
            continue
        source = mesh[PROP_SOURCE_MESH]
        copy = source.copy()
        changes.on_undo(lambda copy=copy: bpy.data.meshes.remove(copy))
        copy[PROP_SOURCE_MESH] = source
        copy[PROP_SOURCE_MESH_SHAPE] = _shape(copy)
        users = [obj for obj in objects if obj.data == mesh]
        if mesh.users == len(users):  # else the paint table keeps it, with its name
            name = mesh.name
            changes.set_attribute(mesh, "name", f"{name} replaced")
            changes.set_attribute(copy, "name", name)
        for obj in users:
            changes.set_attribute(obj, "data", copy)
        replaced.append(mesh)
    return replaced


def _changed_meshes(objects: Iterable[Any]) -> list[Any]:
    return list(dict.fromkeys(obj.data for obj in objects if has_source(obj)))


def _shape(mesh: Any) -> str:
    """The points, the corners and the slot of each face, each UV map in its order, the sharp faces and edges, the
    stored normals, and each colour attribute by its name. The exporter has the same digest
    (``blend_assembly/mesh_shape.rs``): change both together."""
    digest = hashlib.sha1()

    def values_of(items: Any, name: str, width: int, kind: Any) -> np.ndarray:
        values = np.empty(width * len(items), kind)
        items.foreach_get(name, values)
        return values

    # An attribute with the type that Blender stores is one copy of memory. ``vertices.co``,
    # ``polygons.loop_total`` and the like go through a call for each item (WOR-4074).
    def add(name: str, value: str, width: int, kind: Any, count: int) -> None:
        attribute = mesh.attributes.get(name)
        if attribute is None:  # Blender stores none when all are zero
            digest.update(bytes(np.dtype(kind).itemsize * width * count))
        else:
            digest.update(values_of(attribute.data, value, width, kind))

    corners, faces = len(mesh.loops), len(mesh.polygons)
    add("position", "vector", 3, np.float32, len(mesh.vertices))
    add(".corner_vert", "value", 1, np.int32, corners)
    digest.update(np.diff(values_of(mesh.polygons, "loop_start", 1, np.int32), append=np.int32(corners)))
    add("material_index", "value", 1, np.int32, faces)
    for layer in mesh.uv_layers:
        digest.update(values_of(layer.uv, "vector", 2, np.float32))
    add("sharp_face", "value", 1, np.bool_, faces)
    add("sharp_edge", "value", 1, np.bool_, len(mesh.edges))
    normals = mesh.attributes.get("custom_normal")
    if normals is not None and normals.data_type == "INT16_2D":
        digest.update(values_of(normals.data, "value", 2, np.int16).astype(np.int32))
    for colour in sorted(mesh.color_attributes, key=lambda colour: colour.name):
        digest.update(colour.name.encode())
        if colour.data_type == "BYTE_COLOR":
            values = values_of(colour.data, "color_srgb", 4, np.float32)
            digest.update(np.rint(255.0 * values.astype(np.float64)).astype(np.uint8).tobytes())
        else:
            digest.update(values_of(colour.data, "color", 4, np.float32))
    return digest.hexdigest()
