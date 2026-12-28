"""Relief POM decal faces whose host is another object's surface (WOR-2524, WOR-2528).

The exporter binds each POM decal face to a host in its own mesh (``docs/decomposed-export-
contract.md``, "Decal host split"): it sees one mesh at a time. The game blends a mesh decal
over the surface under each pixel, whatever object it belongs to: a lens frame sits in a hole
of the wing panel that the decal strip lies on, so the strip over the frame must take the
frame's host, not the wing paint the exporter found beside it.

This package pass runs after every object has its materials. One world-space ray tree holds
the host triangles of every rendered object. From each relief POM face, the same rays as the
exporter (down the face normal, up only when the ray down meets nothing, no further than the
face's size; through a triangle that faces away from the decal, WOR-2657) find the host. The
decal offset modifier draws a decal over a surface stored just above it, so the ray down starts at
the drawn decal: the top surface under it is the host (WOR-3163, WOR-3636), unless that is a
narrow part that crosses the face, or a far part of another object while the face's own mesh
is just above it (``_faces_over_others``).
A face whose first host is another object's surface moves to a slot that draws the clone of that
host material
(``relief_pom_host_binding.ensure_relief_pom_host_clone``), and its corners get that surface's
values in the ``starbreaker_decal_host_*`` layers (``HOST_LAYER_NAMES``); its own values in the
graph layers do not change. Faces over their own mesh, and faces no ray meets, keep the
exporter's binding. One ray per face cannot see a face that lies half over another object
(WOR-2594): first, a face whose sample points (inside it, and near each corner) meet the hosts
of more than one object is cut along those other objects' host borders
(``relief_pom_host_foreign_cut``), as the exporter cuts along its own mesh's borders, and so is a
neighbour that gets a corner from such a cut (WOR-3760); then the
tree is built again and each part binds by its own ray. Only an object with such a face gets its own copy of the mesh (the others
stay linked). The mesh records the slots this pass adds (``PROP_DECAL_FOREIGN_HOST_SLOTS``). A
palette rebuild gives those slots no .mtl ID (their mesh material is a generated clone), so it
leaves the old clone in them; ``_restore_generated_decal_host_variant_polygons`` moves their
faces back to the first slot of the decal, and E2-Lite can give that slot an object-wide host
variant. So the pass finds a relief face in any slot that draws the decal or a variant of it,
and puts each new clone in an added slot that holds no clone wanted now; an added slot left
with no face is emptied. Idempotent: the slot count stays the same over palette changes.
A cut and an overwritten host value cannot go back, so a swap from a paint table runs this pass on
the mesh from before it (``source_mesh.py``, WOR-3853). So does a change of a character's outfit (WOR-3920).

A clone is opaque, so it hides a light or a painted marking between the decal and its host. A
stamp that would do so takes no clone: its faces go to the slot of the decal itself, which
draws the multiply overlay (``relief_pom_host_foreign_cover.py``, WOR-3529). That overlay would
darken the glow of a light, so last, each face without a clone that lies over a light goes to a slot that
draws nothing (``relief_pom_over_light.py``, WOR-3689). A light that blends is no host; those have a
ray tree of their own (WOR-3725).

- ``bind_relief_pom_foreign_hosts(importer, package_root)`` -> faces bound to another
  object's host.
"""

from __future__ import annotations

from functools import partial
from typing import Any

from ..constants import (
    DECAL_OFFSET_MODIFIER_NAME, PROP_DECAL_FOREIGN_HOST_SLOTS, PROP_DECAL_HOST_SLOTS, PROP_HOLO_VOLUME_ID,
    PROP_KEEP_SOURCE_MESHES,
)
from ..relief_pom_host import host_corner_values
from ..source_mesh import forget_edited, own_mesh, record_shapes
from . import relief_pom_host_binding as binding
from .graph_emit import COLOR_ATTRIBUTE
from .relief_pom_host_foreign_cover import SAME_PLANE, Covers, grid_weights, light_lifts
from .relief_pom_host_foreign_cut import cut_at_foreign_borders
from .relief_pom_host_material import HOST_LAYER_NAMES, RELIEF_POM_HOST_MODE
from .relief_pom_over_light import blended_light_slots, faces_over_light, light_slots

