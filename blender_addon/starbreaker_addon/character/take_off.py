"""Take an item off with no StarBreaker call, when the outfit less the item is the whole change (WOR-1917).

bpy-free. A `character build` call costs 10 s or more, also when it writes
nothing. A take-off needs it only when the item changes other parts of the
outfit. `plan(block, outfit, port)` gives the change for the clear of the row
`port` (`TakeOff`: the `outfit` block less the items, and the slot and port
rows with that row empty), or `None` when the program must make it.

The items that come off are the entries of `outfit` whose port is `port` or
below it (a rifle's loadout parts are inside its entry). The change is local
when each of them is a rigid item (`rigid[]`) that

- hides no port (`hidden_ports` empty: `covered_ports`, `covered_objects` and
  `slots[].hidden_by` stay; an outfit with no `hidden_ports`, made by an older
  program, is not known),
- publishes no `head_tags` (the head items it chooses stay), and
- owns no slot or port row (a backpack's ports give the core's ports back).

Rigid items are not in the zone rule (`character::clothing::hidden_zones`
takes the body and the garments), so `covered_zones` stay too. A garment
always takes the call: it changes zones, hidden ports and the transferable
ports of the pieces under it. The emptied rows are what a call would give;
the "removed" lines of the last change go, as after a call (each item asked
for is on its row).
"""

from __future__ import annotations

import copy
from dataclasses import dataclass
from typing import Any

SEP = "/"


@dataclass(frozen=True)
class TakeOff:
    outfit: dict[str, Any]  # the outfit block without the items
    block: dict[str, Any]  # the `outfit.Outfit` rows with the row emptied


def _key(entry: dict[str, Any]) -> str:
    return SEP.join(entry.get("port_path") or [])


def _at_or_below(key: str, port: str) -> bool:
    return key == port or key.startswith(port + SEP)


def _local(item: dict[str, Any]) -> bool:
    return "hidden_ports" in item and not item["hidden_ports"] and not item.get("head_tags")


def plan(block: dict[str, Any], outfit: dict[str, Any] | None, port: str) -> TakeOff | None:
    """The take-off of the item on the row `port` with no call, or `None` (see the module doc)."""
    outfit = outfit or {}
    if any(_at_or_below(_key(p), port) for p in outfit.get("pieces") or []):
        return None
    rigid = outfit.get("rigid") or []
    gone = [r for r in rigid if _at_or_below(_key(r), port)]
    if not gone or not all(_local(r) for r in gone):
        return None
    rows = [*(block.get("slots") or []), *(block.get("ports") or [])]
    if any(row["port"].startswith(port + SEP) for row in rows):
        return None
    new_outfit = dict(outfit, rigid=[r for r in rigid if not _at_or_below(_key(r), port)])
    new_block = copy.deepcopy(block)
    for row in [*(new_block.get("slots") or []), *(new_block.get("ports") or [])]:
        if row["port"] == port:
            row["current"] = None
    new_block["removed"] = []
    return TakeOff(new_outfit, new_block)
