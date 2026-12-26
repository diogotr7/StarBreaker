"""Sections 4 and 5 actions: a pick, a clear or a set asks StarBreaker for the new outfit (WOR-1444, WOR-1447).

`request_outfit(context, desired)` takes the new desired outfit block (made
from `view_block`, the desired outfit while calls run, with the
`outfit_calls` block helpers). The scene's `outfit_calls.SceneCalls` decides
which running calls stop (they carry a replaced choice) and whether a new
`character build --wear <class>... --attach <port>=<class>... --outfit` call
starts (`operators.start_build`, one progress key per call, so calls run in
parallel, WOR-1918; at most `outfit_calls.MAX_CALLS` at once, a change over
it waits and starts with the next free place, WOR-1923), with the source, package and options of the build
record (also its face choice set, `--choices` / `--style`, WOR-1671), so the
export goes to the same export root and only missing files are written. The
carried items go with each request (`gear.attach_list`): the outfit is the
request's. When a call ends, `_finished` asks the `SceneCalls` whether its
result goes in (never one older than the outfit in the scene, never one with a
replaced choice); `apply_outfit` then stores the new slot
and port rows (`outfit_block`), puts the outfit on the character in the scene
(`armour_scene.apply_outfit`), draws the picture again and makes one undo step.
`pending_ports` names the rows whose choice is still on its way. `STARBREAKER_OT_character_set` is the "Set"
search pop-up: each set of the catalogue for the character's gender, with the
slots it fills in its tooltip; a set with no slot on the character (no undersuit
worn: the armour ports are on it) stops with a message and starts no call
(`outfit_calls.set_wearable`, WOR-2048). `take_off` takes an item off in the scene with no
call when nothing else in the outfit changes (`take_off.plan`, WOR-1917); the
operator makes the undo step.
"""

from __future__ import annotations

import json

import bpy
from bpy.props import EnumProperty

from ..runtime.constants import PROP_EXPORT_ROOT
from . import armour, gear, operators, outfit, outfit_calls, picture, state
from . import take_off as take_off_plan

_scenes: dict[str, outfit_calls.SceneCalls] = {}  # by scene name; not saved


def export_root(character) -> str:
    """The export root of the character in the scene (its package root records it)."""
    root = character.package_root
    recorded = root.get(PROP_EXPORT_ROOT) if root is not None else None
    return str(recorded or character.export_root)


def catalogue(character) -> armour.Catalogue:
    return armour.load_catalogue(bpy.path.abspath(export_root(character)))


def block(character) -> dict:
    return outfit.Outfit.parse(character.outfit_json).data


def outfit_block(data: dict, catalogue: armour.Catalogue, anchors: dict[str, str], previous: dict | None = None) -> dict:
    """The rows of sections 4 and 5 for the result `data` (`previous`: the block it replaces)."""
    previous = previous or {}
    block = armour.slot_block(data, catalogue, anchors, previous)
    block.update(gear.port_block(data, previous.get("ports")))
    return block


def view_block(scene: bpy.types.Scene) -> dict:
    """The outfit the panel shows: the desired one while calls run, else the scene's."""
    applied = block(state.get(scene))
    calls = _scenes.get(scene.name)
    return calls.view(applied) if calls is not None else applied


def pending_ports(scene: bpy.types.Scene) -> set[str]:
    """The ports of the rows whose desired item a running call brings."""
    calls = _scenes.get(scene.name)
    if calls is None:
        return set()
    return {port for _, port in calls.pending(block(state.get(scene)))}


def _call_key(scene_name: str, serial: int) -> str:
    return f"outfit:{scene_name}:{serial}"


def request_outfit(context: bpy.types.Context, desired: dict) -> str:
    """Ask for the outfit block `desired`; return "" or why no call started."""
    scene = context.scene
    character = state.get(scene)
    applied = block(character)
    calls = _scenes.setdefault(scene.name, outfit_calls.SceneCalls())
    before = calls.view(applied)
    cancel, call = calls.change(applied, desired)
    for serial in cancel:
        operators.cancel_build(_call_key(scene.name, serial))
    if call is None:
        return ""
    return _start(scene.name, character, calls, call, before)


