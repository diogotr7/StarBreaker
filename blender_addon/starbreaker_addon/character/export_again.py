"""A character or a ship of an old export is exported again, with no question to the user (WOR-4574, WOR-4575).

`old_export_ui.announce` calls `start(root)` for each old package root that came in with an open or an append.
A package that `character build` made has its request in `scene.json` (the build record), so the add-on asks the
program for the same package again. The program sees that the package is stale and writes it over. Then
`_finished` puts the new character in place of the old one, as one undo step. One package at a time (`_waiting`):
each export takes some GB of memory. A ship has its request in its export stamp: the program reads it
(`entity export-again`), and `ship_again.ShipSwap` has what the user did to the ship. A swap of a ship can take minutes:
`ship_reopen.py` has the quick way for the ship's own file, and in another file a long one waits for the button.

The new character keeps what the user did to the old one: the outfit (in the request), the place, the pose and the
action, the body sliders, the face shape, the face controls, the face choices and the wear (`_Changes`); and the
objects, the constraints and the drivers of the user (`hand_over.py`). What cannot stay is in the message. The old
`scene.blend` stays beside the new one as `BACKUP`, because the user can have saved work in it. A copy that is there is
never written over: the next one gets a number.

`start` returns a plain message when it cannot export: a package with no build record and no stamp, no program, no
`scene.json`, a `scene.json` that is not in a `Packages` folder, a `.chf` file that is not on this computer. The
export starts with no click, so check each value of the open file and its `scene.json` before use. A program that is
older than the add-on writes the old materials again: then the old package stays.
"""

from __future__ import annotations

import contextlib
import filecmp
import json
import math
import os
from pathlib import Path
from typing import Callable

import bpy

from .. import old_export_ui
from ..runtime.constants import PROP_PACKAGE_WEAR
from ..runtime.old_export import is_old_export, package_name
from ..runtime.package_ops import resolve_package_scene_path
from ..runtime.package_settings import sync_wear
from ..runtime.validators import (
    _purge_orphaned_file_backed_images, _purge_orphaned_managed_materials, _purge_orphaned_runtime_groups,
)
from . import (
    armour, armour_ops, armour_scene, body_shape_scene, choices_scene, clips_scene, face_controls,
    face_nodes, face_shape_ops, face_shape_scene, gear, operators, outfit_calls, picture, scene_import, ship_again,
    ship_reopen, source, state,
)
from .cli_result import BuildResult
from .hand_over import HandOver
from .scene_import import second_name
from .ship_again import ShipSwap

BACKUP = "scene.before_export.blend"
PROGRAM_IS_OLD = ("The StarBreaker program is older than this add-on and writes the old materials. "
                  "Update the program, then export the {noun} again.")
_POSE = ("rotation_mode", "location", "rotation_quaternion", "rotation_euler", "rotation_axis_angle")

#: What a `scene.json` with a value of the wrong type or size raises.
_BAD_VALUES = (AttributeError, LookupError, OverflowError, RecursionError, TypeError, ValueError)

#: (name of the package root, its `scene.json`) of the packages to export; the first one runs.
_waiting: list[tuple[str, Path]] = []
#: The ones for which the user pressed the button: Blender can stand still for minutes.
_agreed: set[tuple[str, Path]] = set()
#: Seconds that Blender can stand still with no question.
SHORT_SECONDS = 20


class ExportAgainError(RuntimeError):
    """The package cannot be exported again (a plain message)."""


# --- the request --------------------------------------------------------------


def _character_block(scene_path: Path) -> dict:
    """`root_entity.character` of a `scene.json` that `character build` made, else `{}`."""
    try:
        scene = json.loads(scene_path.read_text(encoding="utf-8"))
        block = (scene.get("root_entity") or {}).get("character") or {}
        return block if block.get("build") else {}
    except (OSError, *_BAD_VALUES) as exc:
        raise ExportAgainError(f"{scene_path} cannot be read: {exc}.") from exc