#: How far a corner sample point moves toward the point inside the face, so that it lies
#: inside the face and not on an edge shared with the host border (WOR-2594).
_CORNER_INSET = 0.1

#: As ``_CORNER_INSET``, for the gap at a corner: near enough that the rest is inside the
#: tolerance of the cut (WOR-3706).
_GAP_INSET = 1e-4

#: How far (metres) a ray starts past a back face it went through, so that it does not meet
#: that face again: the tree holds single-precision points, about 1 um apart at a ship's
#: size (WOR-2657).
_PAST_BACK_FACE = 1e-5

#: The largest lift (metres) the exporter gives a decal (its ``LARGE_HULL_DECAL_LIFT``): a
#: surface farther below a decal than this is not one the decal lies on (WOR-3553, WOR-3764).
_LARGEST_DECAL_LIFT = 0.005


def _host_slots(importer: Any, obj: Any) -> dict[int, Any]:
    """Slot index -> material, for the slots of ``obj`` that a mesh decal can blend over. The card of
    a radar is light in the air, no surface; the exporter's are already here (WOR-3845)."""
    if obj.get(PROP_HOLO_VOLUME_ID):
        return {}
    return {
        index: slot.material
        for index, slot in enumerate(obj.material_slots)
        if importer._material_is_mesh_decal_host_candidate(slot.material)
    }


def _drawn_slots(importer: Any, obj: Any) -> dict[int, Any]:
    """Slot index -> material, for the slots of ``obj`` that draw no generated decal variant."""
    return {
        index: slot.material
        for index, slot in enumerate(obj.material_slots)
        if slot.material is not None and not importer._material_is_decal_host_variant(slot.material)
    }


def _relief_decal(importer: Any, material: Any) -> Any:
    """The relief-only decal (MeshDecal or Illum) that a slot material draws (the decal itself, or the decal of a
    generated host variant: a relief clone, or the object-wide variant E2-Lite gives a decal
    slot after a rebuild), or None."""
    if material is None:
        return None
    if importer._material_is_decal_host_variant(material):
        material = importer._decal_host_variant_base_material(material)
    return material if importer._relief_pom_multiplies_host(material) else None


def _world_host_tree(
    meshes: list[Any], host_slots: list[dict[int, Any]], lifted: bool = False
) -> tuple[Any, list[tuple[int, int, int]]]:
    """One world-space ray tree over the host triangles of every object of ``meshes``, and
    (object number, loop triangle index, material slot) of each tree triangle. Array reads: a ship has
    millions of triangles. Tree triangle normals face the side the game draws, also on an object
    placed with a mirror. ``lifted``: the slots are lights, each where the decal offset draws it."""
    import numpy as np
    from mathutils.bvhtree import BVHTree

    points, triangles, owners = [], [], []
    base = 0
    for number, obj in enumerate(meshes):
        mesh = obj.data
        if not host_slots[number] or not len(mesh.polygons):
            continue
        mesh.calc_loop_triangles()
        count = len(mesh.loop_triangles)
        polygon_of = np.empty(count, np.int32)
        mesh.loop_triangles.foreach_get("polygon_index", polygon_of)
        materials = np.empty(len(mesh.polygons), np.int32)
        mesh.polygons.foreach_get("material_index", materials)
        keep = np.flatnonzero(np.isin(materials[polygon_of], list(host_slots[number])))
        if not len(keep):
            continue
        corners = np.empty(3 * count, np.int32)
        mesh.loop_triangles.foreach_get("vertices", corners)
        corners = corners.reshape(-1, 3)[keep]
        co = np.empty(3 * len(mesh.vertices), np.float64)
        mesh.vertices.foreach_get("co", co)
        matrix = np.array(obj.matrix_world)
        used, local = np.unique(corners, return_inverse=True)
        places = co.reshape(-1, 3)[used] @ matrix[:3, :3].T + matrix[:3, 3]
        lifts = np.array(light_lifts(obj, used.tolist())) if lifted else np.zeros(len(used))
        if lifts.any():
            normals = np.array([mesh.vertices[v].normal for v in used.tolist()]) @ np.linalg.inv(matrix[:3, :3])
            places += normals / np.linalg.norm(normals, axis=1)[:, None] * lifts[:, None]
        points.append(places)
        local = local.reshape(-1, 3)
        if np.linalg.det(matrix[:3, :3]) < 0.0:
            # A mirror turns the winding round; keep tree normals on the side the game draws.
            local = local[:, ::-1]
        triangles.append(local + base)
        owners.extend((number, int(t), int(slot)) for t, slot in zip(keep, materials[polygon_of[keep]]))
        base += len(used)
    if not triangles:
        return None, []
    tree = BVHTree.FromPolygons(
        np.concatenate(points).tolist(), np.concatenate(triangles).tolist(), all_triangles=True
    )
    return tree, owners


