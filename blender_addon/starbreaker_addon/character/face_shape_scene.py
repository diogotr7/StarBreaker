"""The live face shape on the character in the scene (WOR-1672).

`face_shape.py` has the maths; this module puts its result on the package's
objects. `show(root, weights)` moves the head, eyes and teeth (positions and
custom normals) and the visible fitted parts (hair, brows, lashes, ...: the head's
move plus their joints' offsets): the live part of a slider drag. `settle(root)` does the rest once the drag ends:
the head's expression shape keys (absolute positions: each moves by the
change of the neutral face) and the hidden fitted parts (the head-wear hair
variants, the other face choices). `apply_to_rig(root)` moves the bone rest
positions (edit mode) by the joint offsets of the change since the rig's
weights (the export bakes the file's).

The weights are saved on the package root as JSON (a list per face part of
`[head, weight]`): `starbreaker_face_weights` (the meshes), `..._keys` (the
shape keys and hidden parts) and `..._rig` (the bone rest positions); a
missing one means the file's weights, the state of the export. A mesh linked
from a `Data/` library is made local before its first edit, or a save drops
the edit (blender_addon/AGENTS.md, WOR-1367).
"""

from __future__ import annotations

import json
from pathlib import Path

import bpy
import numpy as np

from ..runtime.constants import PROP_ENTITY_NAME, PROP_EXPORT_ROOT, PROP_SCENE_PATH
from ..runtime.container_scope import own_objects
from . import face_shape as fs
from .picture import armature_of

PROP_WEIGHTS = "starbreaker_face_weights"
PROP_KEYS = "starbreaker_face_keys"
PROP_RIG = "starbreaker_face_rig"

_shapes: dict[str, tuple[float, fs.FaceShape | None]] = {}
_triangles: dict[str, np.ndarray] = {}


class FaceShapeError(RuntimeError):
    """The face shape cannot be put on the character (a plain message)."""


def scene_path(root: bpy.types.Object | None) -> Path | None:
    if root is None or not root.get(PROP_SCENE_PATH):
        return None
    return Path(bpy.path.abspath(str(root.get(PROP_EXPORT_ROOT) or ""))) / str(root.get(PROP_SCENE_PATH))


def face_shape(root: bpy.types.Object | None) -> fs.FaceShape | None:
    """The face shape data of the character of `root` (read once per file change), or None."""
    path = scene_path(root)
    try:
        mtime = path.stat().st_mtime if path else None
    except OSError:
        mtime = None
    if mtime is None:
        return None
    cached = _shapes.get(str(path))
    if cached is None or cached[0] != mtime:
        cached = (mtime, fs.FaceShape.load(path))
        _shapes[str(path)] = cached
    return cached[1]


def _weights(root: bpy.types.Object, prop: str, shape: fs.FaceShape) -> list[list[tuple[int, float]]]:
    text = root.get(prop)
    if not text:
        return shape.file_weights()
    return [[(int(h), float(w)) for h, w in part] for part in json.loads(text)]


def weights(root: bpy.types.Object, shape: fs.FaceShape) -> list[list[tuple[int, float]]]:
    """The weights the character's meshes show."""
    return _weights(root, PROP_WEIGHTS, shape)


def _coef(shape: fs.FaceShape, weights) -> np.ndarray:
    return fs.coefficients(fs.dna_matrix(weights, shape.num_heads))


def mesh_objects(root: bpy.types.Object, mesh: fs.Mesh) -> list[bpy.types.Object]:
    """The objects of the package that draw `mesh` (its entity, its vertex count)."""
    return [o for o in own_objects(root)
            if o.type == "MESH" and o.get(PROP_ENTITY_NAME) == mesh.entity and len(o.data.vertices) == mesh.vertices]


def _local_mesh(obj: bpy.types.Object) -> bpy.types.Mesh:
    if obj.data.library is not None:
        linked = obj.data
        local = next((m for m in bpy.data.meshes if m.library is None and m.get("starbreaker_local_of") == linked.name_full), None)
        if local is None:
            local = linked.copy()
            local["starbreaker_local_of"] = linked.name_full
        obj.data = local
    return obj.data


def _write_positions(obj: bpy.types.Object, positions: np.ndarray) -> None:
    mesh = _local_mesh(obj)
    flat = positions.astype(np.float32).ravel()
    mesh.vertices.foreach_set("co", flat)
    if mesh.shape_keys is not None:
        mesh.shape_keys.reference_key.data.foreach_set("co", flat)
    mesh.update()


