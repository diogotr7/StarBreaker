"""Sections 4 and 5 actions: a pick, a clear or a set asks StarBreaker for the new outfit (WOR-1444, WOR-1447).

`request_outfit` starts one `character build --wear <class>... --attach
<port>=<class>... --outfit` call (`operators.start_build`) for the character in
the scene, with the source, package and options of its build record (also its
face choice set, `--choices` / `--style`, WOR-1671), so the
export goes to the same export root and only missing files are written. The
carried items go with each request (`gear.attach_list`): the outfit is the
request's. `apply_outfit` (in the timer, when the call ends) stores the new slot
and port rows (`outfit_block`), puts the outfit on the character in the scene
(`armour_scene.apply_outfit`), draws the picture again and makes one undo step. `STARBREAKER_OT_character_set` is the "Set"
search pop-up: each set of the catalogue for the character's gender, with the
slots it fills in its tooltip.
"""

from __future__ import annotations

import json

import bpy
from bpy.props import EnumProperty

from ..runtime.constants import PROP_EXPORT_ROOT
from . import armour, gear, operators, outfit, picture, state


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


def request_outfit(context: bpy.types.Context, wear: list[str], attach: list[str] | None = None) -> str:
    """Start the call for the outfit `wear` with the items `attach` (`None`: the
    items on the port rows now); return "" or why it did not start."""
    character = state.get(context.scene)
    if attach is None:
        attach = gear.attach_list(block(character).get("ports") or [])
    record = character.build or {}
    source = record.get("source") or {}
    chf = str(source.get("file") or "") if source.get("kind") == "chf" else ""
    gender = "" if chf else str(record.get("gender") or "").lower()
    # The package's face choice set: other options are a package conflict (WOR-1671).
    choice_set = record.get("choices") or {}
    scene_name = context.scene.name
    return operators.start_build(
        export_root(character),
        str(block(character).get("package") or ""),
        chf=chf,
        gender=gender,
        texture_mip=int(record.get("texture_mip") or 0),
        wear=wear,
        outfit=True,
        attach=attach,
        choices=str(choice_set.get("set") or ""),
        styles=[str(s) for s in choice_set.get("styles") or []],
        on_success=lambda result: apply_outfit(scene_name, result),
        label="Changing the outfit",
    )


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
        return not operators.job_running() and state.get(context.scene).package_root is not None

    def invoke(self, context: bpy.types.Context, event: bpy.types.Event) -> set[str]:
        context.window_manager.invoke_search_popup(self)
        return {"RUNNING_MODAL"}

    def execute(self, context: bpy.types.Context) -> set[str]:
        character = state.get(context.scene)
        current = block(character)
        pieces = catalogue(character).sets(str(current.get("gender") or "")).get(self.name)
        if not pieces:
            self.report({"ERROR"}, f"{self.name} is not a set of the catalogue.")
            return {"CANCELLED"}
        message = request_outfit(context, armour.wear_with_set(current, pieces))
        if message:
            self.report({"ERROR"}, message)
            return {"CANCELLED"}
        return {"FINISHED"}


CLASSES = (STARBREAKER_OT_character_set,)


def register() -> None:
    for cls in CLASSES:
        bpy.utils.register_class(cls)


def unregister() -> None:
    for cls in reversed(CLASSES):
        bpy.utils.unregister_class(cls)
