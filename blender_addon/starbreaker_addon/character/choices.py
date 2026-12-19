"""The face choices of a character (bpy-free; WOR-1671).

The exporter writes `root_entity.character.choices` in `scene.json`
(`docs/decomposed-export-contract.md`): one slot per customizer feature that
picks a style (`item`: hair, beard, stubble, brows) or a pattern (`pattern`:
makeup, tattoo, blemish), with its options and the option of the character
file (`current`). An option the package does not hold is `exported: false`.

- `parse_choices` reads the block (`None`: not a character, or an older export).
- `chosen_options` gives the option of each slot: the stored choice (the package
  root's `starbreaker_character_choices`, JSON) where it is still an exported
  option of the slot, else the file's.
- `hidden_names`: the package objects that the choices hide. An object in some
  item option of a slot is shown only when it is in the chosen option and the
  outfit does not cover it (`outfit.covered_objects`, the head-wear rule of
  WOR-1601); `armour_scene` hides them with the covered objects.
- `linked_swaps`: the objects that take the material file of another object
  when an option is chosen (the scalp follows the hair style).
- `pattern_image`: the image of a pattern option (`None`: the slot's engine
  default, `shader_graph.slot_defaults` of the target material);
  `stored_pattern`: the chosen image for one texture slot of one submaterial,
  for the material build.
- `panel_folds`: the fold-outs of section 2 in the game's customizer order
  (`order` of each control and slot, WOR-1703).
"""

from __future__ import annotations

import json
from dataclasses import dataclass, field
from typing import Any

from .face_controls import Target, _material_key, place

ITEM = "item"
PATTERN = "pattern"
NONE_LABEL = "None"
#: The package root's chosen options, slot id to option id (JSON; saved in the `.blend`).
PROP_CHOICES = "starbreaker_character_choices"
#: A sample node's texture slot (`TexSlotN`), set by the material build from `slot_defaults`.
PROP_TEXTURE_SLOT = "starbreaker_texture_slot"


@dataclass(frozen=True)
class Linked:
    port: str
    objects: tuple[str, ...]
    material_from: str


@dataclass(frozen=True)
class Option:
    id: str
    label: str
    exported: bool
    objects: tuple[str, ...] = ()
    linked: tuple[Linked, ...] = ()
    image: str | None = None
    reason: str = ""

    @property
    def title(self) -> str:
        """The option's text in the panel and the menu."""
        return self.label or self.id or NONE_LABEL


@dataclass(frozen=True)
class Slot:
    id: str
    kind: str
    label: str
    current: str
    options: tuple[Option, ...]
    port: str = ""
    input: str = ""
    targets: tuple[Target, ...] = ()
    #: The panel group of the slot (a control group id, or the slot's own id).
    group: str = ""
    #: The customizer place of the group (`None`: an older export).
    order: int | None = None

    @property
    def group_id(self) -> str:
        return self.group or self.id

    @property
    def title(self) -> str:
        return self.label or self.id

    @property
    def allows_none(self) -> bool:
        return any(o.id == "" and o.exported for o in self.options)

    def option(self, option_id: str) -> Option | None:
        return next((o for o in self.options if o.id == option_id), None)


@dataclass(frozen=True)
class Choices:
    set: str
    styles: tuple[str, ...]
    slots: tuple[Slot, ...]
    raw: dict = field(default_factory=dict, compare=False, repr=False)

    def slot(self, slot_id: str) -> Slot | None:
        return next((s for s in self.slots if s.id == slot_id), None)


def _option(data: dict) -> Option:
    linked = tuple(
        Linked(str(item.get("port") or ""), tuple(str(n) for n in item.get("objects") or []), str(item["material_from"]))
        for item in data.get("linked") or [] if isinstance(item, dict) and item.get("material_from")
    )
    image = data.get("image")
    return Option(
        id=str(data.get("id") or ""),
        label=str(data.get("label") or ""),
        exported=bool(data.get("exported")),
        objects=tuple(str(n) for n in data.get("objects") or []),
        linked=linked,
        image=str(image) if image else None,
        reason=str(data.get("reason") or ""),
    )


def _slot(data: Any) -> Slot | None:
    if not isinstance(data, dict) or not data.get("id") or data.get("kind") not in (ITEM, PATTERN):
        return None
    targets = tuple(
        Target(str(t["material"]), tuple(int(i) for i in t.get("submaterials") or []))
        for t in data.get("targets") or [] if isinstance(t, dict) and t.get("material")
    )
    return Slot(
        id=str(data["id"]),
        kind=str(data["kind"]),
        label=str(data.get("label") or ""),
        current=str(data.get("current") or ""),
        options=tuple(_option(o) for o in data.get("options") or [] if isinstance(o, dict)),
        port=str(data.get("port") or ""),
        input=str(data.get("input") or ""),
        targets=targets,
        group=str(data.get("group") or ""),
        order=place(data),
    )


def parse_choices(scene: Any) -> Choices | None:
    """The choices block of a `scene.json` (`None` when it has none)."""
    root = scene.get("root_entity") if isinstance(scene, dict) else None
    character = root.get("character") if isinstance(root, dict) else None
    block = character.get("choices") if isinstance(character, dict) else None
    if not isinstance(block, dict):
        return None
    slots = tuple(s for s in (_slot(item) for item in block.get("slots") or []) if s is not None)
    return Choices(str(block.get("set") or ""), tuple(str(s) for s in block.get("styles") or []), slots, block)


