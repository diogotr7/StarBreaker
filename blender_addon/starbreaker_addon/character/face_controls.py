"""The live face colours and amounts of a character (bpy-free; WOR-1670).

The exporter writes `root_entity.character.controls` in `scene.json`
(`docs/decomposed-export-contract.md`): one control per shader parameter
that the game's character customizer edits, with its value from the
character file, its range and the materials it reaches; and one pattern
control per texture slot that the character file fills (on or off).

`parse_controls` reads the block. `controls_for` gives the controls of one
submaterial (by its material's source path and index), so the material
builder links each input to its control. `panel_groups` gives the fold-out
groups of section 2, in the exporter's order. The node side is
`face_nodes.py`, the panel `face_panel.py`.
"""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import Any

COLOUR = "colour"
FLOAT = "float"
PATTERN = "pattern"
KINDS = (COLOUR, FLOAT, PATTERN)


@dataclass(frozen=True)
class Target:
    material: str
    submaterials: tuple[int, ...]


@dataclass(frozen=True)
class Control:
    id: str
    group: str
    group_name: str
    input: str
    kind: str
    value: Any
    targets: tuple[Target, ...]
    range: tuple[float, float] | None = None
    item: str | None = None
    label: str | None = None
    #: The customizer place of the group (`None`: a pattern group, an older export).
    order: int | None = None
    raw: dict = field(default_factory=dict, compare=False, repr=False)


def _material_key(path: str) -> str:
    """A material path as both sides write it: no `Data/` root, `/`, lower case."""
    key = path.replace("\\", "/").lower()
    return key[len("data/"):] if key.startswith("data/") else key


def place(data: dict) -> int | None:
    """The `order` of a control or slot record: the customizer place of its group (WOR-1703)."""
    order = data.get("order")
    return order if isinstance(order, int) and not isinstance(order, bool) else None


def _control(data: Any) -> Control | None:
    if not isinstance(data, dict):
        return None
    kind = data.get("type")
    if kind not in KINDS or not data.get("id") or not data.get("input"):
        return None
    targets = []
    for target in data.get("targets") or []:
        if isinstance(target, dict) and target.get("material"):
            targets.append(Target(str(target["material"]), tuple(int(i) for i in target.get("submaterials") or [])))
    value = data.get("value")
    if kind == COLOUR:
        if not (isinstance(value, list) and len(value) == 3):
            return None
        value = tuple(float(c) for c in value)
    elif kind == FLOAT:
        if not isinstance(value, (int, float)):
            return None
        value = float(value)
    else:
        value = bool(value)
    span = data.get("range")
    return Control(
        id=str(data["id"]),
        group=str(data.get("group") or ""),
        group_name=str(data.get("group_name") or data.get("group") or ""),
        input=str(data["input"]),
        kind=kind,
        value=value,
        targets=tuple(targets),
        range=(float(span[0]), float(span[1])) if isinstance(span, list) and len(span) == 2 else None,
        item=data.get("item"),
        label=data.get("label"),
        order=place(data),
        raw=data,
    )


def parse_controls(scene: Any) -> list[Control]:
    """The controls of the character of a `scene.json` (empty: not a character, or an older export).

    A control whose value is missing or of the wrong shape is left out: the
    material keeps the value of its graph record."""
    root = scene.get("root_entity") if isinstance(scene, dict) else None
    character = root.get("character") if isinstance(root, dict) else None
    block = character.get("controls") if isinstance(character, dict) else None
    controls = [_control(item) for item in block or []]
    return [control for control in controls if control is not None]


def controls_for(controls: list[Control], material_path: str | None, index: int) -> dict[str, Control]:
    """The controls of the submaterial `index` of the material at `material_path`, by input name."""
    if not material_path:
        return {}
    key = _material_key(material_path)
    found: dict[str, Control] = {}
    for control in controls:
        for target in control.targets:
            if _material_key(target.material) == key and index in target.submaterials:
                found.setdefault(control.input, control)
    return found


def panel_groups(controls: list[Control]) -> list[tuple[str, str, list[Control]]]:
    """The fold-out groups of section 2: (group, name, controls), in the order of the block."""
    groups: dict[str, tuple[str, list[Control]]] = {}
    for control in controls:
        groups.setdefault(control.group, (control.group_name, []))[1].append(control)
    return [(group, name, members) for group, (name, members) in groups.items()]


def control_label(control: Control) -> str:
    """The row label of a control: its item (a dye of one item) and its label or input."""
    label = control.label or control.input
    return f"{control.item}: {label}" if control.item else label


def signature(controls: list[Control]) -> str:
    """What the node group of the controls is made from: a new build that changes it resets the group."""
    return "|".join(f"{c.id}:{c.kind}:{c.value}:{c.range}" for c in controls)