def _face_size(mesh: Any, polygon: Any) -> float:
    """The largest distance of a corner from the first corner (the exporter's ray reach)."""
    first = mesh.vertices[polygon.vertices[0]].co
    return max((mesh.vertices[v].co - first).length for v in polygon.vertices)


def _points_inside(mesh: Any, faces: set[int]) -> dict[int, Any]:
    """A point inside each face: the centre of its largest loop triangle (the centre of a
    concave cut part can lie over the other host)."""
    best: dict[int, tuple[float, Any]] = {}
    for triangle in mesh.loop_triangles:
        face = triangle.polygon_index
        if face in faces and (face not in best or triangle.area > best[face][0]):
            best[face] = (triangle.area, triangle.center)
    return {face: center for face, (_area, center) in best.items()}


def _first_host(tree: Any, point: Any, normal: Any, reach: float, lift: float = 0.0) -> tuple[int, float] | None:
    """(tree triangle, distance) of the host that shows at a decal point (``_top_host``)."""
    hit = _top_host(tree, point, normal, reach, lift)
    return None if hit is None else (hit[0], abs(hit[1]))


def _top_host(tree: Any, point: Any, normal: Any, reach: float, lift: float) -> tuple[int, float] | None:
    """(tree triangle, how far under the point; negative: above it) of the host surface that shows
    at a decal point stored at ``point`` and drawn ``lift`` above it: the top one the decal is drawn
    over (WOR-3163). An opaque copy of a surface under that one hides it (WOR-3636). When nothing is
    there, the first one above. No further than ``reach``."""
    hit = _first_front(tree, point + normal * lift, normal, -normal, lift + reach)
    if hit is not None:
        return hit[0], hit[1] - lift
    hit = _first_front(tree, point, normal, normal, reach)
    return None if hit is None else (hit[0], -hit[1])


def _nearest_host(tree: Any, point: Any, normal: Any, reach: float, lift: float) -> tuple[int, float] | None:
    """As ``_top_host``, but the surface nearest the point: the one the decal was made for."""
    below = _first_front(tree, point, normal, -normal, reach)
    above = _first_front(tree, point, normal, normal, reach if below is None else min(lift, below[1]))
    return below if above is None else (above[0], -above[1])


def _host_at(
    tree: Any, owners: list[tuple[int, int, int]], host_slots: list[dict[int, Any]],
    point: Any, normal: Any, reach: float, lift: float,
) -> tuple[float, int, str] | None:
    """(how far under the point its host is (negative: above it), number of the object it is on, name of
    its material), or None without a host."""
    hit = _top_host(tree, point, normal, reach, lift)
    if hit is None:
        return None
    number, _triangle, slot = owners[hit[0]]
    return hit[1], number, host_slots[number][slot].name


def _first_front(tree: Any, point: Any, normal: Any, direction: Any, reach: float) -> tuple[int, float] | None:
    """(tree triangle, distance) of the first triangle along ``direction`` that faces the
    decal. One that faces away is the back of a surface, which the decal cannot blend over:
    the ray goes on through it (WOR-2657: a door lock decal 30 um under its own host, with
    the back of the airlock frame 19 mm below)."""
    start, gone = point, 0.0
    while gone < reach:
        location, hit_normal, index, distance = tree.ray_cast(start, direction, reach - gone)
        if index is None:
            break
        gone += distance
        if hit_normal.dot(normal) > 0.0:
            return index, gone
        # A two-sided surface: its front lies on the back just met, and the step past
        # that back would go past the front too (WOR-3163).
        for _location, near_normal, near, _distance in tree.find_nearest_range(location, _PAST_BACK_FACE):
            if near_normal.dot(normal) > 0.0:
                return near, gone
        start, gone = location + direction * _PAST_BACK_FACE, gone + _PAST_BACK_FACE
    return None


