"""Decal meshes of projected decals (WOR-1630): receiver faces cut to a projector box.

``ReceiverSource`` reads a receiver object once, evaluated (its modifiers applied, so
the faces and normals are the ones that render): positions, corners, faces, the
corner normals and every user attribute. ``ReceiverSource.cut`` takes the faces of the
allowed material slots that reach one projector box (numpy rejects the rest), cuts
them to the box (``projected_decal_geometry.clip_to_box``) and builds a mesh in the
receiver's local space:

* every corner value follows the cut's weights: UV maps, colour attributes (the
  translated graphs read ``Color``), other point and corner attributes; face
  attributes copy; the corner normals become custom normals, so the cut shades as
  the receiver;
* each face moves ``lift`` metres (world) along its normal: the decal draws above the
  receiver and the decals under it, with no depth fight (``PROJECTOR_DECAL_LIFT``).

The materials are the caller's (``importer/projected_decals.py``): the mesh lists the
receiver slots it used, in order. ``decal_object`` puts a mesh on its receiver,
``remove_decal_geometry`` removes a run's objects, meshes, materials, chain groups and receiver groups.
"""

from __future__ import annotations

from typing import Any, Sequence

import bpy
import numpy as np

from .. import projected_decal_geometry as pdg
from ..constants import PROP_AREA_RECEIVERS, PROP_DECAL_PROJECTOR, PROP_INSTANCE_GLOW_JSON, PROP_INSTANCE_GLOW_RGB
from ..receiver_groups import remove_unused_receiver_groups

#: ``data_type`` -> (property of an attribute value, components, numpy type, interpolated).
_ATTRIBUTE_TYPES = {
    "FLOAT": ("value", 1, "float32", True),
    "FLOAT2": ("vector", 2, "float32", True),
    "FLOAT_VECTOR": ("vector", 3, "float32", True),
    "FLOAT_COLOR": ("color", 4, "float32", True),
    "BYTE_COLOR": ("color", 4, "float32", True),
    "INT": ("value", 1, "int32", False),
    "INT8": ("value", 1, "int32", False),
    "BOOLEAN": ("value", 1, "bool", False),
    "INT32_2D": ("value", 2, "int32", False),
}
#: Rebuilt by ``cut_decal_mesh`` itself (or by Blender), never copied.
_REBUILT = {"position", "material_index", "custom_normal", "sharp_face", "sharp_edge"}


def _matrix(matrix: Any) -> np.ndarray:
    return np.array([[float(matrix[r][c]) for c in range(4)] for r in range(4)], dtype=np.float64)