def _triangles_of(mesh: bpy.types.Mesh) -> np.ndarray:
    tris = _triangles.get(mesh.name_full)
    if tris is None or (tris.size and tris.max() >= len(mesh.vertices)):
        mesh.calc_loop_triangles()
        tris = np.empty(len(mesh.loop_triangles) * 3, dtype=np.int32)
        mesh.loop_triangles.foreach_get("vertices", tris)
        tris = tris.reshape(-1, 3)
        _triangles[mesh.name_full] = tris
    return tris


def _write_normals(obj: bpy.types.Object, shape: fs.FaceShape, mesh: fs.Mesh, positions: np.ndarray) -> None:
    if not mesh.spec.get("normals"):
        return
    data = obj.data
    normals = fs.transfer_normals(shape.array(mesh.spec["base"]), positions, _triangles_of(data),
                                  shape.array(mesh.spec["normals"]), shape.array(mesh.spec["weld"]))
    data.normals_split_custom_set_from_vertices(normals.astype(np.float32))


def show(root: bpy.types.Object, new_weights, live: bool = True) -> fs.FaceShape:
    """Put `new_weights` on the head, eyes, teeth and visible fitted parts (all fitted parts if not `live`)."""
    shape = face_shape(root)
    if shape is None:
        raise FaceShapeError("This character has no face shape data: export it again")
    coef = _coef(shape, new_weights)
    joint_move = fs.joint_moves(shape, coef)
    head_move = None
    for mesh in shape.meshes:
        if mesh.kind == "shaped":
            move = fs.shaped_move(shape, mesh, coef)
            if head_move is None:
                head_move = move  # the head is the first mesh
            positions = shape.array(mesh.spec["base"]) + move
            for obj in mesh_objects(root, mesh):
                _write_positions(obj, positions)
                _write_normals(obj, shape, mesh, positions)
            continue
        objects = [o for o in mesh_objects(root, mesh) if not live or o.visible_get()]
        if objects:
            positions = fs.fitted_positions(shape, mesh, head_move, joint_move)
            for obj in objects:
                _write_positions(obj, positions)
    root[PROP_WEIGHTS] = json.dumps(new_weights)
    return shape


def settle(root: bpy.types.Object) -> None:
    """After a drag: the hidden fitted parts and the head's expression shape keys follow the shown weights."""
    shape = face_shape(root)
    if shape is None:
        return
    now = weights(root, shape)
    show(root, now, live=False)
    head = shape.meshes[0]
    change = fs.shaped_move(shape, head, _coef(shape, now)) - fs.shaped_move(shape, head, _coef(shape, _weights(root, PROP_KEYS, shape)))
    change = change.astype(np.float32).ravel()
    buffer = np.empty_like(change)
    for obj in mesh_objects(root, head):
        keys = obj.data.shape_keys
        if keys is None:
            continue
        for block in keys.key_blocks:
            if block == keys.reference_key:
                continue
            block.data.foreach_get("co", buffer)
            block.data.foreach_set("co", buffer + change)
        obj.data.update()
    root[PROP_KEYS] = json.dumps(now)


def apply_to_rig(context: bpy.types.Context, root: bpy.types.Object) -> int:
    """Move the bone rest positions to the shown face shape; returns the bones moved."""
    shape = face_shape(root)
    armature = armature_of(root)
    if shape is None or armature is None:
        raise FaceShapeError("This character has no face shape data or no armature")
    now = weights(root, shape)
    offsets = fs.joint_offsets(shape, _coef(shape, now) - _coef(shape, _weights(root, PROP_RIG, shape)))
    to_local = armature.matrix_world.inverted().to_3x3()  # offsets are in the package frame
    root_local = root.matrix_world.to_3x3()
    previous = context.view_layer.objects.active
    mode = context.object.mode if context.object else "OBJECT"
    if mode != "OBJECT":
        bpy.ops.object.mode_set(mode="OBJECT")
    if armature.data.library is not None:
        armature.data = armature.data.copy()
    context.view_layer.objects.active = armature
    hidden = armature.hide_get()
    armature.hide_set(False)
    bpy.ops.object.mode_set(mode="EDIT")
    moved = 0
    try:
        for name, offset in offsets.items():
            bone = armature.data.edit_bones.get(name)
            if bone is None or not np.any(offset):
                continue
            step = to_local @ (root_local @ type(bone.head)(offset.tolist()))
            bone.head += step
            bone.tail += step
            moved += 1
    finally:
        bpy.ops.object.mode_set(mode="OBJECT")
        armature.hide_set(hidden)
        context.view_layer.objects.active = previous
    root[PROP_RIG] = json.dumps(now)
    return moved