def _scene_path(root: bpy.types.Object) -> Path:
    """The `scene.json` of the package, `<export folder>/Packages/<name>/scene.json`: the export goes to that folder."""
    try:
        path = resolve_package_scene_path(root).resolve()
    except (OSError, RuntimeError, ValueError) as exc:
        raise ExportAgainError(str(exc)) from exc
    if path.parent.parent.name != "Packages":
        raise ExportAgainError(f"{path} is not in the Packages folder of an export.")
    return path


def is_exportable(root: bpy.types.Object) -> bool:
    """True for a character of `character build`, or a ship with an export stamp, whose package is on disk."""
    try:
        return root.library is None and _can_make(_scene_path(root))
    except ExportAgainError:
        return False


def _can_make(scene_path: Path) -> bool:
    return bool(_character_block(scene_path)) or ship_again.is_ship(scene_path)


def is_waiting(root: bpy.types.Object) -> bool:
    return any(name == root.name for name, _ in _waiting)


def _scene_of(root: bpy.types.Object) -> bpy.types.Scene:
    if root.library is not None or not root.users_scene:
        raise ExportAgainError("The package is not an object of a scene in this file.")
    return root.users_scene[0]


def _outfit_request(root: bpy.types.Object, scene: bpy.types.Scene, block: dict, export_root: Path) -> dict:
    """`wear` and `attach` for the outfit that the character has in the scene."""
    character = state.get(scene)
    if character.package_root == root and character.outfit_json:
        rows = armour_ops.block(character)
        return {"wear": outfit_calls.wear_list(rows), "attach": gear.attach_list(rows.get("ports") or [])}
    # Not from the builder: the items of the block. The catalogue tells a piece to wear from an item on a port.
    stored = root.get(armour_scene.PROP_OUTFIT)
    outfit = json.loads(stored) if stored else block.get("outfit") or {}
    try:
        known = {piece.key.lower() for piece in armour.load_catalogue(str(export_root)).pieces}
    except ValueError:  # none, or of another version: the rigid items go on ports
        known = set()
    worn = [str(piece["class"]) for piece in outfit.get("pieces") or [] if piece.get("class")]
    attach = []
    for item in outfit.get("rigid") or []:
        name = str(item.get("class") or "")
        if name.lower() in known:
            worn.append(name)
        elif name and item.get("port_path"):
            attach.append(f"{armour.SEP.join(item['port_path'])}={name}")
    return {"wear": worn, "attach": attach}


def start(root: bpy.types.Object, agreed: bool = False) -> str:
    """Export the package of `root` again; "" or a plain message why not. `agreed`: the user pressed the button, so
    Blender can stand still for a long time."""
    try:
        entry = (root.name, _scene_path(root))
        if entry not in _waiting:
            if not _can_make(entry[1]):
                raise ExportAgainError("The package does not say how it was exported.")
            _scene_of(root)
            if not _waiting:
                _run(root, entry)
            _waiting.append(entry)
    except ExportAgainError as exc:
        return str(exc)
    if agreed:
        _agreed.add(entry)
    return ""


def _run(root: bpy.types.Object, entry: tuple[str, Path]) -> None:
    scene_path = entry[1]
    block = _character_block(scene_path)
    if not block:
        _run_ship(root, entry)
        return
    export_root = scene_path.parents[2]  # `_scene_path` made sure of Packages/<name>/scene.json
    try:
        controls = face_controls.parse_controls({"root_entity": {"character": block}})
        request = {**source.build_options(block["build"]), **_outfit_request(root, _scene_of(root), block, export_root)}
    except _BAD_VALUES as exc:
        raise ExportAgainError(f"{scene_path} has a value that the add-on cannot read: {exc}.") from exc
    if request["chf"] and not source.is_local_file(request["chf"]):
        raise ExportAgainError(f"The character file {request['chf']} is not a file on this computer. "
                               "Export the character again with the Character Builder.")
    kept = _keep_old_file(scene_path.with_name("scene.blend"))
    message = operators.start_build(
        str(export_root),
        source.request_name(scene_path.parent.name),
        **request,
        outfit=True,
        on_success=lambda result: _finished(entry, lambda old: _replace(old, controls, result), kept, result),
        on_failure=lambda result: _failed(kept, result),
        label=f"Old export: exporting {package_name(root)} again",
        key=f"export_again:{entry[0]}",
    )
    if message:
        _drop_equal(kept)
        raise ExportAgainError(message)