class ReceiverSource:
    """One receiver as rendered (evaluated mesh), read into arrays."""

    def __init__(self, obj: Any, depsgraph: Any) -> None:
        evaluated = obj.evaluated_get(depsgraph)
        mesh = evaluated.to_mesh()
        try:
            count = len(mesh.vertices)
            self.positions = np.empty(count * 3, dtype=np.float64)
            mesh.vertices.foreach_get("co", self.positions)
            self.positions = self.positions.reshape(count, 3)
            loops = len(mesh.loops)
            self.corner_vert = np.empty(loops, dtype=np.int64)
            mesh.loops.foreach_get("vertex_index", self.corner_vert)
            faces = len(mesh.polygons)
            self.loop_start = np.empty(faces, dtype=np.int64)
            self.loop_total = np.empty(faces, dtype=np.int64)
            self.material_index = np.empty(faces, dtype=np.int64)
            mesh.polygons.foreach_get("loop_start", self.loop_start)
            mesh.polygons.foreach_get("loop_total", self.loop_total)
            mesh.polygons.foreach_get("material_index", self.material_index)
            self.corner_normals = np.empty(loops * 3, dtype=np.float64)
            mesh.corner_normals.foreach_get("vector", self.corner_normals)
            self.corner_normals = self.corner_normals.reshape(loops, 3)
            self.uv_maps = [layer.name for layer in mesh.uv_layers]
            self.active_uv = mesh.uv_layers.active.name if mesh.uv_layers.active is not None else None
            self.render_uv = next((layer.name for layer in mesh.uv_layers if layer.active_render), None)
            colors = mesh.color_attributes
            self.active_color = colors.active_color_name if colors.active_color is not None else None
            self.default_color = colors.default_color_name if len(colors) else None
            self.attributes: list[tuple[str, str, str, np.ndarray]] = []
            for attribute in mesh.attributes:
                kind = _ATTRIBUTE_TYPES.get(attribute.data_type)
                if (attribute.name.startswith(".") or attribute.name in _REBUILT or kind is None
                        or attribute.domain not in ("POINT", "CORNER", "FACE")):
                    continue
                prop, width, dtype, _ = kind
                values = np.empty(len(attribute.data) * width, dtype=dtype)
                attribute.data.foreach_get(prop, values)
                self.attributes.append((attribute.name, attribute.domain, attribute.data_type, values.reshape(-1, width)))
        finally:
            evaluated.to_mesh_clear()
        self.world = _matrix(obj.matrix_world)

    def cut(self, name: str, box_world: Any, slots: Sequence[int], lift: float) -> tuple[Any, list[int]] | None:
        """The decal mesh of one projector box (``None``: no face of ``slots`` reaches it) and
        the receiver slot of each of its material slots."""
        to_box = np.linalg.inv(_matrix(box_world)) @ self.world
        local = self.positions @ to_box[:3, :3].T + to_box[:3, 3]
        codes = np.zeros(len(local), dtype=np.int64)
        for axis in range(3):
            codes |= (local[:, axis] > 1.0).astype(np.int64) << (2 * axis)
            codes |= (local[:, axis] < -1.0).astype(np.int64) << (2 * axis + 1)
        if not len(self.loop_start):
            return None
        corner_codes = codes[self.corner_vert]
        shared = np.bitwise_and.reduceat(corner_codes, self.loop_start)
        either = np.bitwise_or.reduceat(corner_codes, self.loop_start)
        allowed = np.isin(self.material_index, np.asarray(list(slots), dtype=np.int64)) & (self.loop_total >= 3)
        # Faces inside the box keep their corners; only faces across a box plane are cut.
        whole = np.nonzero(allowed & (either == 0))[0]
        crossing = np.nonzero(allowed & (shared == 0) & (either != 0))[0]
        whole_corners = np.concatenate([np.arange(s, s + n) for s, n in zip(self.loop_start[whole], self.loop_total[whole])]) \
            if len(whole) else np.zeros(0, dtype=np.int64)
        sources: list[int] = whole_corners.tolist()  # flattened (output corner, source corner, weight)
        targets: list[int] = list(range(len(whole_corners)))
        weights: list[float] = [1.0] * len(whole_corners)
        faces: list[tuple[int, int]] = list(zip(whole.tolist(), self.loop_total[whole].tolist()))  # (source face, corners)
        corners = len(whole_corners)
        for face in crossing.tolist():
            start, total = int(self.loop_start[face]), int(self.loop_total[face])
            cut = pdg.clip_to_box(local[self.corner_vert[start:start + total]].tolist())
            if not cut:
                continue
            for corner in cut:
                for source, weight in corner.items():
                    sources.append(start + source)
                    targets.append(corners)
                    weights.append(weight)
                corners += 1
            faces.append((face, len(cut)))
        if not faces:
            return None
        sources_a, targets_a = np.asarray(sources, dtype=np.int64), np.asarray(targets, dtype=np.int64)
        weights_a = np.asarray(weights, dtype=np.float64)[:, None]

        def interpolate(values: np.ndarray) -> np.ndarray:
            out = np.zeros((corners, values.shape[1]), dtype=np.float64)
            np.add.at(out, targets_a, values[sources_a] * weights_a)
            return out

        def dominant(values: np.ndarray) -> np.ndarray:
            order = np.lexsort((-weights_a[:, 0], targets_a))  # per output corner, heaviest first
            first = order[np.r_[True, targets_a[order][1:] != targets_a[order][:-1]]]
            return values[sources_a[first]]

        positions = interpolate(self.positions[self.corner_vert])
        normals = interpolate(self.corner_normals)
        normals /= np.maximum(np.linalg.norm(normals, axis=1, keepdims=True), 1e-12)
        face_sources = np.asarray([face for face, _ in faces])
        sizes = np.asarray([size for _, size in faces])
        starts = np.concatenate(([0], np.cumsum(sizes)[:-1]))
        # Lift each face along its normal by ``lift`` in world units (the receiver may be scaled).
        # Newell's normal of each face.
        following = np.arange(corners) + 1
        following[starts + sizes - 1] = starts
        a, b = positions, positions[following]
        terms = np.stack([(a[:, 1] - b[:, 1]) * (a[:, 2] + b[:, 2]), (a[:, 2] - b[:, 2]) * (a[:, 0] + b[:, 0]),
                          (a[:, 0] - b[:, 0]) * (a[:, 1] + b[:, 1])], axis=1)
        face_normals = np.add.reduceat(terms, starts)
        inverse = np.linalg.inv(self.world[:3, :3])
        world_normals = face_normals @ inverse  # (M^-T n) for each row n
        lengths = np.linalg.norm(world_normals, axis=1, keepdims=True)
        lifts = np.where(lengths > 0.0, world_normals / np.maximum(lengths, 1e-30) * lift, 0.0) @ inverse.T
        positions += np.repeat(lifts, sizes, axis=0)
        mesh = bpy.data.meshes.new(name)
        mesh.from_pydata(positions.tolist(), [], [range(s, s + n) for s, n in zip(starts.tolist(), sizes.tolist())])
        mesh.update(calc_edges=True)
        used = sorted(set(self.material_index[face_sources].tolist()))
        remap = {slot: index for index, slot in enumerate(used)}
        mesh.polygons.foreach_set("material_index", np.asarray([remap[s] for s in self.material_index[face_sources].tolist()], dtype=np.int32))
        for attribute_name, domain, data_type, values in self.attributes:
            prop, width, dtype, smooth = _ATTRIBUTE_TYPES[data_type]
            if domain == "FACE":
                out = values[face_sources]
            else:
                per_corner = values[self.corner_vert] if domain == "POINT" else values
                out = interpolate(per_corner) if smooth else dominant(per_corner)
            if attribute_name in self.uv_maps:
                mesh.uv_layers.new(name=attribute_name)
                target = mesh.attributes[attribute_name]
            else:  # a point attribute stays on the points: each output corner has its own point
                target = mesh.attributes.new(attribute_name, data_type, domain)
            target.data.foreach_set(prop, np.ascontiguousarray(out, dtype=dtype).ravel())
        if self.active_uv is not None and self.active_uv in mesh.uv_layers:
            mesh.uv_layers.active = mesh.uv_layers[self.active_uv]
        if self.render_uv is not None and self.render_uv in mesh.uv_layers:
            mesh.uv_layers[self.render_uv].active_render = True
        if self.active_color is not None and self.active_color in mesh.color_attributes:
            mesh.color_attributes.active_color_name = self.active_color
        if self.default_color is not None and self.default_color in mesh.color_attributes:
            mesh.color_attributes.default_color_name = self.default_color
        mesh.normals_split_custom_set(normals.tolist())
        mesh.update()
        return mesh, used


