"""Move the host's corner values onto relief-only POM decal faces (WOR-1388, mesh step).

In the game a relief-only POM decal writes its normal and diffuse over the G-buffer of the
host surface under it, so the decal face shows the host's own texture, reflectance and gloss.
Cycles has no G-buffer: the decal face shades as a clone of the host material, and that
clone samples the host's textures through the layers the translated graphs read
(``graph_emit.UV_LAYERS``, ``graph_emit.COLOR_ATTRIBUTE``). So each decal corner gets the
host's value at its position in those layers, and the decal's own value moves to the
matching ``starbreaker_decal_*`` layer (``DECAL_LAYER_NAMES``), which the decal part of the
clone reads.

``restore_decal_values`` puts a decal face's own values back (a face that keeps the decal
material). ``nearest_host_triangles`` (read-only): one host triangle per decal face (the nearest
to the face centre); ``move_host_values`` moves their values, weights from
``runtime/relief_pom_host.py``; ``move_host_values_under_decals`` does both. Idempotent: an existing decal
layer already holds the decal's values and is kept. Edit a local mesh
(``BuildersMixin._local_mesh_for_edit``), or the change is not saved (WOR-1367).
"""

from __future__ import annotations

from typing import Any, Iterable

from ..relief_pom_host import host_corner_values, plane_barycentric
from .graph_emit import COLOR_ATTRIBUTE, UV_LAYERS

#: The layer holding the decal's own corner values, per layer the translated graphs read.
DECAL_LAYER_NAMES = {
    UV_LAYERS["uv"]: "starbreaker_decal_uv",
    UV_LAYERS["uv2"]: "starbreaker_decal_uv2",
    COLOR_ATTRIBUTE: "starbreaker_decal_color",
}


def _layer(mesh: Any, name: str, prop: str) -> Any:
    """A layer by name. Adding any layer can invalidate earlier references, so never keep one."""
    return mesh.uv_layers[name] if prop == "uv" else mesh.color_attributes[name]


def _read(layer: Any, prop: str, width: int) -> list[float]:
    values = [0.0] * (width * len(layer.data))
    layer.data.foreach_get(prop, values)
    return values


def _corner_layers(mesh: Any) -> list[tuple[str, str, int]]:
    """(graph layer name, value property, width) for each graph layer on the mesh. Makes the
    decal layer, a copy of the graph layer, the first time."""
    layers = []
    for name, decal_name in DECAL_LAYER_NAMES.items():
        if name == COLOR_ATTRIBUTE:
            layer = mesh.color_attributes.get(name)
            if layer is None or layer.domain != "CORNER":
                continue
            prop, width = "color", 4
            if mesh.color_attributes.get(decal_name) is None:
                values, data_type = _read(layer, prop, width), layer.data_type
                mesh.color_attributes.new(decal_name, data_type, "CORNER")
                _layer(mesh, decal_name, prop).data.foreach_set(prop, values)
        else:
            if mesh.uv_layers.get(name) is None:
                continue
            prop, width = "uv", 2
            if mesh.uv_layers.get(decal_name) is None:
                values = _read(mesh.uv_layers[name], prop, width)
                mesh.uv_layers.new(name=decal_name, do_init=False)
                _layer(mesh, decal_name, prop).data.foreach_set(prop, values)
        layers.append((name, prop, width))
    return layers


#: (host face, triangle vertex indices, triangle loop indices): the same in a copy of the mesh.
HostTriangle = tuple[int, tuple[int, ...], tuple[int, ...]]