def _run_ship(root: bpy.types.Object, entry: tuple[str, Path]) -> None:
    scene_path = entry[1]
    _scene_of(root)
    kept = _keep_old_file(scene_path.with_name("scene.blend"))
    message = operators.start_ship_again(
        str(scene_path.parents[2]),
        scene_path.relative_to(scene_path.parents[2]).as_posix(),
        on_success=lambda result: _finished(entry, lambda old: _replace_ship(old, entry, kept, result), kept, result),
        on_failure=lambda result: _failed(kept, result),
        label=f"Old export: exporting {package_name(root)} again",
        key=f"export_again:{entry[0]}",
    )
    if message:
        _drop_equal(kept)
        raise ExportAgainError(message)


def _keep_old_file(blend: Path) -> Path | None:
    """The file of the old export under a free name (`_free_name`). `None` when a copy has the same content. The program
    renames its new file over the old name, so a second link to the old one is enough."""
    if not blend.is_file():
        return None
    kept = _free_name(blend)
    try:
        for copy in blend.parent.glob(f"{Path(BACKUP).stem}*.blend"):
            if filecmp.cmp(blend, copy, shallow=False):
                return None
        os.replace(second_name(blend, BACKUP + ".tmp"), kept)
    except OSError as exc:
        raise ExportAgainError(f"The old file cannot be kept as {kept.name}: {exc.strerror or exc}.") from exc
    return kept


def _free_name(blend: Path) -> Path:
    """`BACKUP` beside `blend`, or that name with a number: another copy there can hold the only work of the user."""
    kept, number = blend.with_name(BACKUP), 1
    while kept.exists():
        number += 1
        kept = blend.with_name(f"{Path(BACKUP).stem}.{number}.blend")
    return kept


def _drop_equal(kept: Path | None) -> None:
    """Delete the copy `kept` that this export made, if `scene.blend` still has that content: the program kept the file,
    or wrote none. If it cannot be deleted, there is one file too many and nothing is lost."""
    if kept is not None:
        with contextlib.suppress(OSError):
            if filecmp.cmp(kept.with_name("scene.blend"), kept, shallow=False):
                kept.unlink()


def _next() -> None:
    """Start the next package that waits (the first one of the list is done, and so is the yes of the user for it)."""
    _drop_first()
    while _waiting:
        entry = _waiting[0]
        root = _find(entry)
        if root is not None:
            try:
                _run(root, entry)
                return
            except ExportAgainError as exc:
                old_export_ui.show_lines([f"{package_name(root)}: {exc}"])
        _drop_first()


def _drop_first() -> None:
    del _waiting[:1]
    _agreed.intersection_update(_waiting)


def _find(entry: tuple[str, Path]) -> bpy.types.Object | None:
    """The old character of `entry`: the user can have opened another file, or removed it."""
    root = bpy.data.objects.get(entry[0])
    try:
        return root if root is not None and is_old_export(root) and _scene_path(root) == entry[1] else None
    except ExportAgainError:
        return None


# --- the result -----------------------------------------------------------------


def _failed(kept: Path | None, result: BuildResult) -> None:
    _drop_equal(kept)
    if result.cancelled:
        _waiting.clear()  # the user wants no export now: the button in the panel starts one again
    else:
        old_export_ui.show_lines([result.message])
    _next()


def _is_rendering() -> bool:
    """A render or a bake runs."""
    return any(map(bpy.app.is_job_running, ("RENDER", "OBJECT_BAKE")))


