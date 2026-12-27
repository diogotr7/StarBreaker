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