def _decal_lift(obj: Any) -> float:
    """How far above its stored faces the decal offset modifier draws a decal of ``obj``, in
    its own space. The modifier, not the exporter's property: the offset sliders and the
    template limit change only the modifier."""
    modifier = obj.modifiers.get(DECAL_OFFSET_MODIFIER_NAME)
    return modifier.strength if modifier is not None and modifier.show_render else 0.0  # off: no decal in this paint


def _face_rays(obj: Any, decal_faces: list[int]) -> Any:
    """(face, point inside it, world normal, reach, lift) of each decal face; reach and lift
    (see ``_first_host``) in world units."""
    mesh = obj.data
    matrix = obj.matrix_world
    normal_matrix = matrix.to_3x3().inverted_safe().transposed()
    scale = max(abs(s) for s in matrix.to_scale())
    lift = scale * _decal_lift(obj)
    mesh.calc_loop_triangles()
    for face, point in _points_inside(mesh, set(decal_faces)).items():
        polygon = mesh.polygons[face]
        yield face, point, (normal_matrix @ polygon.normal).normalized(), scale * _face_size(mesh, polygon), lift


def _face_triangles(obj: Any, face: int) -> list[tuple[list[Any], float]]:
    """(world corners, area) of each loop triangle of a face."""
    mesh, matrix = obj.data, obj.matrix_world
    polygon = mesh.polygons[face]
    # Blender stores them in polygon order, two less than the corners of each polygon.
    first = polygon.loop_start - 2 * face
    out = []
    for triangle in mesh.loop_triangles[first:first + polygon.loop_total - 2]:
        a, b, c = corners = [matrix @ mesh.vertices[v].co for v in triangle.vertices]
        out.append((corners, (b - a).cross(c - a).length))
    return out


def _faces_over_others(
    tree: Any, owners: list[tuple[int, int, int]], obj: Any, number: int, decal_faces: list[int],
    host_slots: list[dict[int, Any]],
) -> dict[int, tuple[int, int]]:
    """Decal face -> (object number, loop triangle) of the host under the point inside it, for
    the faces where that host is not on ``obj`` itself. The top surface there can be a narrow part
    that crosses the face over the one the decal was made for: it is the host only when its material
    shows on at least as much of the face as that of the nearest one (the exporter's ``host_under``,
    WOR-3532). A host farther below than the largest lift does not replace a surface of ``obj``
    itself within that lift above the face: the decal lies on that one (WOR-3764)."""
    matrix = obj.matrix_world
    largest_lift = _LARGEST_DECAL_LIFT * max(abs(s) for s in matrix.to_scale())

    def material(index: int) -> Any:
        return host_slots[owners[index][0]][owners[index][2]]

    out: dict[int, tuple[int, int]] = {}
    for face, point, normal, reach, lift in _face_rays(obj, decal_faces):
        hit = _top_host(tree, matrix @ point, normal, reach, lift)
        if hit is None:
            continue
        host, depth = hit
        near = _nearest_host(tree, matrix @ point, normal, reach, lift)
        if near is not None and material(near[0]) is not material(host):
            area_near = area_top = 0.0
            for corners, area in _face_triangles(obj, face):
                for weights in grid_weights():
                    sample = corners[0] * weights[0] + corners[1] * weights[1] + corners[2] * weights[2]
                    shown = _top_host(tree, sample, normal, reach, lift)
                    if shown is not None:
                        area_near += area * (material(shown[0]) is material(near[0]))
                        area_top += area * (material(shown[0]) is material(host))
            if area_near > area_top:
                host, depth = near
        if owners[host][0] == number:
            continue
        if depth > largest_lift:  # nothing lies between, so only a surface above can be nearer
            above = _first_front(tree, matrix @ point, normal, normal, largest_lift)
            if above is not None and owners[above[0]][0] == number:
                continue
        out[face] = owners[host][:2]
    return out