def _finished(
    entry: tuple[str, Path], replace: Callable[[bpy.types.Object], str], kept: Path | None, result: BuildResult
) -> str:
    if _is_rendering():  # the swap can open a file, and that would stop the job
        def later() -> None:
            operators._set_state(operators.job_running(), _finished(entry, replace, kept, result), "")

        bpy.app.timers.register(later, first_interval=1.0, persistent=True)
        return "The new export goes in the file when the render or the bake ends."
    _drop_equal(kept)
    try:
        root = _find(entry)
        return replace(root) if root is not None else "The old package is no longer in the file."
    except Exception as exc:
        old_export_ui.show_lines([str(exc)])
        raise
    finally:
        old_export_ui.forget()
        _next()


def _replace(old: bpy.types.Object, controls: list[face_controls.Control], result: BuildResult) -> str:
    from .panel import put_in_scene, work_in

    name, scene = package_name(old), _scene_of(old)
    _reload_libraries(result)
    changes = _Changes(old, controls)
    # The panel finds the controls by the name of the group: the new character needs that name.
    group = changes.group
    group_name = group.name if group is not None else ""
    if group is not None:
        group.name = f"{group_name} (old export)"

    handed: list[HandOver] = []

    def take_over(new: bpy.types.Object) -> None:
        if is_old_export(new):
            raise ExportAgainError(PROGRAM_IS_OLD.format(noun="character"))
        bpy.context.view_layer.update()  # the new armature has no pose before it
        handed.append(HandOver(old, new))

    was_active = bpy.context.view_layer.objects.active in {old, *old.children_recursive}
    with work_in(bpy.context, scene):
        try:
            new = put_in_scene(scene, result, old, take_over)
        except BaseException:
            if group is not None:
                group.name = group_name
            raise
        _purge_orphaned_managed_materials()
        if group is not None and group.users == 0:
            bpy.data.node_groups.remove(group)
        bpy.context.view_layer.update()
        messages = changes.apply(new)
        if was_active:
            bpy.context.view_layer.objects.active = new
        bpy.ops.ed.undo_push(message="StarBreaker: export the character again")
    if lost := handed[0].lost():
        messages.append(f"These did not stay: {', '.join(lost)}.")
    if messages:
        old_export_ui.show_lines([f"{name} is exported again.", *messages, "Undo brings the old character back."])
    return " ".join([f"{name} was from an old export. It is exported again. Your own edits of its meshes and materials "
                     "do not stay: undo brings the old one back. Save the file to keep the new one.", *messages])


def _replace_ship(old: bpy.types.Object, entry: tuple[str, Path], kept: Path | None, result: BuildResult) -> str:
    from .panel import work_in

    name, blend = package_name(old), entry[1].with_name("scene.blend")
    own_file = ship_reopen.can_reopen(old, blend)
    if not own_file and entry not in _agreed:
        seconds = ship_reopen.append_seconds(blend)
        if seconds > SHORT_SECONDS:
            minutes = math.ceil(seconds / 60)
            message = (f"{name} is exported again. Press Export Again in the StarBreaker panel to put it in this file. "
                       f"Blender then stands still for about {minutes} minute{'s' if minutes > 1 else ''}.")
            old_export_ui.show_lines([message])
            return message
    if own_file and (pictures := ship_reopen.unsaved_pictures()):
        message = (f"{name} is exported again, but these pictures have changes that are not saved: {', '.join(pictures)}. "
                   "Save or pack them in the Image Editor. Then press Export Again in the StarBreaker panel.")
        old_export_ui.show_lines([message])
        return message
    swap = ShipSwap(old)
    was_active = bpy.context.view_layer.objects.active in swap.old_objects.values()
    handed: list[HandOver] = []

    def take_over(new: bpy.types.Object) -> None:
        if is_old_export(new):
            raise ExportAgainError(PROGRAM_IS_OLD.format(noun="ship"))
        bpy.context.view_layer.update()
        handed.append(HandOver(swap.old, new, swap.take_over(new)))

    if own_file:
        kept = kept or _free_name(blend)
        lost = ship_reopen.reopen(swap, blend, kept, take_over, lambda new: _finish_ship(swap, new, was_active))
        # Blender marks a file that opened as not changed after this timer. Then it would close with no question, and the
        # work of the user would only be in the copy.
        bpy.app.timers.register(lambda: _push_undo("StarBreaker: the new ship is not saved"), first_interval=0.2)
        back = f"The old one is in {kept.name}."
    else:
        _reload_libraries(result)
        scene = _scene_of(old)
        with work_in(bpy.context, scene):
            new = scene_import.import_character(
                bpy.context, scene, result.data["export_root"], result.scene, replace=old, before_replace=take_over,
                remove=lambda _old: swap.remove_old())
            lost = _finish_ship(swap, new, was_active)
        back = "Undo brings the old one back."
    if things := handed[0].lost():
        lost.append(f"These did not stay: {', '.join(things)}.")
    if lost:
        old_export_ui.show_lines([f"{name} is exported again.", *lost, back])
    return " ".join([f"{name} was from an old export. It is exported again. These do not stay: materials, shadow "
                     "settings and custom properties that you gave to its parts. Parts that you moved, showed or deleted are "
                     f"as in the export. {back} Save the file to keep the new one.", *lost])


