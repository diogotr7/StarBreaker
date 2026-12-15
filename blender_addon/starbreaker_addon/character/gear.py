"""Section 5 (Weapons and gear) from the game data: item catalogue, port rows, the `--attach` list.

bpy-free (WOR-1447). The add-on has no port list: the rows are the carry ports
of the `character build` result (`ports[]`, `docs/decomposed-export-contract.md`,
"Character build"), and the menus read the export root's `character_items.json`.

- `ItemCatalogue.parse` / `load_items`: the item catalogue (class, display
  name, type, sub-type, size, tags and grip hands of each item that a carry
  port accepts).
- `fits(item, port)`: the exporter's fit rule (`CarryPort::accepts`): a type
  with a sub-type the port lists (an empty list takes any), a size in
  `min_size`..`max_size`, each required tag (`$tag` matches `tag`), and on a
  hand port a grip for the port's hand (`hand_mode` in the item's `grips`). A
  hand port lists almost every type; the catalogue has only the types of the
  carry ports, so the hand row offers the items that also fit a carry port
  (plan 3.2) and that the hand can hold (WOR-1658).
- `port_block`: the `ports` rows of `outfit.Outfit` for a result: key (the port
  path joined with "/"), label, the piece that owns the port, the item on it,
  the reason when it cannot be used, and the anchor bone (the port bone; on a
  rigid owner, such as a backpack, the port bone is a node of its mesh, so the
  anchor is the bone the owner hangs on). `removed` lists the items of the
  previous rows that the new outfit could not keep, with the cause; `given_back`
  (only when the result has `ports_given_back`), by the key of each worn rigid
  item, the rows it gives back when it comes off: `{index, row}`, `row` in the
  same form and `index` its place in the program's list without the item
  (WOR-1983, `take_off.plan`).
- `attach_list`: the `--attach` list of the rows. A request names a port by its name when one row has it, else by
  its key: an outfit change can move a port (a backpack takes the back ports of
  the core) and the name follows it.
- `fill_magazine_rows`: the default loadout parts of each carried item (a rifle's
  magazine) on the free ports that take them; a hand port is left free.
"""

from __future__ import annotations

import json
import os
from dataclasses import dataclass
from pathlib import Path
from typing import Any

ITEMS_FILE = "character_items.json"
ITEMS_SCHEMA = "starbreaker.character_items"
ITEMS_VERSION = 3
SEP = "/"


@dataclass(frozen=True)
class Item:
    key: str  # the class name (the CLI argument)
    name: str  # the display name from the game data
    type: str
    sub_type: str
    size: int
    tags: tuple[str, ...]
    grips: tuple[str, ...]  # the hands (`EHandMode`) the item has a grip for


class ItemCatalogue:
    def __init__(self, items: list[Item]) -> None:
        self.items = items
        self._by_key = {i.key.lower(): i for i in items}

    @classmethod
    def parse(cls, text: str) -> ItemCatalogue:
        value = json.loads(text)
        if value.get("schema") != ITEMS_SCHEMA or value.get("version") != ITEMS_VERSION:
            raise ValueError(
                f"The item catalogue is {value.get('schema')} version {value.get('version')}; "
                f"this add-on reads {ITEMS_SCHEMA} version {ITEMS_VERSION}."
            )
        return cls([
            Item(str(i["class"]), str(i["display_name"]), str(i["type"]), str(i.get("sub_type") or ""),
                 int(i["size"]), tuple(str(t) for t in i.get("tags") or ()),
                 tuple(str(g) for g in i.get("grips") or ()))
            for i in value["items"]
        ])

    def item(self, key: str) -> Item | None:
        return self._by_key.get(key.lower())

    def name(self, key: str) -> str:
        item = self.item(key)
        return item.name if item else key

    def choices(self, port: dict[str, Any]) -> list[Item]:
        """The items that `port` (a `ports[]` row) takes, by display name."""
        return sorted((i for i in self.items if fits(i, port)), key=lambda i: i.name.lower())


_loaded: dict[str, tuple[float, ItemCatalogue]] = {}


def load_items(export_root: str) -> ItemCatalogue:
    """The item catalogue of an export root (read again when the file changes)."""
    path = Path(export_root) / ITEMS_FILE
    try:
        stamp = os.stat(path).st_mtime
    except OSError as exc:
        raise ValueError(f"The export folder has no item catalogue ({path}): {exc.strerror}.") from exc
    cached = _loaded.get(str(path))
    if cached is None or cached[0] != stamp:
        cached = (stamp, ItemCatalogue.parse(path.read_text(encoding="utf-8")))
        _loaded[str(path)] = cached
    return cached[1]


