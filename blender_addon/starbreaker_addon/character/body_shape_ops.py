"""Section 3 "Body": the body sliders and their panel (WOR-1673).

The values live on the package root (`Object.starbreaker_body_shape`,
`BodyShapeState`: one float per slider of `body_shape.SLIDERS`); a change
puts them on the armature at once (`body_shape_scene.apply`). The panel says
that the sliders are our own (the game has no body shape data), marks each
slider that moves joints (`body_shape.animation_safe`: the game's
animations then miss their hand and foot contacts), and has "Reset".
"""

from __future__ import annotations

import bpy
from bpy.props import FloatProperty, PointerProperty

from . import body_shape as bs
from . import body_shape_scene as scene

NO_DATA = "This character has no body mapping: export it again"
# Short lines: the sidebar cuts a long label.
OWN_SLIDERS = ("Our own sliders:", "the game has no body shape data")
MOVES_JOINTS = ("Moves joints: game animations", "can miss hand and foot contacts")


def _changed(state, context) -> None:
    root = state.id_data
    try:
        scene.apply(root)
    except scene.BodyShapeSceneError as exc:
        print(f"StarBreaker body sliders: {exc}")


def _annotations() -> dict:
    return {
        s.key: FloatProperty(name=s.label, description=s.tip, default=1.0, min=s.minimum, max=s.maximum,
                             soft_min=s.minimum, soft_max=s.maximum, step=1, precision=2,
                             update=_changed)
        for s in bs.SLIDERS
    }


BodyShapeState = type("BodyShapeState", (bpy.types.PropertyGroup,), {"__annotations__": _annotations()})


def _root(context: bpy.types.Context) -> bpy.types.Object | None:
    from . import state

    return state.get(context.scene).package_root


class STARBREAKER_OT_body_shape_reset(bpy.types.Operator):
    """Set every body slider back to 1 (the game's body)"""

    bl_idname = "starbreaker.body_shape_reset"
    bl_label = "Reset Body"
    bl_options = {"REGISTER", "UNDO", "INTERNAL"}

    @classmethod
    def poll(cls, context: bpy.types.Context) -> bool:
        return _root(context) is not None

    def execute(self, context: bpy.types.Context) -> set[str]:
        root = _root(context)
        values = getattr(root, scene.OBJECT_PROP)
        for slider in bs.SLIDERS:
            setattr(values, slider.key, 1.0)  # each write applies
        return {"FINISHED"}


def _lines(layout: bpy.types.UILayout, lines: tuple[str, ...], icon: str) -> None:
    column = layout.column(align=True)
    for i, line in enumerate(lines):
        column.label(text=line, icon=icon if i == 0 else "BLANK1")


def draw_body(layout: bpy.types.UILayout, context: bpy.types.Context, character) -> None:
    root = character.package_root
    _lines(layout, OWN_SLIDERS, "INFO")
    try:
        rig = scene.body_rig(root)
    except scene.BodyShapeSceneError as exc:
        layout.label(text=str(exc), icon="ERROR")
        return
    if rig is None:
        layout.label(text=NO_DATA, icon="ERROR")
        return
    values = getattr(root, scene.OBJECT_PROP)
    column = layout.column(align=True)
    unsafe = False
    for slider in bs.SLIDERS:
        row = column.row(align=True)
        row.prop(values, slider.key, slider=True)
        if not bs.animation_safe(rig, slider.key):
            row.label(text="", icon="ERROR")
            unsafe = True
    if unsafe:
        _lines(layout, MOVES_JOINTS, "ERROR")
    layout.operator(STARBREAKER_OT_body_shape_reset.bl_idname, text="Reset", icon="LOOP_BACK")


CLASSES = (BodyShapeState, STARBREAKER_OT_body_shape_reset)


def register() -> None:
    for cls in CLASSES:
        bpy.utils.register_class(cls)
    setattr(bpy.types.Object, scene.OBJECT_PROP, PointerProperty(type=BodyShapeState))


def unregister() -> None:
    delattr(bpy.types.Object, scene.OBJECT_PROP)
    for cls in reversed(CLASSES):
        bpy.utils.unregister_class(cls)
