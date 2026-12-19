"""Hotspots on the face parts in the 3D view (WOR-1672, concept B of the WOR-1511 design).

`STARBREAKER_GGT_face_hotspots` puts one round button on each face part row of
the "Shape" fold-out (`face_shape.shown_regions`), at the part's anchor: the
centre of its vertices, weighted by the head file's face part weights
(`face_shape.anchors`), on the face as it is now. Hover names the part; a
click opens the pop-up of that part (`face_shape_ops.STARBREAKER_OT_face_shape_part`).
The switch is `show_face_hotspots`, in the header of section 2.
"""

from __future__ import annotations

import bpy
from mathutils import Matrix, Vector

from . import face_shape as fs
from . import face_shape_ops, face_shape_scene, state
from .hotspots import EMPTY, FILLED, SCALE_BASIS

FACE_ICON = "SHAPEKEY_DATA"
FACE_SCALE = SCALE_BASIS * 0.6  # smaller than the outfit buttons: many parts on a small face (UI, not game data)


def _head_object(root, shape):
    found = face_shape_scene.mesh_objects(root, shape.meshes[0]) if shape else []
    return found[0] if found else None


class STARBREAKER_GGT_face_hotspots(bpy.types.GizmoGroup):
    bl_idname = "STARBREAKER_GGT_face_hotspots"
    bl_label = "StarBreaker Face Hotspots"
    bl_space_type = "VIEW_3D"
    bl_region_type = "WINDOW"
    bl_options = {"3D", "PERSISTENT", "SHOW_MODAL_ALL"}

    @classmethod
    def poll(cls, context: bpy.types.Context) -> bool:
        character = state.get(context.scene)
        return character.show_face_hotspots and face_shape_scene.face_shape(character.package_root) is not None

    def setup(self, context: bpy.types.Context) -> None:
        self.key = None
        self._build(context)

    def refresh(self, context: bpy.types.Context) -> None:
        self._build(context)

    def _build(self, context: bpy.types.Context) -> None:
        root = state.get(context.scene).package_root
        shape = face_shape_scene.face_shape(root)
        head = _head_object(root, shape)
        rows = getattr(root, face_shape_ops.OBJECT_PROP, None) if root else None
        symmetric = bool(rows.symmetric) if rows is not None else True
        key = (root.name if root else None, head.name if head else None, symmetric,
               str(root.get(face_shape_scene.PROP_WEIGHTS)) if root else "")
        if key == self.key:
            return
        self.key = key
        self.gizmos.clear()
        self.anchors = []
        if shape is None or head is None:
            return
        weights = face_shape_scene.weights(root, shape)
        coef = fs.coefficients(fs.dna_matrix(weights, shape.num_heads))
        centres = fs.anchors(shape, fs.shaped_positions(shape, shape.meshes[0], coef))
        for region in fs.shown_regions(shape.regions, symmetric):
            gizmo = self.gizmos.new("GIZMO_GT_button_2d")
            gizmo.icon = FACE_ICON
            gizmo.draw_options = {"BACKDROP", "OUTLINE"}
            gizmo.scale_basis = FACE_SCALE
            gizmo.color = FILLED if weights[region.index] else EMPTY
            gizmo.alpha = 0.8
            gizmo.color_highlight = (1.0, 1.0, 1.0)
            gizmo.alpha_highlight = 1.0
            gizmo.target_set_operator(face_shape_ops.STARBREAKER_OT_face_shape_part.bl_idname).part = region.index
            self.anchors.append((gizmo, Vector(centres[region.index].tolist())))
        self.head_name = head.name

    def draw_prepare(self, context: bpy.types.Context) -> None:
        head = bpy.data.objects.get(getattr(self, "head_name", ""))
        if head is None:
            return
        for gizmo, centre in self.anchors:
            gizmo.matrix_basis = Matrix.Translation(head.matrix_world @ centre)


def register() -> None:
    bpy.utils.register_class(STARBREAKER_GGT_face_hotspots)


def unregister() -> None:
    bpy.utils.unregister_class(STARBREAKER_GGT_face_hotspots)