def fits(item: Item, port: dict[str, Any]) -> bool:
    """The exporter's fit rule (see the module doc)."""
    typed = any(
        str(t["type"]).lower() == item.type.lower()
        and (not t.get("sub_types") or item.sub_type.lower() in {s.lower() for s in t["sub_types"]})
        for t in port.get("types") or []
    )
    if not typed or not int(port.get("min_size", 0)) <= item.size <= int(port.get("max_size", 0)):
        return False
    if port.get("hand") and str(port.get("hand_mode") or "") not in item.grips:
        return False
    tags = {t.lower() for t in item.tags}
    return all(str(tag).lstrip("$").lower() in tags for tag in port.get("required_tags") or [])


def _key(port_path: list[str]) -> str:
    return SEP.join(port_path)


def _owner_bones(outfit: dict[str, Any] | None) -> dict[str, str]:
    """Class of each rigid item to the bone it hangs on (the anchor of its ports)."""
    return {str(r["class"]): str(r.get("bone") or "") for r in (outfit or {}).get("rigid") or []}


def port_block(result: dict[str, Any], previous: list[dict[str, Any]] | None = None) -> dict[str, Any]:
    """The `ports` rows and the `removed` items for a `character build` result (see the module doc).

    `previous`: the rows it replaces. An item that was on a previous row and is
    neither on a new row nor in `not_attached` was not asked for; one in
    `not_attached` is removed, with its cause.
    """
    owner_bones = _owner_bones(result.get("outfit"))
    rows = [_port_row(port, owner_bones) for port in result.get("ports") or []]
    names = {(row["current"] or {}).get("class", "").lower(): (row["current"] or {}).get("name", "")
             for row in previous or []}
    removed = [
        f"{names.get(str(n.get('class')).lower()) or n.get('class')}: {n.get('cause')}"
        for n in result.get("not_attached") or []
    ]
    block = {"ports": rows, "removed": removed}
    if "ports_given_back" in result:
        block["given_back"] = {
            _key(g["port_path"]): [{"index": int(port["index"]), "row": _port_row(port, owner_bones)}
                                   for port in g.get("ports") or []]
            for g in result["ports_given_back"]
        }
    return block


def _port_row(port: dict[str, Any], owner_bones: dict[str, str]) -> dict[str, Any]:
    item = port.get("item")
    anchor = owner_bones.get(str(port.get("owner")), "") if port.get("owner_rigid") else str(port.get("bone") or "")
    return {
        "port": _key(port["port_path"]),
        "name": str(port["port"]),
        "label": str(port.get("label") or port["port"]),
        "anchor": anchor,
        "owner": str(port.get("owner_name") or ""),
        "hand": bool(port.get("hand")),
        "hand_mode": str(port.get("hand_mode") or ""),
        "types": port.get("types") or [],
        "min_size": port.get("min_size", 0),
        "max_size": port.get("max_size", 0),
        "required_tags": port.get("required_tags") or [],
        "reason": str(port.get("reason") or ""),
        "current": {"class": item["class"], "name": item.get("name") or item["class"]} if item else None,
    }


def _request_port(rows: list[dict[str, Any]], row: dict[str, Any]) -> str:
    name = str(row.get("name") or "")
    same = [r for r in rows if str(r.get("name") or "").lower() == name.lower()] if name else []
    return name if len(same) == 1 else row["port"]


def attach_list(rows: list[dict[str, Any]]) -> list[str]:
    """The `--attach` values (`<port>=<class>`) of the items on `rows`."""
    return [f"{_request_port(rows, r)}={r['current']['class']}" for r in rows if r.get("current")]



def fill_magazine_rows(rows: list[dict[str, Any]], outfit: dict[str, Any] | None, catalogue: ItemCatalogue) -> list[dict[str, Any]]:
    """The rows with the free ports filled with the carried items' loadout parts.

    The parts are the default loadout of each carried item (`rigid[].loadout`);
    a part fits a port by the catalogue's fit rule, so a magazine goes on a
    magazine port and a sight on none. A hand port is left free (it holds a
    weapon, though it also accepts a magazine). The free usable ports take them in turn,
    one carried item after the other, so each item gets its share.
    """
    per_item: list[list[Item]] = []
    for rigid in (outfit or {}).get("rigid") or []:
        parts = [catalogue.item(str(p.get("class"))) for p in rigid.get("loadout") or []]
        parts = [p for p in parts if p is not None]
        if parts:
            per_item.append(parts)
    filled = [dict(r) for r in rows]
    turn = 0
    for row in filled:
        if row.get("current") or row.get("reason") or row.get("hand") or not per_item:
            continue
        for step in range(len(per_item)):
            parts = per_item[(turn + step) % len(per_item)]
            part = next((p for p in parts if fits(p, row)), None)
            if part is not None:
                row["current"] = {"class": part.key, "name": part.name}
                turn = (turn + step + 1) % len(per_item)
                break
    return filled