def nearest_host_triangles(
    mesh: Any,
    decal_faces: Iterable[int],
    host_faces: Iterable[int],
) -> dict[int, HostTriangle]:
    """Decal face -> the host triangle nearest its centre. Reads the mesh only, so it can run
    on a linked mesh before deciding to copy it (WOR-2501). A decal face whose nearest host
    triangle is degenerate is not returned."""
    decal_faces = list(decal_faces)
    host_set = set(host_faces)
    if not decal_faces or not host_set:
        return {}
    from mathutils.bvhtree import BVHTree  # Blender only: the stub suite imports this module

    positions = [tuple(v.co) for v in mesh.vertices]
    mesh.calc_loop_triangles()
    triangles = [t for t in mesh.loop_triangles if t.polygon_index in host_set]
    if not triangles:
        return {}
    tree = BVHTree.FromPolygons(positions, [tuple(t.vertices) for t in triangles], all_triangles=True)
    found: dict[int, HostTriangle] = {}
    for face in decal_faces:
        _co, _normal, index, _dist = tree.find_nearest(mesh.polygons[face].center)
        if index is None:
            continue
        triangle = triangles[index]
        tri_positions = [positions[v] for v in triangle.vertices]
        try:
            plane_barycentric(tri_positions[0], *tri_positions)
        except ValueError:  # degenerate host triangle
            continue
        found[face] = (triangle.polygon_index, tuple(triangle.vertices), tuple(triangle.loops))
    return found


def move_host_values(mesh: Any, triangles: dict[int, HostTriangle]) -> None:
    """Give each decal face's corners the values of its host triangle at their position."""
    if not triangles:
        return
    layers = _corner_layers(mesh)
    positions = [tuple(v.co) for v in mesh.vertices]
    # Source values: the decal layers hold the decal's own; the graph layers hold the host's.
    values = [(_read(_layer(mesh, name, prop), prop, width), prop, width) for name, prop, width in layers]
    color = mesh.color_attributes.get(COLOR_ATTRIBUTE)
    byte_color = color is not None and color.data_type == "BYTE_COLOR"
    for face, (_host, tri_vertices, tri_loops) in triangles.items():
        polygon = mesh.polygons[face]
        corners = [positions[mesh.loops[loop].vertex_index] for loop in polygon.loop_indices]
        tri_positions = [positions[v] for v in tri_vertices]
        moved = [
            host_corner_values(corners, tri_positions, [data[width * loop:width * loop + width] for loop in tri_loops])
            for data, _prop, width in values
        ]
        for (data, prop, width), corner_values in zip(values, moved):
            for loop, value in zip(polygon.loop_indices, corner_values):
                if prop == "color" and byte_color:  # byte storage is 0..1; extrapolation can leave it
                    value = tuple(min(1.0, max(0.0, c)) for c in value)
                data[width * loop:width * loop + width] = value
    for (name, prop, _width), (data, _p, _w) in zip(layers, values):
        _layer(mesh, name, prop).data.foreach_set(prop, data)


def move_host_values_under_decals(
    mesh: Any,
    decal_faces: Iterable[int],
    host_faces: Iterable[int],
) -> dict[int, int]:
    """Give each decal face's corners the host values under them; return decal face -> host face.

    A decal face whose nearest host triangle is degenerate is left unchanged and not returned."""
    triangles = nearest_host_triangles(mesh, decal_faces, host_faces)
    move_host_values(mesh, triangles)
    return {face: triangle[0] for face, triangle in triangles.items()}


def restore_decal_values(mesh: Any, decal_faces: Iterable[int]) -> int:
    """Put the decal's own values back in the graph layers of ``decal_faces``: a face that does
    not draw a host clone reads them there. Returns the number of faces changed (0 when the
    mesh has no decal layers)."""
    faces = list(decal_faces)
    changed = 0
    for name, decal_name in DECAL_LAYER_NAMES.items():
        prop, width = ("color", 4) if name == COLOR_ATTRIBUTE else ("uv", 2)
        collection = mesh.color_attributes if prop == "color" else mesh.uv_layers
        if collection.get(name) is None or collection.get(decal_name) is None:
            continue
        own = _read(_layer(mesh, decal_name, prop), prop, width)
        data = _read(_layer(mesh, name, prop), prop, width)
        for face in faces:
            for loop in mesh.polygons[face].loop_indices:
                data[width * loop:width * loop + width] = own[width * loop:width * loop + width]
        _layer(mesh, name, prop).data.foreach_set(prop, data)
        changed = len(faces)
    return changed