def _finish_ship(swap: ShipSwap, new: bpy.types.Object, was_active: bool) -> list[str]:
    lost = swap.finish(new)
    _purge_orphaned_managed_materials()
    _purge_orphaned_runtime_groups()
    _purge_orphaned_file_backed_images()
    if was_active:
        bpy.context.view_layer.objects.active = new
    swap.hide(new)  # last: an object in a collection that is off cannot be the active one
    bpy.ops.ed.undo_push(message="StarBreaker: export the ship again")
    return lost


def _push_undo(message: str) -> None:
    with bpy.context.temp_override(window=bpy.context.window_manager.windows[0]):
        bpy.ops.ed.undo_push(message=message)


def _reload_libraries(result: BuildResult) -> None:
    """Blender keeps a linked file in memory: read each one that the program wrote again."""
    root = Path(result.data["export_root"]).resolve()
    written = {(root / path).resolve() for path in (result.data.get("files") or {}).get("written") or []}
    for library in list(bpy.data.libraries):
        if library.parent is None and Path(bpy.path.abspath(library.filepath)).resolve() in written:
            library.reload()


class _Changes:
    """What the user changed on the old character. Read before the old one goes; `apply` writes it on the new one."""

    def __init__(self, root: bpy.types.Object, controls: list[face_controls.Control]) -> None:
        """`controls`: the ones of the old `scene.json`, to tell a value of the user from the value of the file."""
        self.wear = root.get(PROP_PACKAGE_WEAR)
        self.choices = root.get(armour_scene.PROP_CHOICES)
        self.face = root.get(face_shape_scene.PROP_WEIGHTS)
        self.symmetric = getattr(root, face_shape_ops.OBJECT_PROP).symmetric
        self.body = {key: value for key, value in body_shape_scene.values(root).items() if value != 1.0}
        self.actions = {"root": _action(root)}
        self.pose: dict[str, dict] = {}
        self.clip: dict[str, str] = {}
        armature = picture.armature_of(root)
        if armature is not None:
            self.actions["armature"] = _action(armature)
            self.pose = {bone.name: {key: _value(getattr(bone, key)) for key in _POSE} for bone in armature.pose.bones}
            self.clip = {key: armature[key] for key in (clips_scene.PROP_BONES, clips_scene.PROP_ACTION) if key in armature}
        self.group = face_nodes.find_group(_scene_path(root).parent.name)
        self.controls: dict[str, object] = {}
        self.patterns_off: list[str] = []
        for control in controls if self.group is not None else ():
            node = face_nodes.control_node(self.group, control)
            if control.kind == face_controls.PATTERN:
                if not face_nodes.pattern_on(self.group, control):
                    self.patterns_off.append(control.id)
            elif node is not None:
                value = _value(node.outputs[0].default_value)
                if not _same(value, control.value):
                    self.controls[control.id] = value

    def apply(self, root: bpy.types.Object) -> list[str]:
        """Write the changes on the character of `root`; a plain message for each one that it cannot take."""
        lost = []
        armature = picture.armature_of(root)
        _set_action(root, self.actions["root"])
        if armature is not None:
            _set_action(armature, self.actions.get("armature"))
            for key, value in self.clip.items():
                armature[key] = value
            for name, values in self.pose.items():
                bone = armature.pose.bones.get(name)
                for key, value in values.items() if bone is not None else ():
                    setattr(bone, key, value)
        for key, value in self.body.items():
            setattr(getattr(root, body_shape_scene.OBJECT_PROP), key, value)
        for slot, option in (json.loads(self.choices) if self.choices else {}).items():
            _, chosen = choices_scene.character_choices(root)
            if slot in chosen and chosen[slot] != option:
                try:
                    choices_scene.choose(bpy.context, root, slot, option)
                except choices_scene.ChoiceError as exc:
                    lost.append(str(exc))
        if self.face and face_shape_scene.face_shape(root) is not None:
            weights = json.loads(self.face)
            face_shape_ops.write_rows(root, weights)
            getattr(root, face_shape_ops.OBJECT_PROP)["symmetric"] = self.symmetric  # no update: the rows are complete
            face_shape_ops.put(root, weights)
        self._apply_controls(root)
        if self.wear:
            root[PROP_PACKAGE_WEAR] = self.wear
            sync_wear(root)
        return lost

    def _apply_controls(self, root: bpy.types.Object) -> None:
        scene_path = _scene_path(root)
        tree = face_nodes.find_group(scene_path.parent.name)
        if tree is None:
            return
        for control in face_controls.parse_controls({"root_entity": {"character": _character_block(scene_path)}}):
            if control.id in self.patterns_off:
                face_nodes.set_pattern(tree, control, False)
            node = face_nodes.control_node(tree, control)
            if node is not None and control.id in self.controls:
                node.outputs[0].default_value = self.controls[control.id]


