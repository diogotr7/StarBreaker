"""The mesh of an object before the closing passes of the load changed it (WOR-3853).

The foreign-host pass cuts decal faces, adds slots and overwrites the ``starbreaker_decal_host_*`` values
(``importer/relief_pom_host_foreign.py``, WOR-2528). What it does depends on the materials of the paint, and it
cannot take back an earlier run. So in a package with a paint table the changed mesh is a copy: it points to
the mesh it came from (``PROP_SOURCE_MESH``), and a paint swap runs the pass on a new copy of that one.

A mesh that the user edited after the pass is never replaced: ``PROP_SOURCE_MESH_SHAPE`` is a digest of the
points, corners and UV maps that the pass left. Such a mesh, with its edits, becomes the new source.

- ``own_mesh(obj)`` -> the mesh of ``obj`` that a pass may change.
- ``forget_edited(objects)`` before a pass, ``record_shapes(objects)`` after it.
- ``has_source(obj)``, ``put_back_sources(changes, objects)`` -> the replaced meshes: the swap.
"""

from __future__ import annotations

from array import array
import hashlib
from typing import Any, Iterable

import bpy

from .constants import PROP_PAINTS, PROP_SOURCE_MESH, PROP_SOURCE_MESH_SHAPE


def own_mesh(obj: Any) -> Any:
    """The mesh of ``obj``, copied first when it is linked or shared: the edit must reach this object
    only, and be saved (WOR-1367). In a table package the mesh before the first change stays as the source."""
    mesh = obj.data
    keep = mesh.get(PROP_SOURCE_MESH) is None and _in_table_package(obj)
    if not keep and mesh.library is None and mesh.users <= 1:
        return mesh
    copy = mesh.copy()
    if keep:
        copy[PROP_SOURCE_MESH] = mesh
        if mesh.library is None and mesh.users <= 2:  # this object and the new pointer: the copy takes the name
            name = mesh.name
            mesh.name = f"{name} source"
            copy.name = name
    obj.data = copy
    return copy


def has_source(obj: Any) -> bool:
    return obj.type == "MESH" and obj.data.get(PROP_SOURCE_MESH) is not None


def forget_edited(objects: Iterable[Any]) -> None:
    for mesh in _changed_meshes(objects):
        if mesh.get(PROP_SOURCE_MESH_SHAPE) != _shape(mesh):
            del mesh[PROP_SOURCE_MESH]
            mesh.pop(PROP_SOURCE_MESH_SHAPE, None)


def record_shapes(objects: Iterable[Any]) -> None:
    for mesh in _changed_meshes(objects):
        mesh[PROP_SOURCE_MESH_SHAPE] = _shape(mesh)


def put_back_sources(changes: Any, objects: list[Any]) -> list[Any]:
    """Give each object a new copy of its source mesh; the meshes that this replaced. ``changes``
    (``paint_table._Changes``) can put them back."""
    replaced = []
    for mesh in _changed_meshes(objects):
        if mesh.get(PROP_SOURCE_MESH_SHAPE) != _shape(mesh):
            continue
        source = mesh[PROP_SOURCE_MESH]
        copy = source.copy()
        changes.on_undo(lambda copy=copy: bpy.data.meshes.remove(copy))
        copy[PROP_SOURCE_MESH] = source
        copy[PROP_SOURCE_MESH_SHAPE] = _shape(copy)
        name = mesh.name
        changes.set_attribute(mesh, "name", f"{name} replaced")
        changes.set_attribute(copy, "name", name)
        for obj in objects:
            if obj.data == mesh:
                changes.set_attribute(obj, "data", copy)
        replaced.append(mesh)
    return replaced


def _changed_meshes(objects: Iterable[Any]) -> list[Any]:
    return list(dict.fromkeys(obj.data for obj in objects if has_source(obj)))


def _in_table_package(obj: Any) -> bool:
    while obj is not None:
        if obj.get(PROP_PAINTS) is not None:
            return True
        obj = obj.parent
    return False


def _shape(mesh: Any) -> str:
    digest = hashlib.sha1()
    for items, name, width, kind in (
        (mesh.vertices, "co", 3, "f"), (mesh.loops, "vertex_index", 1, "i"), (mesh.polygons, "loop_total", 1, "i"),
        *((layer.data, "uv", 2, "f") for layer in mesh.uv_layers),
    ):
        values = array(kind, bytes(4 * width * len(items)))
        items.foreach_get(name, values)
        digest.update(values.tobytes())
    return digest.hexdigest()