def _faces_across_others(
    tree: Any, owners: list[tuple[int, int, int]], obj: Any, number: int, decal_faces: list[int],
    light_tree: Any = None,
) -> dict[int, tuple[set[int], float]]:
    """Decal face -> (the other objects with a host under it, its decal-to-host gap in
    ``obj``'s space, from the stored face: the cut works on the stored mesh) for each face
    whose sample points (the point inside it, and each corner moved ``_CORNER_INSET`` of the way to that point) meet more than one host (object and
    material slot), at least one on another object: two host materials of one other object
    have a border too (WOR-2637). The gap is also measured at the corners themselves, over those
    same hosts: a border can meet the face there, where a sloped host is further away than under
    the sample points (WOR-3706). A border that no sample point sees (a thin strip of another
    host across the middle of the face) does not cut it, unless a light of ``light_tree`` is near:
    then a grid of points over the face counts too, so a lamp much smaller than the face cuts it
    (the wing lamps of the Gladiator, WOR-3689)."""
    mesh = obj.data
    matrix = obj.matrix_world
    scale = max(abs(s) for s in matrix.to_scale())
    out: dict[int, tuple[set[int], float]] = {}
    for face, point, normal, reach, lift in _face_rays(obj, decal_faces):
        corners = [mesh.vertices[v].co for v in mesh.polygons[face].vertices]

        def hosts_at(points: list[Any]) -> list[tuple[tuple[int, int], float]]:
            """The host and its distance for each of the world ``points`` that has one."""
            found = [_first_host(tree, p, normal, reach, lift) for p in points]
            return [((owners[hit[0]][0], owners[hit[0]][2]), hit[1]) for hit in found if hit is not None]

        samples = [matrix @ p for p in [point] + [co.lerp(point, _CORNER_INSET) for co in corners]]
        # The inner point is at most ``reach`` from any point of the face, a light as far again.
        if light_tree is not None and light_tree.find_nearest(samples[0], 2.0 * reach + lift)[0] is not None:
            samples += [
                a * u + b * v + c * w for (a, b, c), _area in _face_triangles(obj, face) for u, v, w in grid_weights()
            ]
        hits = hosts_at(samples)
        hosts = {host for host, _distance in hits}
        objects = {obj_number for obj_number, _slot in hosts}
        if len(hosts) > 1 and objects - {number}:
            hits += [hit for hit in hosts_at([matrix @ co.lerp(point, _GAP_INSET) for co in corners]) if hit[0] in hosts]
            out[face] = (objects - {number}, max(distance for _host, distance in hits) / scale)
    return out


def _layers(mesh: Any) -> list[tuple[str, str, int]]:
    """(graph layer, value property, width) of each graph layer with a host layer on
    ``mesh``. A missing host layer is made as a copy of its graph layer: a corner that
    binds nothing repeats its own value (the exporter's rule)."""
    out = []
    for name, host_name in HOST_LAYER_NAMES.items():
        if name == COLOR_ATTRIBUTE:
            layer = mesh.color_attributes.get(name)
            if layer is None or layer.domain != "CORNER":
                continue
            prop, width = "color", 4
            if mesh.color_attributes.get(host_name) is None:
                values = _read(layer, prop, width)
                mesh.color_attributes.new(host_name, layer.data_type, "CORNER")
                mesh.color_attributes[host_name].data.foreach_set(prop, values)
        else:
            if mesh.uv_layers.get(name) is None:
                continue
            prop, width = "uv", 2
            if mesh.uv_layers.get(host_name) is None:
                values = _read(mesh.uv_layers[name], prop, width)
                mesh.uv_layers.new(name=host_name, do_init=False)
                mesh.uv_layers[host_name].data.foreach_set(prop, values)
        out.append((name, prop, width))
    return out


def _collection(mesh: Any, prop: str) -> Any:
    return mesh.color_attributes if prop == "color" else mesh.uv_layers


def _read(layer: Any, prop: str, width: int) -> list[float]:
    values = [0.0] * (width * len(layer.data))
    layer.data.foreach_get(prop, values)
    return values