def _value(value):
    return value if isinstance(value, (str, float)) else tuple(value)


def _same(value, file_value) -> bool:
    """Equal to the value of the file, in the precision of a node; a colour node has an alpha too."""
    pairs = zip(value, file_value) if isinstance(value, tuple) else ((value, file_value),)
    return all(abs(a - b) <= 1e-5 * max(1.0, abs(b)) for a, b in pairs)


def _action(obj: bpy.types.Object):
    data = obj.animation_data
    return (data.action, data.action_slot) if data is not None and data.action is not None else None


def _set_action(obj: bpy.types.Object, action) -> None:
    if action is not None:
        data = obj.animation_data_create()
        data.action, data.action_slot = action


# --- the button -------------------------------------------------------------------


class STARBREAKER_OT_character_export_again(bpy.types.Operator):
    """Export this package again and put it in the place of the old one. Your changes stay"""

    bl_idname = "starbreaker.character_export_again"
    bl_label = "Export Again"
    bl_options = {"INTERNAL"}

    root: bpy.props.StringProperty(name="Package", options={"HIDDEN"})  # type: ignore[assignment]

    def execute(self, context: bpy.types.Context) -> set[str]:
        root = bpy.data.objects.get(self.root)
        message = start(root, agreed=True) if root is not None else "The package is no longer in the file."
        if message:
            self.report({"ERROR"}, message)
            return {"CANCELLED"}
        return {"FINISHED"}


def register() -> None:
    bpy.utils.register_class(STARBREAKER_OT_character_export_again)


def unregister() -> None:
    _agreed.clear()
    _waiting.clear()  # `operators.unregister` stops the call
    bpy.utils.unregister_class(STARBREAKER_OT_character_export_again)
