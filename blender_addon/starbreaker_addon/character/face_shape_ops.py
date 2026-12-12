"""Section 2 "Shape": the face shape sliders, their buttons and pop-ups (WOR-1672).

The rows live on the package root (`Object.starbreaker_face_shape`,
`FaceShapeState`): one `FacePart` per face part of the head file, each with up
to 4 `FaceSlot`s (a head and its weight). A weight drag puts the face on the
meshes at once (`face_shape_scene.show`) and the slower rest (shape keys,
hidden parts: `settle`) a short time after the last change. With Symmetry on
(the default, when the head file has sided parts: `symmetryRegion`), one row
stands for a part and its mirror and a change writes both; the mirror's row
is not shown. The rows fill from the saved weights the first time the panel
draws (a timer: a draw cannot write data).

Buttons: "Start from" (one head for all parts, a search pop-up of the game's
heads), "Random" (the game's weight rule over the customizer's heads),
"Reset to the file", "+ add a head", ✕, and "Apply face shape to rig" (the
bone rest positions). `STARBREAKER_OT_face_shape_part` is the pop-up of one
part (the hotspot click, `face_hotspots.py`).
"""

from __future__ import annotations

import time

import bpy
import numpy as np
from bpy.props import BoolProperty, CollectionProperty, EnumProperty, FloatProperty, IntProperty, PointerProperty

from . import face_shape as fs
from . import face_shape_scene as scene
from . import state

OBJECT_PROP = "starbreaker_face_shape"
SETTLE_SECONDS = 0.4  # after the last weight change: the slow part of the update (UI timing, not game data)
NO_DATA = "This character has no face shape data: export it again"

_quiet = False  # set while the rows are written from code: no update per row
_last_change = 0.0
_pending: set[str] = set()  # package roots to fill from their saved weights
_items_cache: list[tuple] = []


def _root_of(prop_group) -> bpy.types.Object:
    return prop_group.id_data


def rows_weights(root: bpy.types.Object) -> list[list[tuple[int, float]]]:
    return [[(slot.head, slot.weight) for slot in part.slots] for part in getattr(root, OBJECT_PROP).parts]


def write_rows(root: bpy.types.Object, weights: list[list[tuple[int, float]]]) -> None:
    """Write the rows in place: a row that keeps its values is not touched (it may be the one dragged)."""
    global _quiet
    rows = getattr(root, OBJECT_PROP)
    _quiet = True
    try:
        while len(rows.parts) > len(weights):
            rows.parts.remove(len(rows.parts) - 1)
        while len(rows.parts) < len(weights):
            rows.parts.add()
        for part, pairs in zip(rows.parts, weights):
            pairs = pairs[:fs.KEEP_HEADS]
            while len(part.slots) > len(pairs):
                part.slots.remove(len(part.slots) - 1)
            while len(part.slots) < len(pairs):
                part.slots.add()
            for slot, (head, weight) in zip(part.slots, pairs):
                if slot.head != int(head):
                    slot.head = int(head)
                if abs(slot.weight - float(weight)) > 1e-7:
                    slot.weight = float(weight)
    finally:
        _quiet = False


def _settle_timer() -> float | None:
    if time.monotonic() - _last_change < SETTLE_SECONDS:
        return 0.1
    root = state.get(bpy.context.scene).package_root
    if root is not None and scene.face_shape(root) is not None:
        scene.settle(root)
    return None


def put(root: bpy.types.Object, weights, settle_later: bool = True) -> None:
    """Show `weights` on the character now; settle the rest later (at once in `blender -b`)."""
    global _last_change
    scene.show(root, weights)
    _last_change = time.monotonic()
    if bpy.app.background or not settle_later:
        scene.settle(root)
    elif not bpy.app.timers.is_registered(_settle_timer):
        bpy.app.timers.register(_settle_timer, first_interval=SETTLE_SECONDS)


def _changed(self, context: bpy.types.Context) -> None:
    if _quiet:
        return
    root = _root_of(self)
    shape = scene.face_shape(root)
    if shape is None:
        return
    weights = rows_weights(root)
    part = int(self.path_from_id().split("parts[")[1].split("]")[0])
    if getattr(root, OBJECT_PROP).symmetric:
        weights = fs.symmetric_copy(weights, shape.regions, part)
        write_rows(root, weights)
    put(root, weights)


class StarBreakerFaceSlot(bpy.types.PropertyGroup):
    head: IntProperty(name="Head", min=0)  # type: ignore[assignment]
    weight: FloatProperty(  # type: ignore[assignment]
        name="Weight", min=0.0, max=1.0, subtype="FACTOR", update=_changed,
        description="How much of this head the face part takes (each part is divided by its sum)",
    )


