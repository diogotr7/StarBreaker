"""The finished materials of the hair, beard and brow options, from the table in `scene.blend` (WOR-3920).

The exporter (WOR-3903) writes the materials that each option gives its linked objects (the scalp takes
the material file of the hair) and which one goes in which slot: "Choice Table" in
`docs/decomposed-export-contract.md`. A change from the table builds nothing.

- `read(root, slot_id, option_id)` -> the materials of each mesh that the option changes, in slot order.
  The rows are checked before the first change (`ChoiceTableError`). Empty: no table (an older exporter),
  or an option that the exporter could not finish; the caller builds its materials.
- `apply(context, root, materials)` sets the slots and runs the closing passes.
"""

from __future__ import annotations

import json
from typing import Any

import bpy

from ..runtime.constants import PROP_CHOICE_MATERIALS, PROP_CHOICE_REGISTRY, PROP_CHOICE_SLOTS_PREFIX, PROP_ENTITY_NAME

CHOICE_TABLE_SCHEMA = 1


class ChoiceTableError(RuntimeError):
    """The table in the file cannot be used. Nothing was changed."""

    def __init__(self, problem: str) -> None:
        super().__init__(f"The hair table of this character is damaged: {problem}. "
                         "Nothing was changed. Export the character again.")


def read(root: Any, slot_id: str, option_id: str) -> dict[Any, list[Any]]:
    text, registry = root.get(PROP_CHOICE_MATERIALS), root.get(PROP_CHOICE_REGISTRY)
    if text is None and registry is None:
        return {}
    try:
        table = json.loads(text)
        schema = table["schema"]
        rows = {row["object"]: row["row"] for row in table["rows"]
                if (row["slot"], row["option"]) == (slot_id, option_id)}
    except (TypeError, ValueError, KeyError):
        raise ChoiceTableError("its list cannot be read") from None
    if schema != CHOICE_TABLE_SCHEMA:
        raise ChoiceTableError(f"this add-on cannot read version {schema!r} of it")
    if not hasattr(registry, "get"):
        raise ChoiceTableError("its list of materials is missing")
    found = {}
    for obj in root.children_recursive:
        row = rows.get(obj.get(PROP_ENTITY_NAME))
        if row is not None and obj.type == "MESH":
            found[obj] = _materials(obj, f"{PROP_CHOICE_SLOTS_PREFIX}{row}", registry)
    return found


def _materials(obj: Any, name: str, registry: Any) -> list[Any]:
    numbers = obj.get(name)
    if numbers is None or isinstance(numbers, str) or not hasattr(numbers, "__len__"):
        raise ChoiceTableError(f"{obj.name!r} has no list {name}")
    if len(numbers) != len(obj.material_slots):
        raise ChoiceTableError(f"{obj.name!r} has {len(obj.material_slots)} slots, but a row of {len(numbers)}")
    if any(slot.link != "OBJECT" for slot in obj.material_slots):
        raise ChoiceTableError(f"a slot of {obj.name!r} belongs to the shared mesh, not to the object")
    materials = [registry.get(str(number)) for number in numbers]
    if not all(isinstance(m, bpy.types.Material) and m.node_tree is not None and len(m.node_tree.nodes) for m in materials):
        raise ChoiceTableError(f"a material of {obj.name!r} is missing or not finished")
    return materials


def apply(context: Any, root: Any, materials: dict[Any, list[Any]]) -> None:
    from . import finished_items

    for obj, row in materials.items():
        for slot, material in zip(obj.material_slots, row):
            slot.material = material
    put_on = {material for row in materials.values() for material in row}
    finished_items.close(context, root, list(materials), put_on)