def _corner_values(mesh: Any, name: str, prop: str, width: int) -> list[float]:
    """The values of graph layer ``name`` on another mesh, per corner. A layer that mesh
    does not have reads as zero, as Blender gives its material; a point colour is read at
    each corner's vertex."""
    layer = _collection(mesh, prop).get(name)
    if layer is None:
        return [0.0] * (width * len(mesh.loops))
    if prop == "color" and layer.domain == "POINT":
        points = _read(layer, prop, width)
        out: list[float] = []
        for loop in mesh.loops:
            out.extend(points[width * loop.vertex_index:width * loop.vertex_index + width])
        return out
    return _read(layer, prop, width)


def _faces_by_mode(obj: Any, mode: str) -> set[int]:
    """The faces of ``obj`` that draw a generated decal variant of ``mode``."""
    slots = {
        index for index, slot in enumerate(obj.material_slots)
        if slot.material is not None and slot.material.get(binding.PROP_DECAL_VARIANT_MODE) == mode
    }
    return {p.index for p in obj.data.polygons if p.material_index in slots} if slots else set()


def _free_added_slots(obj: Any, mesh: Any, wanted: dict[int, Any]) -> list[int]:
    """The slots this pass added earlier that hold none of the ``wanted`` clones (after a
    palette rebuild they hold the clone of the old palette), and no face that stays: one that is
    not in ``wanted`` (face -> clone; the exporter adds slots for the hosts of a paint on the object
    itself, WOR-4186), or one of a clear slot."""
    clear = _faces_by_mode(obj, binding.RELIEF_POM_CLEAR_MODE)
    in_use = {p.material_index for p in mesh.polygons if p.index in clear or p.index not in wanted}
    added = [int(index) for index in mesh.get(PROP_DECAL_FOREIGN_HOST_SLOTS, [])]
    return [
        index for index in added
        if index < len(obj.material_slots)
        and index not in in_use
        and not any(obj.material_slots[index].material is clone for clone in wanted.values())
    ]


def _slot_for(obj: Any, mesh: Any, material: Any, free: list[int], replaced: list[Any]) -> int:
    """The slot of ``obj`` that draws ``material``. Else the first ``free`` added slot, which
    takes it (its old clone goes to ``replaced``); else a new mesh slot, recorded in
    ``PROP_DECAL_FOREIGN_HOST_SLOTS``."""
    for index, slot in enumerate(obj.material_slots):
        if slot.material is material:
            return index
    if free:
        index = free.pop(0)
        replaced.append(mesh.materials[index])
        mesh.materials[index] = material
        return index
    mesh.materials.append(material)
    index = len(mesh.materials) - 1
    mesh[PROP_DECAL_FOREIGN_HOST_SLOTS] = [*mesh.get(PROP_DECAL_FOREIGN_HOST_SLOTS, []), index]
    host_slots = list(mesh.get(PROP_DECAL_HOST_SLOTS, []))
    if host_slots:
        mesh[PROP_DECAL_HOST_SLOTS] = host_slots + [-1] * (len(mesh.materials) - len(host_slots))
    return index