class StarBreakerFacePart(bpy.types.PropertyGroup):
    slots: CollectionProperty(type=StarBreakerFaceSlot)  # type: ignore[assignment]


def _symmetry_changed(self, context: bpy.types.Context) -> None:
    if _quiet or not self.symmetric:
        return
    root = _root_of(self)
    shape = scene.face_shape(root)
    if shape is None:
        return
    weights = rows_weights(root)
    for region in fs.shown_regions(shape.regions, True):
        weights = fs.symmetric_copy(weights, shape.regions, region.index)
    write_rows(root, weights)
    put(root, weights)


class StarBreakerFaceShapeState(bpy.types.PropertyGroup):
    parts: CollectionProperty(type=StarBreakerFacePart)  # type: ignore[assignment]
    symmetric: BoolProperty(  # type: ignore[assignment]
        name="Symmetry", default=True, update=_symmetry_changed,
        description="One row for a face part and its mirror (the head file's sided parts); a change writes both",
    )


def fill_rows(root: bpy.types.Object) -> bool:
    """Fill the rows of `root` from its saved weights (once); False when it has no face shape."""
    shape = scene.face_shape(root)
    if shape is None:
        return False
    if len(getattr(root, OBJECT_PROP).parts) != shape.num_regions:
        write_rows(root, scene.weights(root, shape))
    return True


def _fill_pending() -> None:
    for name in list(_pending):
        root = bpy.data.objects.get(name)
        if root is not None:
            fill_rows(root)
    _pending.clear()
    for area in bpy.context.screen.areas if bpy.context.screen else ():
        area.tag_redraw()


def _head_name(shape: fs.FaceShape, head: int) -> str:
    return shape.heads[head] if 0 <= head < len(shape.heads) else str(head)


def _head_items(self, context: bpy.types.Context | None) -> list[tuple]:
    global _items_cache
    root = state.get(context.scene).package_root if context else None
    shape = scene.face_shape(root)
    if shape is None:
        return _items_cache
    offered = set(shape.selectable)
    _items_cache = [(str(h), name, "A head of the game's customizer" if h in offered else "Not in the game's customizer list", h)
                    for h, name in enumerate(shape.heads) if h in offered or self.all_heads]
    return _items_cache


class _RootOperator:
    bl_options = {"REGISTER", "UNDO", "INTERNAL"}

    def root_and_shape(self, context: bpy.types.Context):
        root = state.get(context.scene).package_root
        shape = scene.face_shape(root)
        if shape is None:
            self.report({"ERROR"}, NO_DATA)
            return None, None
        fill_rows(root)
        return root, shape

    def done(self, root: bpy.types.Object, weights) -> set[str]:
        write_rows(root, weights)
        put(root, weights, settle_later=False)
        return {"FINISHED"}


class STARBREAKER_OT_face_shape_pick_head(_RootOperator, bpy.types.Operator):
    """Choose the head of this row (the face part takes its shape from it)"""

    bl_idname = "starbreaker.face_shape_pick_head"
    bl_label = "Choose a head"
    bl_property = "head"

    part: IntProperty(options={"HIDDEN"})  # type: ignore[assignment]
    slot: IntProperty(default=-1, options={"HIDDEN"})  # type: ignore[assignment]  # -1: all parts ("Start from")
    all_heads: BoolProperty(default=True, options={"HIDDEN"})  # type: ignore[assignment]
    head: EnumProperty(name="Head", items=_head_items)  # type: ignore[assignment]

    def invoke(self, context: bpy.types.Context, event: bpy.types.Event) -> set[str]:
        context.window_manager.invoke_search_popup(self)
        return {"RUNNING_MODAL"}

    def execute(self, context: bpy.types.Context) -> set[str]:
        root, shape = self.root_and_shape(context)
        if root is None:
            return {"CANCELLED"}
        head = int(self.head)
        if self.slot < 0:
            return self.done(root, [[(head, 1.0)] for _ in shape.regions])
        weights = rows_weights(root)
        pairs = weights[self.part]
        pairs[self.slot] = (head, pairs[self.slot][1])
        if getattr(root, OBJECT_PROP).symmetric:
            weights = fs.symmetric_copy(weights, shape.regions, self.part)
        return self.done(root, weights)