def _start(scene_name: str, character, calls: outfit_calls.SceneCalls, call: outfit_calls.Call, before: dict) -> str:
    """Start the program for `call` (`before`: the outfit its progress line counts changes from)."""
    labels = outfit_calls.change_labels(before, call.request)
    message = _run(scene_name, character, call.serial, call.request,
                   "Changing " + ", ".join(labels) if labels else "Changing the outfit")
    if message:
        calls.finished(call.serial, False, block(character))
    return message


def _run(scene_name: str, character, serial: int, desired: dict, label: str) -> str:
    record = character.build or {}
    source = record.get("source") or {}
    chf = str(source.get("file") or "") if source.get("kind") == "chf" else ""
    gender = "" if chf else str(record.get("gender") or "").lower()
    # The package's face choice set: other options are a package conflict (WOR-1671).
    choice_set = record.get("choices") or {}
    return operators.start_build(
        export_root(character),
        str(block(character).get("package") or ""),
        chf=chf,
        gender=gender,
        texture_mip=int(record.get("texture_mip") or 0),
        wear=outfit_calls.wear_list(desired),
        outfit=True,
        attach=gear.attach_list(desired.get("ports") or []),
        choices=str(choice_set.get("set") or ""),
        styles=[str(s) for s in choice_set.get("styles") or []],
        on_success=lambda result: _finished(scene_name, serial, result),
        on_failure=lambda result: _finished(scene_name, serial, None),
        label=label,
        key=_call_key(scene_name, serial),
    )


def _finished(scene_name: str, serial: int, result) -> str:
    """The call `serial` ended (`result` None: failed or cancelled); put its outfit
    on the character when it is still wanted."""
    calls = _scenes.get(scene_name)
    scene = bpy.data.scenes.get(scene_name)
    if calls is None or scene is None:
        return ""
    use, cancel, start = calls.finished(serial, result is not None, block(state.get(scene)))
    for older in cancel:
        operators.cancel_build(_call_key(scene_name, older))
    message = ""
    try:
        if result is not None:
            message = apply_outfit(scene_name, result) if use else "Replaced by a newer choice."
    finally:
        if start is not None:  # a waiting change takes the freed place (WOR-1923)
            character = state.get(scene)
            failed = _start(scene_name, character, calls, start, block(character))
            message = " ".join(m for m in (message, failed) if m)
    return message


def take_off(context: bpy.types.Context, port: str) -> str | None:
    """Take the item on the row `port` off in the scene with no call (`take_off.plan`)
    when no outfit call runs for the scene; return "" or a plain fault, or `None`
    when the program must make the change."""
    from . import armour_scene  # bpy work, kept out of the import of the panel

    calls = _scenes.get(context.scene.name)
    if calls is not None and (calls.live() or calls.desired is not None):
        return None  # a running call may carry the item: the clear goes to `request_outfit` (WOR-1918)
    character = state.get(context.scene)
    root = character.package_root
    if root is None:
        return None
    try:
        change = take_off_plan.plan(block(character), armour_scene.worn_outfit(root), port)
        if change is None:
            return None
        armour_scene.apply_outfit(context, root, change.outfit)
    except armour_scene.OutfitError as exc:
        return str(exc)
    character.outfit_json = json.dumps(change.block)
    picture.render_later(context.scene.name)
    return ""


def _not_worn_line(data: dict) -> str:
    missing = [f"{n.get('class')} ({n.get('cause')})" for n in data.get("not_worn") or []]
    removed = [f"{n.get('class')} ({n.get('cause')})" for n in data.get("not_attached") or []]
    lines = (["Not worn: " + "; ".join(missing) + "."] if missing else []) + (
        ["Not carried: " + "; ".join(removed) + "."] if removed else [])
    return " ".join(lines)