def chosen_options(block: Choices | None, stored: str | None) -> dict[str, str]:
    """Slot id to its chosen option id: the stored choice if the slot still offers it, else the file's."""
    if block is None:
        return {}
    try:
        saved = json.loads(stored) if stored else {}
    except ValueError:
        saved = {}
    saved = saved if isinstance(saved, dict) else {}
    chosen = {}
    for slot in block.slots:
        option = slot.option(str(saved[slot.id])) if slot.id in saved else None
        chosen[slot.id] = option.id if option is not None and option.exported else slot.current
    return chosen


def stored_text(chosen: dict[str, str]) -> str:
    return json.dumps(chosen, sort_keys=True)


def hidden_names(block: Choices | None, chosen: dict[str, str], covered: set[str] | frozenset[str]) -> set[str]:
    """The package object names that the choices hide (see the module doc); `covered`: the outfit's."""
    hidden: set[str] = set()
    for slot in block.slots if block is not None else ():
        if slot.kind != ITEM:
            continue
        in_options = {name for option in slot.options for name in option.objects}
        option = slot.option(chosen.get(slot.id, slot.current))
        shown = {name for name in option.objects if name not in covered} if option is not None else set()
        hidden |= in_options - shown
    return hidden


def linked_swaps(slot: Slot, option_id: str) -> list[tuple[str, str]]:
    """(object, object whose material file it takes) for each linked object of the option."""
    option = slot.option(option_id)
    return [(name, link.material_from) for link in option.linked for name in link.objects] if option else []


def pattern_image(slot: Slot, option_id: str) -> str | None:
    """The export-root path of the option's image (`None`: the slot's engine default)."""
    option = slot.option(option_id)
    return option.image if option is not None else None


def slot_default(submaterial: dict | None, slot_name: str) -> str | None:
    """The engine default image of the texture slot `slot_name` in a submaterial record."""
    graph = (submaterial or {}).get("shader_graph") or {}
    for entry in (graph.get("slot_defaults") or {}).values():
        if isinstance(entry, dict) and str(entry.get("slot") or "").lower() == slot_name.lower():
            return entry.get("image") or None
    return None


def slot_textures(submaterial: dict | None) -> dict[str, str]:
    """Graph texture name to its texture slot (`TexSlotN`), from `slot_defaults`."""
    graph = (submaterial or {}).get("shader_graph") or {}
    return {
        str(name): str(entry["slot"])
        for name, entry in (graph.get("slot_defaults") or {}).items()
        if isinstance(entry, dict) and entry.get("slot")
    }


def targets_material(slot: Slot, material_path: str | None, index: int) -> bool:
    if not material_path:
        return False
    key = _material_key(material_path)
    return any(_material_key(t.material) == key and index in t.submaterials for t in slot.targets)


def stored_pattern(
    block: Choices | None, chosen: dict[str, str], material_path: str | None, index: int, slot_name: str
) -> tuple[Slot, str] | None:
    """The pattern slot (and its chosen option) that fills `slot_name` of this submaterial, if one does
    and the choice is not the file's (the file's image is already the material's)."""
    for slot in block.slots if block is not None else ():
        if slot.kind != PATTERN or slot.input.lower() != slot_name.lower():
            continue
        if not targets_material(slot, material_path, index):
            continue
        option_id = chosen.get(slot.id, slot.current)
        return (slot, option_id) if option_id != slot.current else None
    return None


def not_exported_message(slot: Slot, option: Option) -> str:
    message = (f"{option.title} is not in this package: export with Choices "
               "'All for this sex' or 'Selected styles'")
    return f"{message} ({option.reason})." if option.reason else message + "."


def panel_folds(groups: list[tuple[str, str, list]], block: Choices | None) -> list[tuple[str, str, list[Slot], list]]:
    """The fold-outs of section 2: (group, title, choice rows, controls), from the control groups
    (`face_controls.panel_groups`) and the choice slots. They follow the game's customizer (the
    lowest `order` of their controls and rows); a fold-out with no place (a pattern group, an older
    export) comes after them, in the block's order."""
    inside, alone = panel_sections(block, [group for group, _, _ in groups])
    folds = [(group, name or group, inside.get(group, []), members) for group, name, members in groups]
    folds += [("choice/" + slot.id, slot.title, [slot], []) for slot in alone]

    def key(fold: tuple[str, str, list[Slot], list]) -> tuple[int, int]:
        orders = [o for o in [*(c.order for c in fold[3]), *(s.order for s in fold[2])] if o is not None]
        return (0, min(orders)) if orders else (1, 0)

    return sorted(folds, key=key)


def panel_sections(block: Choices | None, groups: list[str]) -> tuple[dict[str, list[Slot]], list[Slot]]:
    """The choice rows of section 2: those inside the fold-out of the control group that the slot
    names (`group`, else its id), and the others, each its own fold-out, in the block's order."""
    inside: dict[str, list[Slot]] = {}
    alone: list[Slot] = []
    for slot in block.slots if block is not None else ():
        if slot.group_id in groups:
            inside.setdefault(slot.group_id, []).append(slot)
        else:
            alone.append(slot)
    return inside, alone