def _bind_object(
    importer: Any,
    obj: Any,
    over: dict[int, tuple[int, int]],
    decal_of: dict[int, Any],
    meshes: list[Any],
    host_slots: list[dict[int, Any]],
) -> int:
    """Move the faces of ``over`` to the clone of their foreign host and give their corners
    that host's values. Returns the number of faces bound."""
    plan = []  # (face, clone, other object, loop triangle)
    for face, (number, triangle_index) in sorted(over.items()):
        other = meshes[number]
        triangle = other.data.loop_triangles[triangle_index]
        host = host_slots[number][other.data.polygons[triangle.polygon_index].material_index]
        clone = binding.ensure_relief_pom_host_clone(importer, decal_of[face], host)
        if clone is not None:
            plan.append((face, clone, other, triangle))
    if not plan:
        return 0
    mesh = own_mesh(obj)
    layers = _layers(mesh)
    data = {name: _read(_collection(mesh, prop)[HOST_LAYER_NAMES[name]], prop, width) for name, prop, width in layers}
    byte_color = (
        mesh.color_attributes.get(COLOR_ATTRIBUTE) is not None
        and mesh.color_attributes[COLOR_ATTRIBUTE].data_type == "BYTE_COLOR"
    )
    to_local = obj.matrix_world.inverted()
    sources: dict[str, dict[str, list[float]]] = {}
    free = _free_added_slots(obj, mesh, {face: clone for face, clone, _other, _triangle in plan})
    replaced: list[Any] = []
    bound = 0
    for face, clone, other, triangle in plan:
        polygon = mesh.polygons[face]
        corners = [tuple(mesh.vertices[mesh.loops[loop].vertex_index].co) for loop in polygon.loop_indices]
        matrix = to_local @ other.matrix_world
        positions = [tuple(matrix @ other.data.vertices[v].co) for v in triangle.vertices]
        if other.name not in sources:  # read each other mesh once
            sources[other.name] = {name: _corner_values(other.data, name, prop, width) for name, prop, width in layers}
        values = sources[other.name]
        try:
            moved = {
                name: host_corner_values(
                    corners, positions, [values[name][width * l:width * l + width] for l in triangle.loops]
                )
                for name, _prop, width in layers
            }
        except ValueError:  # a degenerate host triangle binds nothing
            continue
        for name, prop, width in layers:
            for loop, value in zip(polygon.loop_indices, moved[name]):
                if prop == "color" and byte_color:  # byte storage is 0..1
                    value = tuple(min(1.0, max(0.0, c)) for c in value)
                data[name][width * loop:width * loop + width] = value
        polygon.material_index = _slot_for(obj, mesh, clone, free, replaced)
        bound += 1
    for name, prop, _width in layers:
        _collection(mesh, prop)[HOST_LAYER_NAMES[name]].data.foreach_set(prop, data[name])
    used = {polygon.material_index for polygon in mesh.polygons}
    for index in free:  # an added slot no face uses keeps no stale clone
        if index not in used:
            replaced.append(mesh.materials[index])
            mesh.materials[index] = None
    for material in replaced:  # as a rebuild does with a slot material it replaces
        importer._remove_replaced_slot_material(material)
    return bound


def _is_character(importer: Any) -> bool:
    scene = getattr(getattr(getattr(importer, "package", None), "scene", None), "raw", None) or {}
    return bool((scene.get("root_entity") or {}).get("character"))


def _unbind(importer: Any, obj: Any, faces: set[int], decal_of: dict[int, Any]) -> None:
    """Move the ``faces`` that draw a host clone to the slot of their decal."""
    slots = obj.material_slots
    clones = {i for i, slot in enumerate(slots) if slot.material and importer._material_is_decal_host_variant(slot.material)}
    bound = [face for face in sorted(faces) if obj.data.polygons[face].material_index in clones]
    if bound:
        mesh = own_mesh(obj)
        for face in bound:
            mesh.polygons[face].material_index = _slot_for(obj, mesh, decal_of[face], [], [])


def _clear_over_lights(
    importer: Any, obj: Any, decal_of: dict[int, Any], tree: Any, owners: list[tuple[int, int, int]],
    lights: set[tuple[int, int]], blended: Any,
) -> None:
    """Move the relief faces without a host clone that lie over a light to a slot that draws
    nothing, and the faces of such a slot that lie over none to the slot of their decal. ``blended``:
    the ray tree of the lights that blend, where they are drawn, or None."""
    def light_at(point: Any, normal: Any, reach: float, lift: float) -> bool | None:
        hit = _top_host(tree, point, normal, reach, lift)
        # A card in the plane of the drawn decal is lifted with it, and lies over it.
        top = lift - 2.0 * SAME_PLANE
        card = None if blended is None else _first_front(blended, point + normal * top, normal, -normal, top + reach)
        if card is not None and (hit is None or card[1] - top < hit[1]):
            return True  # it lies between the drawn decal and the host
        return None if hit is None else (owners[hit[0]][0], owners[hit[0]][2]) in lights

    was_clear = _faces_by_mode(obj, binding.RELIEF_POM_CLEAR_MODE)
    over: set[int] = set()
    if lights or blended is not None:
        faces = sorted(set(decal_of) - _faces_by_mode(obj, RELIEF_POM_HOST_MODE))
        matrix = obj.matrix_world
        rays = ((face, matrix @ point, *rest) for face, point, *rest in _face_rays(obj, faces))
        over = faces_over_light(rays, partial(_face_triangles, obj), light_at)
    _unbind(importer, obj, was_clear - over, decal_of)
    if not over - was_clear:
        return
    mesh = own_mesh(obj)
    used = {polygon.material_index for polygon in mesh.polygons}
    free = [index for index in mesh.get(PROP_DECAL_FOREIGN_HOST_SLOTS, []) if index not in used]
    replaced: list[Any] = []
    for face in sorted(over - was_clear):
        clear = binding.ensure_relief_pom_clear_variant(importer, decal_of[face])
        mesh.polygons[face].material_index = _slot_for(obj, mesh, clear, free, replaced)
    for material in replaced:
        if material is not None:
            importer._remove_replaced_slot_material(material)