def apply_outfit(scene_name: str, result) -> str:
    """Put the outfit of `result` on the character of its scene, as one undo step."""
    from . import armour_scene  # bpy work, kept out of the import of the panel

    scene = bpy.data.scenes.get(scene_name)
    if scene is None:
        raise RuntimeError(f"The scene {scene_name} no longer exists.")
    character = state.get(scene)
    if character.package_root is None:
        raise RuntimeError("The character is no longer in the scene.")
    data = result.data
    if not data.get("outfit"):
        raise RuntimeError("StarBreaker gave a result with no outfit.")
    found = catalogue(character)
    from .panel import window_override

    with bpy.context.temp_override(**window_override(bpy.context, scene)):
        root = character.package_root
        armour_scene.apply_outfit(bpy.context, root, data["outfit"])
        anchors = armour_scene.slot_anchors(root, data["outfit"])
        character.outfit_json = json.dumps(outfit_block(data, found, anchors, block(character)))
        picture.render_later(scene.name)
        bpy.ops.ed.undo_push(message="StarBreaker: change the outfit")
    return _not_worn_line(data) or "The outfit is on the character."


_set_items: list[tuple] = []  # Blender needs a Python reference to enum items


def _set_names(self, context: bpy.types.Context | None) -> list[tuple]:
    global _set_items
    if context is None:
        return _set_items
    character = state.get(context.scene)
    gender = str(block(character).get("gender") or "")
    try:
        found = catalogue(character)
    except ValueError:
        return []
    items = []
    for index, (name, pieces) in enumerate(found.sets(gender).items()):
        words = [found.slot_words.get(p.type, p.type) for p in pieces]
        items.append((name, name, " · ".join(w[:1].upper() + w[1:] for w in words), "NONE", index))
    _set_items = items
    return _set_items


class STARBREAKER_OT_character_set(bpy.types.Operator):
    """Wear a set: each piece of the set goes on its slot, the other slots keep theirs"""

    bl_idname = "starbreaker.character_set"
    bl_label = "Set"
    bl_options = {"REGISTER", "INTERNAL"}
    bl_property = "name"

    name: EnumProperty(name="Set", items=_set_names)  # type: ignore[assignment]

    @classmethod
    def poll(cls, context: bpy.types.Context) -> bool:
        return not operators.job_running(operators.PROGRESS_KEY) and operators.is_current_export(cls, context) and state.get(context.scene).package_root is not None

    def invoke(self, context: bpy.types.Context, event: bpy.types.Event) -> set[str]:
        context.window_manager.invoke_search_popup(self)
        return {"RUNNING_MODAL"}

    def execute(self, context: bpy.types.Context) -> set[str]:
        character = state.get(context.scene)
        current = block(character)
        found = catalogue(character)
        pieces = found.sets(str(current.get("gender") or "")).get(self.name)
        if not pieces:
            self.report({"ERROR"}, f"{self.name} is not a set of the catalogue.")
            return {"CANCELLED"}
        view = view_block(context.scene)
        rows = [(p.key, p.name, p.type) for p in pieces]
        if not outfit_calls.set_wearable(view, rows):
            words = sorted({found.slot_words.get(p.type, p.type) for p in pieces})
            self.report({"ERROR"}, f"{self.name} cannot go on: the character has no {', '.join(words)} slot. "
                        "Wear an undersuit first: it holds the armour slots.")
            return {"CANCELLED"}
        desired = outfit_calls.set_after(view, rows)
        message = request_outfit(context, desired)
        if message:
            self.report({"ERROR"}, message)
            return {"CANCELLED"}
        return {"FINISHED"}


CLASSES = (STARBREAKER_OT_character_set,)


def register() -> None:
    for cls in CLASSES:
        bpy.utils.register_class(cls)


def unregister() -> None:
    _scenes.clear()  # `operators.unregister` stops the calls
    for cls in reversed(CLASSES):
        bpy.utils.unregister_class(cls)
