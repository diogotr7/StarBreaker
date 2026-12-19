"""The outfit block of a character build: the rows of sections 4 and 5 (WOR-1511).

bpy-free. `Outfit.parse` reads the `outfit` block that the panel keeps in
`StarBreakerCharacterState.outfit_json`:

- `slots`: one row for each armour or clothes slot (section 4),
- `ports`: one row for each item port of the outfit (section 5),
- `choices`: the pieces or items that each row accepts.

Each row (`Row`) names its game port, its display text, the bone that anchors
it on the body (the hotspot and the slot-map order), the worn piece or item,
and the reason when the row cannot be used. All of it comes from the build
result; the add-on has no slot or port list. The block is the form that WOR-1511
proposes for C2 / W1 (`port` and `exported` are required; broken data
raises); until those steps write it, the layout prototype reads a
mock block (`tests/fixtures/character_outfit_mock.json`).
`order_by_height` and `alternate_sides` lay the rows out next to the picture;
`shared_anchor_steps` spreads the hotspots that share a bone.
"""

from __future__ import annotations

import json
from dataclasses import dataclass
from typing import Any

SLOTS = "slots"
PORTS = "ports"


@dataclass(frozen=True)
class Choice:
    key: str  # the class name (the CLI argument)
    name: str  # the display name from the game data
    exported: bool  # its files are in the export root (else a choice starts an export)


@dataclass(frozen=True)
class Row:
    port: str
    label: str
    anchor: str  # bone name on the character's armature ("" = none)
    current: str  # display name of the worn piece or item ("" = empty)
    reason: str  # why the row cannot be used ("" = usable)
    owner: str  # display name of the piece that owns the port ("" = the body)
    category: str = ""  # a slot's catalogue category (`armour.ARMOUR`, `armour.CLOTHES`); "" for a port

    @property
    def usable(self) -> bool:
        return not self.reason


def _row(value: dict[str, Any]) -> Row:
    worn = value.get("current") or {}
    return Row(
        port=str(value["port"]),
        label=str(value.get("label") or value["port"]),
        anchor=str(value.get("anchor") or ""),
        current=str(worn.get("name") or ""),
        reason=str(value.get("reason") or ""),
        owner=str(value.get("owner") or ""),
        category=str(value.get("category") or ""),
    )


@dataclass(frozen=True)
class Outfit:
    data: dict[str, Any]

    @classmethod
    def parse(cls, text: str) -> Outfit:
        """`""` is "no outfit"; any other text must be the block (else `ValueError`)."""
        value = json.loads(text) if text else {}
        if not isinstance(value, dict):
            raise ValueError(f"The outfit block is not an object: {type(value).__name__}")
        return cls(value)

    def rows(self, kind: str, category: str | None = None) -> list[Row]:
        """The rows of `kind`; with `category`, only the slots of that category."""
        rows = [_row(v) for v in self.data.get(kind) or []]
        return rows if category is None else [r for r in rows if r.category == category]

    def row(self, port: str) -> Row | None:
        return next((r for kind in (SLOTS, PORTS) for r in self.rows(kind) if r.port == port), None)

    def choices(self, port: str) -> list[Choice]:
        return [
            Choice(str(c["class"]), str(c.get("name") or c["class"]), bool(c["exported"]))
            for c in (self.data.get("choices") or {}).get(port) or []
        ]

    def with_current(self, port: str, key: str | None) -> Outfit:
        """A copy with `key` on `port` (`None` clears it)."""
        choice = next((c for c in self.choices(port) if c.key == key), None) if key else None
        if key and choice is None:
            raise KeyError(f"{key} is not a choice of {port}")
        data = json.loads(json.dumps(self.data))
        for kind in (SLOTS, PORTS):
            for value in data.get(kind) or []:
                if value["port"] == port:
                    value["current"] = {"class": choice.key, "name": choice.name} if choice else None
        return Outfit(data)

    def dumps(self) -> str:
        return json.dumps(self.data)


def order_by_height(rows: list[Row], heights: dict[str, float]) -> list[Row]:
    """Top of the body first. A row with no known anchor keeps its place at the end."""
    known = [r for r in rows if r.anchor in heights]
    known.sort(key=lambda r: -heights[r.anchor])  # stable: equal heights keep data order
    return known + [r for r in rows if r.anchor not in heights]


def shared_anchor_steps(anchors: list[str]) -> list[float]:
    """For each hotspot (by its anchor bone, in draw order), its step from the bone.

    Hotspots on one bone sit side by side, centred on it: 0 for a bone of its
    own, -0.5 and 0.5 for two, -1, 0 and 1 for three. One step is one button width.
    """
    count = {a: anchors.count(a) for a in anchors}
    seen: dict[str, int] = {}
    steps = []
    for anchor in anchors:
        index = seen.get(anchor, 0)
        seen[anchor] = index + 1
        steps.append(index - (count[anchor] - 1) / 2)
    return steps


def alternate_sides(rows: list[Row]) -> tuple[list[Row], list[Row]]:
    """Left and right call-out columns: every other row, so both sides run top to bottom."""
    return rows[0::2], rows[1::2]
