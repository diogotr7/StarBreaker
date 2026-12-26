"""The mesh of an object before the closing passes of the load changed it (WOR-3853).

The foreign-host pass cuts decal faces, adds slots and overwrites the ``starbreaker_decal_host_*`` values
(``importer/relief_pom_host_foreign.py``, WOR-2528). What it does depends on the materials of the paint, and it
cannot take back an earlier run. So in a package with a paint table the changed mesh is a copy: it points to
the mesh it came from (``PROP_SOURCE_MESH``), and a paint swap runs the pass on a new copy of that one.
A character does the same (``PROP_KEEP_SOURCE_MESHES``): a change of the outfit can take the host of a decal
away, or bring one (WOR-3920).

The exporter does the same, and can give an object one such mesh for each different result of the paints
(WOR-3848, ``paint_table.py``): a swap then takes the mesh of the new paint, and no pass runs.

A mesh that the user edited after the pass is never replaced: ``PROP_SOURCE_MESH_SHAPE`` is a digest of all
that the pass left and a user can edit (``_shape``). Such a mesh, with its edits, becomes the new source.

- ``own_mesh(obj)`` -> the mesh of ``obj`` that a pass may change.
- ``forget_edited(objects)`` before a pass, ``record_shapes(objects)`` after it.
- ``keeps_shape(mesh)`` around a change of the add-on outside the pass: it is no edit of the user.
- ``has_source(obj)``, ``is_edited(mesh)``, ``put_back_sources(changes, objects)`` -> the replaced meshes: the swap.
"""

from __future__ import annotations

from array import array
from contextlib import contextmanager
import hashlib
from typing import Any, Iterable, Iterator

import bpy
import numpy as np

from .constants import PROP_KEEP_SOURCE_MESHES, PROP_PAINTS, PROP_SOURCE_MESH, PROP_SOURCE_MESH_SHAPE


def own_mesh(obj: Any) -> Any:
    """The mesh of ``obj``, copied first when it is linked or shared: the edit must reach this object
    only, and be saved (WOR-1367). In a package that keeps them the mesh before the first change stays as the source."""
    mesh = obj.data
    keep = mesh.get(PROP_SOURCE_MESH) is None and _keeps_sources(obj)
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


def is_edited(mesh: Any) -> bool:
    """True when the user changed a mesh that a pass of the exporter or of the add-on made."""
    return mesh.get(PROP_SOURCE_MESH_SHAPE) != _shape(mesh)


@contextmanager
def keeps_shape(mesh: Any) -> Iterator[None]:
    is_ours = mesh.get(PROP_SOURCE_MESH) is not None and not is_edited(mesh)
    try:
        yield
    finally:
        if is_ours:
            mesh[PROP_SOURCE_MESH_SHAPE] = _shape(mesh)


def forget_edited(objects: Iterable[Any]) -> None:
    for mesh in _changed_meshes(objects):
        if is_edited(mesh):
            del mesh[PROP_SOURCE_MESH]
            mesh.pop(PROP_SOURCE_MESH_SHAPE, None)


def record_shapes(objects: Iterable[Any]) -> None:
    for mesh in _changed_meshes(objects):
        mesh[PROP_SOURCE_MESH_SHAPE] = _shape(mesh)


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


def _keeps_sources(obj: Any) -> bool:
    while obj is not None:
        if obj.get(PROP_PAINTS) is not None or obj.get(PROP_KEEP_SOURCE_MESHES):
            return True
        obj = obj.parent
    return False


def _shape(mesh: Any) -> str:
    """The points, the corners and the slot of each face, each UV map in its order, the sharp faces and edges, the
    stored normals, and each colour attribute by its name. The exporter has the same digest
    (``blend_assembly/mesh_shape.rs``): change both together."""
    digest = hashlib.sha1()

    def add(items: Any, name: str, width: int, kind: str) -> None:
        values = array(kind, bytes(array(kind).itemsize * width * len(items)))
        items.foreach_get(name, values)
        digest.update(values.tobytes())

    add(mesh.vertices, "co", 3, "f")
    add(mesh.loops, "vertex_index", 1, "i")
    add(mesh.polygons, "loop_total", 1, "i")
    add(mesh.polygons, "material_index", 1, "i")
    for layer in mesh.uv_layers:
        add(layer.data, "uv", 2, "f")
    for name, items in (("sharp_face", mesh.polygons), ("sharp_edge", mesh.edges)):
        flags = mesh.attributes.get(name)
        if flags is None:  # Blender stores none when all are false
            digest.update(bytes(len(items)))
        else:
            add(flags.data, "value", 1, "b")
    normals = mesh.attributes.get("custom_normal")
    if normals is not None and normals.data_type == "INT16_2D":
        add(normals.data, "value", 2, "i")
    for colour in sorted(mesh.color_attributes, key=lambda colour: colour.name):
        digest.update(colour.name.encode())
        if colour.data_type == "BYTE_COLOR":
            values = np.empty(4 * len(colour.data), np.float32)
            colour.data.foreach_get("color_srgb", values)
            digest.update(np.rint(255.0 * values.astype(np.float64)).astype(np.uint8).tobytes())
        else:
            add(colour.data, "color", 4, "f")
    return digest.hexdigest()
