"""Hotspots on the character in the 3D view (WOR-1511).

`STARBREAKER_GGT_character_hotspots` puts one round button (`GIZMO_GT_button_2d`)
on the anchor bone of each armour slot and/or each item port of the outfit
(`outfit.Outfit`), following the bone in each pose. Hover shows the slot and
what is on it (the operator description); a click opens the same search pop-up
as the panel row (`slot_map.STARBREAKER_OT_character_pick`). A filled row is
bright, an empty one dim, a row that cannot be used is grey. The two switches
`show_slot_hotspots` / `show_port_hotspots` (headers of sections 4 and 5) turn
the two sets on and off; the slot hotspots are those of the category that
section 4 shows (`slot_category`, WOR-1509). Hotspots on one bone (the undersuit and the core both
hang on the chest) sit side by side across the view, one button width apart
(`outfit.shared_anchor_steps`).
"""

from __future__ import annotations

import bpy
from bpy_extras import view3d_utils
from mathutils import Matrix, Vector

from . import outfit, picture, slot_map, state

# Theme-independent colours of the button states (UI colours, not game data).
FILLED = (0.25, 0.55, 0.95)
EMPTY = (0.55, 0.55, 0.55)
BLOCKED = (0.35, 0.2, 0.2)
SLOT_ICON = "MOD_CLOTH"
PORT_ICON = "LINKED"
SCALE_BASIS = 0.12  # button radius, in units of the Gizmo Size preference


def _rows(character) -> list[tuple[outfit.Row, str]]:
    data = outfit.Outfit.parse(character.outfit_json)
    rows = []
    if character.show_slot_hotspots:
        rows += [(r, SLOT_ICON) for r in data.rows(outfit.SLOTS, character.slot_category)]
    if character.show_port_hotspots:
        rows += [(r, PORT_ICON) for r in data.rows(outfit.PORTS)]
    return rows


class STARBREAKER_GGT_character_hotspots(bpy.types.GizmoGroup):
    bl_idname = "STARBREAKER_GGT_character_hotspots"
    bl_label = "StarBreaker Character Hotspots"
    bl_space_type = "VIEW_3D"
    bl_region_type = "WINDOW"
    bl_options = {"3D", "PERSISTENT", "SHOW_MODAL_ALL"}

    @classmethod
    def poll(cls, context: bpy.types.Context) -> bool:
        character = state.get(context.scene)
        return (
            (character.show_slot_hotspots or character.show_port_hotspots)
            and picture.armature_of(character.package_root) is not None
        )

    def setup(self, context: bpy.types.Context) -> None:
        self.key = None
        self._build(context)

    def refresh(self, context: bpy.types.Context) -> None:
        self._build(context)

    def _build(self, context: bpy.types.Context) -> None:
        character = state.get(context.scene)
        rows = _rows(character)
        armature = picture.armature_of(character.package_root)
        key = (armature.name if armature else None, tuple((r, icon) for r, icon in rows))
        if key == self.key:
            return
        self.key = key
        self.gizmos.clear()
        # Bone names only: a Python reference to the armature goes stale when a
        # replace removes it or a memfile undo reloads it.
        self.anchors = []
        for row, icon in rows:
            bone = armature.pose.bones.get(row.anchor) if armature else None
            if bone is None:
                continue
            gizmo = self.gizmos.new("GIZMO_GT_button_2d")
            gizmo.icon = icon
            gizmo.draw_options = {"BACKDROP", "OUTLINE"}
            gizmo.scale_basis = SCALE_BASIS
            gizmo.color = BLOCKED if row.reason else FILLED if row.current else EMPTY
            gizmo.alpha = 0.9 if row.current or row.reason else 0.55
            gizmo.color_highlight = (1.0, 1.0, 1.0)
            gizmo.alpha_highlight = 1.0
            gizmo.target_set_operator(slot_map.STARBREAKER_OT_character_pick.bl_idname).port = row.port
            self.anchors.append((gizmo, bone.name))
        steps = outfit.shared_anchor_steps([name for _, name in self.anchors])
        self.anchors = [(gizmo, name, step) for (gizmo, name), step in zip(self.anchors, steps)]

    def draw_prepare(self, context: bpy.types.Context) -> None:
        armature = picture.armature_of(state.get(context.scene).package_root)
        if armature is None:  # removed since the last refresh; `poll` drops the group
            return
        # About one button width in pixels (scale times the Gizmo Size preference, times the
        # UI scale: if the gizmo does not grow with the UI scale, the gap only gets wider).
        width = 2 * SCALE_BASIS * context.preferences.view.gizmo_size * context.preferences.system.ui_scale
        for gizmo, bone_name, step in self.anchors:
            bone = armature.pose.bones.get(bone_name)
            if bone is not None:
                gizmo.matrix_basis = Matrix.Translation(_spread(context, armature.matrix_world @ bone.head, step * width))


def _spread(context: bpy.types.Context, point: Vector, pixels: float) -> Vector:
    """`point` moved `pixels` to the right on the screen, at its own depth."""
    region, view = context.region, context.region_data
    if not pixels or region is None or view is None:
        return point
    at = view3d_utils.location_3d_to_region_2d(region, view, point)
    if at is None:  # behind the view
        return point
    return view3d_utils.region_2d_to_location_3d(region, view, at + Vector((pixels, 0.0)), point)


def register() -> None:
    bpy.utils.register_class(STARBREAKER_GGT_character_hotspots)


def unregister() -> None:
    bpy.utils.unregister_class(STARBREAKER_GGT_character_hotspots)