def _relief_faces(importer: Any, meshes: list[Any]) -> list[tuple[int, Any, dict[int, Any]]]:
    """(object number, object, relief face -> its decal) of each object with a relief face."""
    relief = []
    for number, obj in enumerate(meshes):
        decal_by_slot = {
            index: decal
            for index, slot in enumerate(obj.material_slots)
            if (decal := _relief_decal(importer, slot.material)) is not None
        }
        decal_of = {p.index: decal_by_slot[p.material_index] for p in obj.data.polygons if p.material_index in decal_by_slot}
        if decal_of:
            relief.append((number, obj, decal_of))
    return relief


def bind_relief_pom_foreign_hosts(importer: Any, package_root: Any) -> int:
    """Bind the relief POM decal faces whose first host is another object's surface; return
    the number of faces bound (see the module doc)."""
    meshes = [
        obj for obj in [package_root, *package_root.children_recursive]
        if getattr(obj, "type", None) == "MESH" and not obj.hide_render
    ]
    if _is_character(importer):
        package_root[PROP_KEEP_SOURCE_MESHES] = True
    forget_edited(meshes)
    host_slots = [_host_slots(importer, obj) for obj in meshes]
    relief = _relief_faces(importer, meshes)
    if not relief:
        return 0
    tree, owners = _world_host_tree(meshes, host_slots)
    if tree is None:
        return 0
    lights = light_slots(host_slots)
    blended_slots = blended_light_slots([_drawn_slots(importer, obj) for obj in meshes])
    light_tree, _owners = _world_host_tree(meshes, [
        {slot: m for slot, m in slots.items() if (n, slot) in lights} | blended_slots[n]
        for n, slots in enumerate(host_slots)
    ])
    cuts, borders = 0, {}
    for number, obj, decal_of in relief:  # cut first: the cut renumbers the faces it cuts
        faces = sorted(decal_of)
        while across := _faces_across_others(tree, owners, obj, number, faces, light_tree):
            corners = [polygon.loop_total for polygon in obj.data.polygons]
            made = cut_at_foreign_borders(obj, across, meshes, host_slots, borders)
            cuts += made
            # A cut that ends on a shared edge gives the face beyond it a corner there, on the
            # border: that face can now show a host no sample point met before (WOR-3760).
            faces = [f for f in faces if made and f not in across and obj.data.polygons[f].loop_total != corners[f]]
    if cuts:  # the tree's triangle numbers of a cut mesh are stale
        relief = _relief_faces(importer, meshes)
        tree, owners = _world_host_tree(meshes, host_slots)
    bound, covers = 0, None
    blended, _owners = _world_host_tree(meshes, blended_slots, lifted=True)
    for number, obj, decal_of in relief:
        over = _faces_over_others(tree, owners, obj, number, sorted(decal_of), host_slots)
        if over:
            covers = covers or Covers(importer, meshes, _world_host_tree)
            hidden = covers.hidden_faces(number, decal_of, over, partial(_host_at, tree, owners, host_slots))
            _unbind(importer, obj, hidden, decal_of)
            over = {face: host for face, host in over.items() if face not in hidden}
        if over:
            bound += _bind_object(importer, obj, over, decal_of, meshes, host_slots)
        _clear_over_lights(importer, obj, decal_of, tree, owners, lights, blended)
    record_shapes(meshes)
    return bound
