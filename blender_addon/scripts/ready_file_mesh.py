"""Mesh part of ``ready_file_snapshot.py``: a digest of each attribute that does not depend on
how the faces, the edges, and the corners inside a face are numbered.

``bmesh.ops`` can number the faces and edges of one shape differently on every run, and start a
face at another corner. So a face starts at its lowest vertex, and faces and edges go in the
order of their vertices; what belongs to a face (its material slot too) goes with it. The order
of the vertices and the winding of a face stay as saved. Vertex groups go by name, not by number.
"""

from __future__ import annotations

import hashlib

import numpy as np

# Editor selection and hiding are not part of the result. The edge of a corner follows from
# its vertices.
SKIPPED = (".select", ".hide", ".uv_select", ".corner_edge")


def _ints(collection, field: str, width: int = 1):
    data = np.zeros(len(collection) * width, dtype=np.int32)
    collection.foreach_get(field, data)
    return data


def stable_orders(mesh) -> dict[str, object]:
    """Attribute domain -> the element order that is the same for every numbering."""
    edges = np.sort(_ints(mesh.edges, "vertices", 2).reshape(-1, 2), axis=1)
    start, total = _ints(mesh.polygons, "loop_start"), _ints(mesh.polygons, "loop_total")
    face = np.repeat(np.arange(len(total)), total)
    vertex = _ints(mesh.loops, "vertex_index")
    lowest = np.lexsort((vertex, face))[start] - start
    place = np.arange(len(face)) - start[face]
    corners = start[face] + (place + lowest[face]) % total[face]
    first, second, third = (vertex[corners[start + step]] for step in range(3))
    faces = np.lexsort((third, second, first))
    rank = np.empty_like(faces)
    rank[faces] = np.arange(len(faces))
    return {
        "FACE": faces,
        "EDGE": np.lexsort((edges[:, 1], edges[:, 0])),
        "CORNER": corners[np.lexsort((place, rank[face]))],
    }


def attribute_digest(attribute, orders: dict[str, object]) -> str | None:
    count = len(attribute.data)
    if not count:
        return None
    order = orders.get(attribute.domain)
    field = next((f for f in ("value", "vector", "color") if hasattr(attribute.data[0], f)), None)
    first = getattr(attribute.data[0], field) if field else None
    if field is None or isinstance(first, (str, bytes)):
        values = [getattr(d, field, None) if field else None for d in attribute.data]
        values = values if order is None else [values[index] for index in order]
        return hashlib.sha256(repr(values).encode()).hexdigest()
    width = len(first) if hasattr(first, "__len__") else 1
    kind = np.bool_ if isinstance(first, bool) else np.int32 if isinstance(first, int) else np.float32
    if attribute.data_type == "FLOAT4X4":
        width = 16
    elif attribute.data_type == "INT32_2D":
        kind = np.int32
    data = np.zeros(count * width, dtype=kind)
    attribute.data.foreach_get(field, data)
    data = data.reshape(count, width)
    if attribute.name == ".edge_verts":
        data = np.sort(data, axis=1)
    return hashlib.sha256((data if order is None else data[order]).tobytes()).hexdigest()


def vertex_groups(obj) -> dict[str, list]:
    """Group name -> how many vertices it has, and a digest of those vertices and their weights."""
    names = [group.name for group in obj.vertex_groups]
    if not names:
        return {}
    # Blender has no ``foreach_get`` for weights.
    rows = [(item.group, vertex.index, item.weight) for vertex in obj.data.vertices for item in vertex.groups]
    data = np.array(rows, dtype=[("group", np.int32), ("vertex", np.int32), ("weight", np.float32)])
    out = {}
    for number, name in enumerate(names):
        members = data[data["group"] == number]
        digest = hashlib.sha256(members["vertex"].tobytes() + members["weight"].tobytes()).hexdigest()
        out[name] = [len(members), digest]
    return out


def geometry(mesh) -> dict[str, object]:
    """What the snapshot holds of the shape, and of the material slot of each face."""
    orders = stable_orders(mesh)
    slots = _ints(mesh.polygons, "material_index")[orders["FACE"]]
    corners = _ints(mesh.polygons, "loop_total")[orders["FACE"]]
    attributes = {
        item.name: [item.domain, item.data_type, len(item.data), attribute_digest(item, orders)]
        for item in mesh.attributes
        if item.name != "material_index" and not item.name.startswith(SKIPPED)
    }
    return {
        "faces": len(slots), "corners_per_face": hashlib.sha256(corners.tobytes()).hexdigest(),
        "faces_per_slot": {str(k): int(v) for k, v in zip(*np.unique(slots, return_counts=True))},
        "face_slots": hashlib.sha256(slots.tobytes()).hexdigest(), "attributes": attributes,
    }