class STARBREAKER_OT_face_shape_add_head(_RootOperator, bpy.types.Operator):
    """Add a head to this face part (weight 0: drag it up)"""

    bl_idname = "starbreaker.face_shape_add_head"
    bl_label = "Add a head"

    part: IntProperty(options={"HIDDEN"})  # type: ignore[assignment]

    def execute(self, context: bpy.types.Context) -> set[str]:
        root, shape = self.root_and_shape(context)
        if root is None:
            return {"CANCELLED"}
        weights = rows_weights(root)
        used = {h for h, _ in weights[self.part]}
        free = [h for h in shape.selectable if h not in used]
        if len(weights[self.part]) >= fs.KEEP_HEADS or not free:
            self.report({"INFO"}, f"A face part takes at most {fs.KEEP_HEADS} heads")
            return {"CANCELLED"}
        weights[self.part].append((free[0], 0.0))
        if getattr(root, OBJECT_PROP).symmetric:
            weights = fs.symmetric_copy(weights, shape.regions, self.part)
        return self.done(root, weights)


class STARBREAKER_OT_face_shape_remove_head(_RootOperator, bpy.types.Operator):
    """Take this head away from the face part"""

    bl_idname = "starbreaker.face_shape_remove_head"
    bl_label = "Remove the head"

    part: IntProperty(options={"HIDDEN"})  # type: ignore[assignment]
    slot: IntProperty(options={"HIDDEN"})  # type: ignore[assignment]

    def execute(self, context: bpy.types.Context) -> set[str]:
        root, shape = self.root_and_shape(context)
        if root is None:
            return {"CANCELLED"}
        weights = rows_weights(root)
        del weights[self.part][self.slot]
        if getattr(root, OBJECT_PROP).symmetric:
            weights = fs.symmetric_copy(weights, shape.regions, self.part)
        return self.done(root, weights)


class STARBREAKER_OT_face_shape_random(_RootOperator, bpy.types.Operator):
    """A random face: 1 to 4 of the game's customizer heads on each face part"""

    bl_idname = "starbreaker.face_shape_random"
    bl_label = "Random"

    def execute(self, context: bpy.types.Context) -> set[str]:
        root, shape = self.root_and_shape(context)
        if root is None:
            return {"CANCELLED"}
        rng = np.random.default_rng()
        return self.done(root, fs.random_weights(rng, shape.selectable, shape.regions, getattr(root, OBJECT_PROP).symmetric))


class STARBREAKER_OT_face_shape_reset(_RootOperator, bpy.types.Operator):
    """Go back to the face of the character file"""

    bl_idname = "starbreaker.face_shape_reset"
    bl_label = "Reset to the file"

    def execute(self, context: bpy.types.Context) -> set[str]:
        root, shape = self.root_and_shape(context)
        if root is None:
            return {"CANCELLED"}
        return self.done(root, shape.file_weights())


class STARBREAKER_OT_face_shape_apply_rig(_RootOperator, bpy.types.Operator):
    """Move the bone rest positions to this face (for animation and posing)"""

    bl_idname = "starbreaker.face_shape_apply_rig"
    bl_label = "Apply face shape to rig"

    def execute(self, context: bpy.types.Context) -> set[str]:
        root, _ = self.root_and_shape(context)
        if root is None:
            return {"CANCELLED"}
        try:
            moved = scene.apply_to_rig(context, root)
        except scene.FaceShapeError as error:
            self.report({"ERROR"}, str(error))
            return {"CANCELLED"}
        self.report({"INFO"}, f"Moved the rest position of {moved} bones")
        return {"FINISHED"}


class STARBREAKER_OT_face_shape_part(bpy.types.Operator):
    """Change the shape of this face part"""

    bl_idname = "starbreaker.face_shape_part"
    bl_label = "Face part"
    bl_options = {"REGISTER", "INTERNAL"}

    part: IntProperty(options={"HIDDEN"})  # type: ignore[assignment]

    @classmethod
    def description(cls, context: bpy.types.Context, properties) -> str:
        shape = scene.face_shape(state.get(context.scene).package_root)
        if shape is None or not 0 <= properties.part < shape.num_regions:
            return cls.__doc__
        return f"{shape.regions[properties.part].title}: change the shape of this face part"

    def invoke(self, context: bpy.types.Context, event: bpy.types.Event) -> set[str]:
        root = state.get(context.scene).package_root
        if root is None or not fill_rows(root):
            self.report({"ERROR"}, NO_DATA)
            return {"CANCELLED"}
        return context.window_manager.invoke_popup(self, width=320)

    def draw(self, context: bpy.types.Context) -> None:
        root = state.get(context.scene).package_root
        shape = scene.face_shape(root)
        if shape is not None:
            titles = fs.row_titles(fs.shown_regions(shape.regions, getattr(root, OBJECT_PROP).symmetric))
            self.layout.label(text=titles.get(self.part, shape.regions[self.part].title))
            draw_part(self.layout.column(align=True), root, shape, self.part)

    def execute(self, context: bpy.types.Context) -> set[str]:
        return {"FINISHED"}


