"""The mesh part of ``dump_node_data.py``: ``mesh_objects.json`` (WOR-3712).

The exporter writes the fog volumes and the radar holograms into ``scene.blend``. ``mesh_objects``
gives what Blender and the add-on make for them:

- ``object``: the fields of a new mesh object that are not zero; ``mesh``: those of a new mesh.
  Without pointers, counts and the random colour seed of the face sets: the exporter sets these;
- ``shapes``: the meshes of ``importer/fog_volumes.py`` (``fog_box``, ``fog_ellipsoid``) and of
  ``importer/holo_volumes.py`` (``holo_card``: radius 1, a square canvas), as the add-on's own
  functions make them. ``vertices``, ``faces``, and each other attribute with its values.

``bmesh.ops`` numbers the faces differently on every run, so a face starts at its lowest vertex and
the faces go in the order of their vertices (``ready_file_mesh.stable_orders``). The exporter makes
the edges.
"""

from __future__ import annotations

import tempfile
from pathlib import Path
from typing import Any

import bpy
from blend_dna import BlendFile, Struct, short_float
from ready_file_mesh import SKIPPED, stable_orders
from starbreaker_addon.runtime.importer.fog_volumes import _fog_mesh
from starbreaker_addon.runtime.importer.holo_volumes import _card_mesh

_SHAPES = {
    "fog_box": lambda name: _fog_mesh(name, "box"),
    "fog_ellipsoid": lambda name: _fog_mesh(name, "ellipsoid"),
    "holo_card": lambda name: _card_mesh(name, 1.0, 1.0),
}
#: ``vertices`` and ``faces`` have these.
_TOPOLOGY = ("position", ".edge_verts", ".corner_vert", *SKIPPED)
#: Set by the exporter, or random.
_NOT_DUMPED = {"id", "totvert", "totedge", "totpoly", "totloop", "totcol", "actcol", "attribute_storage", "face_sets_color_seed"}


def mesh_objects() -> dict[str, Any]:
    shapes = {name: make(name) for name, make in _SHAPES.items()}
    mesh = shapes["fog_box"]
    obj = bpy.data.objects.new("new", mesh)
    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder) / "mesh.blend"
        bpy.data.libraries.write(str(path), {obj}, compress=False)
        file = BlendFile(path)
    return {
        "object": _fields(file.blocks("OB")[0]),
        "mesh": _fields(file.blocks("ME")[0]),
        "shapes": {name: _shape(mesh) for name, mesh in shapes.items()},
    }


def _fields(data: Struct) -> dict[str, Any]:
    return {name: value for name, item in data.plain().items()
            if name not in _NOT_DUMPED and (value := _not_zero(item)) is not None}


def _not_zero(value: Any) -> Any:
    """``value`` without the zeros and the pointers, or ``None`` when nothing is left."""
    if isinstance(value, dict):
        if "pointer_to" in value:
            return None
        return {name: kept for name, item in value.items() if (kept := _not_zero(item)) is not None} or None
    if isinstance(value, list) and any(isinstance(item, dict) for item in value):
        raise ValueError("the dump does not write an array of structs")
    return value if (any(value) if isinstance(value, list) else value) else None


def _shape(mesh: Any) -> dict[str, Any]:
    orders = stable_orders(mesh)
    corners = [mesh.loops[index].vertex_index for index in orders["CORNER"]]
    faces, start = [], 0
    for index in orders["FACE"]:
        total = mesh.polygons[index].loop_total
        faces.append(corners[start:start + total])
        start += total
    return {
        "vertices": [_value(vertex.co) for vertex in mesh.vertices],
        "faces": faces,
        "attributes": {
            item.name: {"type": item.data_type, "domain": item.domain, "values": _values(item, orders)}
            for item in mesh.attributes if not item.name.startswith(_TOPOLOGY)
        },
    }


def _values(attribute: Any, orders: dict[str, Any]) -> list[Any]:
    data = attribute.data
    field = "vector" if hasattr(data[0], "vector") else "value"
    order = orders.get(attribute.domain, range(len(data)))
    return [_value(getattr(data[index], field)) for index in order]


def _value(value: Any) -> Any:
    if hasattr(value, "__len__"):
        return [_value(item) for item in value]
    return short_float(value) if isinstance(value, float) else value