def decal_object(mesh: Any, receiver: Any, key: str) -> Any:
    """The decal mesh object: on the receiver (its frame), in the receiver's collection."""
    obj = bpy.data.objects.new(mesh.name, mesh)
    # Not an area-light receiver set (``area_lights.py``): those are out of the scene and rebuilt.
    collections = [c for c in receiver.users_collection if not c.get(PROP_AREA_RECEIVERS)] or [bpy.context.scene.collection]
    collections[0].objects.link(obj)
    obj.parent = receiver
    obj.matrix_parent_inverse.identity()
    obj.matrix_basis.identity()
    obj[PROP_DECAL_PROJECTOR] = key
    # The object-level input of the receiver's material: its instance glow (an Attribute node,
    # Object), with its source, so ``apply_light_state`` switches the decal with the receiver.
    for name in (PROP_INSTANCE_GLOW_JSON, PROP_INSTANCE_GLOW_RGB):
        if name in receiver:
            obj[name] = receiver[name]
    # The receiver under it casts the same shadow; a second caster 1 mm above it would only
    # add a sliver of shadow at grazing light.
    obj.visible_shadow = False
    return obj


def remove_decal_geometry(package_root: Any) -> None:
    """Remove the decal mesh objects under the package root, their meshes and the decal
    materials no one uses any more."""
    materials = set()
    for obj in [o for o in package_root.children_recursive if o.get(PROP_DECAL_PROJECTOR)]:
        mesh = obj.data
        materials.update(m for m in mesh.materials if m is not None)
        # A raised sheet is on the slot of the object, not on the mesh (``raised_sheets.py``).
        materials.update(slot.material for slot in obj.material_slots if slot.material is not None)
        bpy.data.objects.remove(obj)
        if mesh.users == 0:
            bpy.data.meshes.remove(mesh)
    for material in materials:
        if material.get(PROP_DECAL_PROJECTOR) and material.users == 0:
            bpy.data.materials.remove(material)
    for tree in [t for t in bpy.data.node_groups if t.get(PROP_DECAL_PROJECTOR) and t.users == 0]:
        bpy.data.node_groups.remove(tree)
    remove_unused_receiver_groups()