def draw_part(layout: bpy.types.UILayout, root: bpy.types.Object, shape: fs.FaceShape, part: int) -> None:
    """The rows of one face part: head (search pop-up), weight, ✕; then "+ add a head"."""
    slots = getattr(root, OBJECT_PROP).parts[part].slots
    for index, slot in enumerate(slots):
        row = layout.row(align=True)
        split = row.split(factor=0.55, align=True)
        pick = split.operator(STARBREAKER_OT_face_shape_pick_head.bl_idname, text=_head_name(shape, slot.head))
        pick.part, pick.slot, pick.all_heads = part, index, True
        split.prop(slot, "weight", text="", slider=True)
        remove = row.operator(STARBREAKER_OT_face_shape_remove_head.bl_idname, text="", icon="X")
        remove.part, remove.slot = part, index
    if len(slots) < fs.KEEP_HEADS:
        layout.operator(STARBREAKER_OT_face_shape_add_head.bl_idname, text="Add a head", icon="ADD").part = part


def _summary(shape: fs.FaceShape, slots) -> str:
    total = sum(s.weight for s in slots)
    if not slots or total <= 0:
        return "base head"
    top = max(slots, key=lambda s: s.weight)
    more = f" +{len(slots) - 1}" if len(slots) > 1 else ""
    return f"{_head_name(shape, top.head)} {top.weight / total:.0%}{more}"


def draw_shape(layout: bpy.types.UILayout, context: bpy.types.Context, root: bpy.types.Object) -> None:
    """The "Shape" fold-out body: the buttons, then one sub-fold per face part."""
    shape = scene.face_shape(root)
    if shape is None:
        layout.label(text=NO_DATA, icon="INFO")
        return
    rows = getattr(root, OBJECT_PROP)
    if len(rows.parts) != shape.num_regions:
        _pending.add(root.name)
        if not bpy.app.timers.is_registered(_fill_pending):
            bpy.app.timers.register(_fill_pending, first_interval=0.0)
        layout.label(text="Reading the face shape...")
        return
    line = layout.row(align=True)
    start = line.operator(STARBREAKER_OT_face_shape_pick_head.bl_idname, text="Start from", icon="USER")
    start.slot, start.all_heads = -1, False
    line.operator(STARBREAKER_OT_face_shape_random.bl_idname, icon="FILE_REFRESH")
    line.operator(STARBREAKER_OT_face_shape_reset.bl_idname, text="Reset", icon="LOOP_BACK")
    line = layout.row(align=True)
    if any(r.symmetry is not None for r in shape.regions):
        line.prop(rows, "symmetric", toggle=True, icon="MOD_MIRROR")
    line.operator(STARBREAKER_OT_face_shape_apply_rig.bl_idname, icon="ARMATURE_DATA")
    shown = fs.shown_regions(shape.regions, rows.symmetric)
    titles = fs.row_titles(shown)
    for region in shown:
        header, body = layout.panel(f"starbreaker_face_shape_part_{region.index}", default_closed=True)
        header.label(text=titles[region.index])
        header.label(text=_summary(shape, rows.parts[region.index].slots))
        if body is not None:
            draw_part(body.column(align=True), root, shape, region.index)


CLASSES = (
    StarBreakerFaceSlot,
    StarBreakerFacePart,
    StarBreakerFaceShapeState,
    STARBREAKER_OT_face_shape_pick_head,
    STARBREAKER_OT_face_shape_add_head,
    STARBREAKER_OT_face_shape_remove_head,
    STARBREAKER_OT_face_shape_random,
    STARBREAKER_OT_face_shape_reset,
    STARBREAKER_OT_face_shape_apply_rig,
    STARBREAKER_OT_face_shape_part,
)


def register() -> None:
    for cls in CLASSES:
        bpy.utils.register_class(cls)
    setattr(bpy.types.Object, OBJECT_PROP, PointerProperty(type=StarBreakerFaceShapeState))


def unregister() -> None:
    if hasattr(bpy.types.Object, OBJECT_PROP):
        delattr(bpy.types.Object, OBJECT_PROP)
    for cls in reversed(CLASSES):
        bpy.utils.unregister_class(cls)
    if bpy.app.timers.is_registered(_settle_timer):
        bpy.app.timers.unregister(_settle_timer)
