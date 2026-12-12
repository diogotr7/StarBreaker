"""Section 2 "Face" of the character panel: the live colours and amounts (WOR-1670).

`draw_face` reads the controls from the character's `scene.json`
(`face_controls.parse_controls`) and draws one fold-out per group, in the
exporter's order (the game's customizer features: skin, eyes, hair colour,
the three makeup layers, tattoo, then the patterns of the character file).
A colour is a swatch, an amount a slider over its range; both write the one
node of the control in `SB Character Controls <package>` (`face_nodes.py`),
so the materials change with no rebuild. A pattern is an on/off switch
(`STARBREAKER_OT_character_pattern`). The face choices (WOR-1671: styles and
patterns, `choices_ops.draw_choice`) go first in the fold-out of the control
group whose id is the slot's; a slot with no such group has its own fold-out,
titled with its label, after the groups, in the block's order. Each fold-out is
a layout panel with an id made from its group, so Blender keeps its open state;
the first is open at the start, the others closed. The face shape (WOR-1672,
`face_shape_ops.draw_shape`) goes first, in the fold-out "Shape", open at the start.
"""

from __future__ import annotations

import json
from pathlib import Path

import bpy
from bpy.props import BoolProperty, StringProperty

from . import choices, choices_ops, choices_scene, face_nodes, face_shape_ops, face_shape_scene
from ..runtime.constants import PROP_EXPORT_ROOT, PROP_SCENE_PATH
from .face_controls import PATTERN, Control, control_label, panel_groups, parse_controls

NO_CONTROLS = "This character has no face controls: export it again"

_cache: dict[str, tuple[float, list[Control]]] = {}


def character_controls(root: bpy.types.Object | None) -> tuple[str, list[Control]]:
    """The package name and the controls of the character whose package root is `root`."""
    if root is None:
        return "", []
    relative = str(root.get(PROP_SCENE_PATH) or "")
    path = Path(bpy.path.abspath(str(root.get(PROP_EXPORT_ROOT) or ""))) / relative
    scene_path = str(path)
    if not relative or not path.is_file():
        return "", []
    mtime = path.stat().st_mtime
    cached = _cache.get(scene_path)
    if cached is None or cached[0] != mtime:
        with path.open(encoding="utf-8") as handle:
            scene = json.load(handle)
        cached = (mtime, parse_controls(scene))
        _cache[scene_path] = cached
    return path.parent.name, cached[1]


class STARBREAKER_OT_character_pattern(bpy.types.Operator):
    """Show or hide this pattern of the character file"""

    bl_idname = "starbreaker.character_pattern"
    bl_label = "Pattern"
    bl_options = {"REGISTER", "UNDO", "INTERNAL"}

    control: StringProperty()  # type: ignore[assignment]
    on: BoolProperty()  # type: ignore[assignment]

    def execute(self, context: bpy.types.Context) -> set[str]:
        from . import state

        package, controls = character_controls(state.get(context.scene).package_root)
        tree = face_nodes.find_group(package)
        control = next((c for c in controls if c.id == self.control and c.kind == PATTERN), None)
        if tree is None or control is None:
            self.report({"ERROR"}, "The character has no such pattern: refresh its materials")
            return {"CANCELLED"}
        face_nodes.set_pattern(tree, control, self.on)
        return {"FINISHED"}


def _draw_control(layout: bpy.types.UILayout, tree, control: Control) -> None:
    if control.kind == PATTERN:
        on = face_nodes.pattern_on(tree, control)
        row = layout.row()
        row.label(text=control_label(control))
        op = row.operator(STARBREAKER_OT_character_pattern.bl_idname, text="On" if on else "Off",
                          icon="HIDE_OFF" if on else "HIDE_ON", depress=on)
        op.control, op.on = control.id, not on
        return
    node = face_nodes.control_node(tree, control)
    if node is None:
        layout.label(text=f"{control_label(control)}: refresh the materials", icon="ERROR")
        return
    row = layout.row()
    row.prop(node.outputs[0], "default_value", text=control_label(control), slider=control.kind != "colour")
    if control.range is not None:
        value = node.outputs[0].default_value
        if not control.range[0] <= value <= control.range[1]:
            layout.label(text=f"Range {control.range[0]:g} to {control.range[1]:g}", icon="INFO")


def _panel_id(text: str) -> str:
    return "starbreaker_face_" + "".join(c if c.isalnum() else "_" for c in text)


def draw_face(layout: bpy.types.UILayout, context: bpy.types.Context, character) -> None:
    package, controls = character_controls(character.package_root)
    block, chosen = choices_scene.character_choices(character.package_root)
    has_shape = face_shape_scene.face_shape(character.package_root) is not None
    if not controls and block is None and not has_shape:
        layout.label(text=NO_CONTROLS, icon="INFO")
        return
    if has_shape:
        header, body = layout.panel(_panel_id("shape"), default_closed=False)
        header.label(text="Shape")
        if body is not None:
            face_shape_ops.draw_shape(body, context, character.package_root)
    tree = face_nodes.find_group(package) if controls else None
    if controls and tree is None:
        layout.label(text="Refresh the materials to edit the face", icon="INFO")
    groups = panel_groups(controls)
    inside, alone = choices.panel_sections(block, [group for group, _, _ in groups])
    folds = [(group, name or group, inside.get(group, []), members) for group, name, members in groups]
    folds += [("choice/" + slot.id, slot.title, [slot], []) for slot in alone]
    for index, (group, title, slots, members) in enumerate(folds):
        header, body = layout.panel(_panel_id(group), default_closed=index > 0 or has_shape)
        header.label(text=title)
        if body is None:
            continue
        column = body.column(align=True)
        for slot in slots:
            choices_ops.draw_choice(column, slot, chosen)
        if tree is None:
            continue
        for control in members:
            _draw_control(column, tree, control)


CLASSES = (STARBREAKER_OT_character_pattern,)


def register() -> None:
    for cls in CLASSES:
        bpy.utils.register_class(cls)


def unregister() -> None:
    for cls in reversed(CLASSES):
        bpy.utils.unregister_class(cls)
