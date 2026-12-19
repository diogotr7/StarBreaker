"""The outfit calls of one scene that run at the same time (WOR-1918). bpy-free.

Each pick, clear, set or "fill magazines" makes a new *desired* outfit: the
outfit block (`outfit.Outfit`) as the user wants it, made from the last desired
block (not from the outfit in the scene), so a change made while other calls
run keeps their choices. Each call asks StarBreaker for one whole desired
outfit (`wear_list`, `gear.attach_list`); the program exports outside its
export-root lock, so the calls run in parallel (contract, "Character build").

`SceneCalls` decides, with no Blender and no process:

- `change(applied, desired)`: the new desired outfit. Each running call that
  asks for an item that is neither in the scene nor desired (the user replaced
  or took it off) is cancelled. A new call starts when no running call asks
  for the desired outfit, and fewer than `cap` calls run (WOR-1923: each
  `character build` takes about 2 GB of memory). A cancelled call counts until
  its process ends. Over the cap the change waits.
- `finished(serial, ok, applied)`: whether the result of the call goes into the
  scene. Never one older than the last result in the scene, never one with an
  item the user replaced: a result goes in when each of its rows is as in the
  scene or as desired (`moves_toward`). Then the older calls stop. When a
  change waits, the freed place starts one call for the newest desired outfit
  (the waiting changes merge into it).

The rows are compared by `values`: (`slots` / `ports`, port) to the class name
(any case), plus the set pieces that have no row (`EXTRA`). The block helpers
`slot_after`, `port_after` and `set_after` make the next desired block;
`set_wearable` tells whether a set can go on at all (WOR-2048).
"""

from __future__ import annotations

import copy
from dataclasses import dataclass, field
from typing import Any

from .outfit import PORTS, SLOTS

SEP = "/"
MAX_CALLS = 3  # outfit calls that run at once per scene (~2 GB of memory each, WOR-1918)
EXTRA = "wear_extra"  # set pieces that no slot row holds (the program places them)
Key = tuple[str, str]


def values(block: dict[str, Any] | None) -> dict[Key, str]:
    """(`slots` / `ports`, port) to the class worn there ("" = empty), lower case."""
    block = block or {}
    found: dict[Key, str] = {}
    for kind in (SLOTS, PORTS):
        for row in block.get(kind) or []:
            found[(kind, row["port"])] = str((row.get("current") or {}).get("class") or "").lower()
    found[(EXTRA, "")] = ",".join(sorted(str(c).lower() for c in block.get(EXTRA) or []))
    return found


def changed(before: dict[str, Any] | None, after: dict[str, Any] | None) -> set[Key]:
    old, new = values(before), values(after)
    return {key for key in old.keys() | new.keys() if old.get(key, "") != new.get(key, "")}


def moves_toward(request: dict[str, Any], desired: dict[str, Any], applied: dict[str, Any]) -> bool:
    """Each row of `request` is as in the scene (`applied`) or as `desired`: its
    result shows no item that the user replaced or took off."""
    want, scene = values(desired), values(applied)
    return all(value in (want.get(key, ""), scene.get(key, "")) for key, value in values(request).items())


def change_labels(before: dict[str, Any] | None, after: dict[str, Any]) -> list[str]:
    """The labels of the rows that `after` changes, in row order ("Set" for set pieces)."""
    keys = changed(before, after)
    labels = [str(row.get("label") or row["port"]) for kind in (SLOTS, PORTS)
              for row in after.get(kind) or [] if (kind, row["port"]) in keys]
    return labels + (["Set"] if (EXTRA, "") in keys else [])


def wear_list(block: dict[str, Any]) -> list[str]:
    """The `--wear` list of a block: the slot rows' classes, then the set pieces with no row."""
    rows = [row["current"]["class"] for row in block.get(SLOTS) or [] if row.get("current")]
    return rows + [str(c) for c in block.get(EXTRA) or [] if c not in rows]


def _current(key: str | None, name: str) -> dict[str, str] | None:
    return {"class": key, "name": name or key} if key else None


def slot_after(block: dict[str, Any], port: str, key: str | None, name: str = "") -> dict[str, Any]:
    """`block` with `key` on the slot `port` (`None`: empty). The slots on the
    ports of the piece that leaves are emptied too (an undersuit takes its core,
    arms, legs and helmet with it)."""
    out = copy.deepcopy(block)
    below = port + SEP
    for row in out.get(SLOTS) or []:
        if row["port"] == port:
            row["current"] = _current(key, name)
        elif row["port"].startswith(below):
            row["current"] = None
    return out


def port_after(block: dict[str, Any], port: str, key: str | None, name: str = "") -> dict[str, Any]:
    """`block` with the item `key` on the carry port `port` (`None`: empty)."""
    out = copy.deepcopy(block)
    for row in out.get(PORTS) or []:
        if row["port"] == port:
            row["current"] = _current(key, name)
    return out


def set_after(block: dict[str, Any], pieces: list[tuple[str, str, str]]) -> dict[str, Any]:
    """`block` with a set on: `pieces` are (class, name, type). Each slot of a set
    type is emptied, then each piece goes on the first such slot that accepts its
    type; a piece with no slot row goes to `EXTRA`: the program places it."""
    out = copy.deepcopy(block)
    set_types = {t.lower() for _, _, t in pieces}
    rows = [row for row in out.get(SLOTS) or []
            if set_types.intersection(t.lower() for t in row.get("types") or [])]
    for row in rows:
        row["current"] = None
    extra = []
    for key, name, kind in pieces:
        row = next((r for r in rows if not r["current"]
                    and kind.lower() in (t.lower() for t in r.get("types") or [])), None)
        if row is None:
            extra.append(key)
        else:
            row["current"] = _current(key, name)
    out[EXTRA] = extra
    return out


def set_wearable(block: dict[str, Any], pieces: list[tuple[str, str, str]]) -> bool:
    """Whether a piece of the set (`pieces`: class, name, type) has a slot row.
    The rows are every wear port of the character that takes a catalogue type,
    so a piece with no row hangs only on a port that another piece of the set
    brings: with no row at all, nothing of the set can go on (the armour ports
    are on the undersuit, WOR-2048)."""
    kinds = {t.lower() for _, _, t in pieces}
    return any(kinds.intersection(t.lower() for t in row.get("types") or []) for row in block.get(SLOTS) or [])


@dataclass
class Call:
    serial: int
    request: dict[str, Any]  # the desired block it asks for
    cancelled: bool = False


@dataclass
class SceneCalls:
    """The outfit calls of one scene (see the module doc)."""

    serial: int = 0  # of the newest call
    applied_serial: int = 0  # of the newest call whose result is in the scene
    desired: dict[str, Any] | None = None  # None: as in the scene
    calls: dict[int, Call] = field(default_factory=dict)  # started and not ended
    cap: int = MAX_CALLS  # calls that run at once (cancelled ones too, until they end)
    waiting: bool = False  # a change waits for a free place (no running call asks for `desired`)

    def live(self) -> list[Call]:
        return [c for c in self.calls.values() if not c.cancelled]

    def view(self, applied: dict[str, Any]) -> dict[str, Any]:
        """The block the panel shows: the desired outfit, else the scene's."""
        return self.desired if self.desired is not None else applied

    def pending(self, applied: dict[str, Any]) -> set[Key]:
        """The rows whose desired item is not in the scene yet (a call runs for it)."""
        return changed(applied, self.desired) if self.desired is not None else set()

    def _cancel(self, calls: list[Call]) -> list[int]:
        for c in calls:
            c.cancelled = True
        return [c.serial for c in calls]

    def change(self, applied: dict[str, Any], desired: dict[str, Any]) -> tuple[list[int], Call | None]:
        """Record the new desired outfit; return the serials to cancel and the call to start (or None)."""
        self.desired = desired
        cancel = self._cancel([c for c in self.live() if not moves_toward(c.request, desired, applied)])
        self.waiting = False
        if not changed(applied, desired):
            self.desired = None if not self.live() else desired
            return cancel, None
        if any(not changed(c.request, desired) for c in self.live()):
            return cancel, None
        if len(self.calls) >= self.cap:
            self.waiting = True
            return cancel, None
        return cancel, self._new_call()

    def _new_call(self) -> Call:
        self.waiting = False
        self.serial += 1
        call = Call(self.serial, copy.deepcopy(self.desired))
        self.calls[call.serial] = call
        return call

    def finished(self, serial: int, ok: bool, applied: dict[str, Any]) -> tuple[bool, list[int], Call | None]:
        """The call `serial` ended. Return whether its result goes into the scene,
        the serials of the older calls to cancel (a newer result is in), and the
        call to start for a waiting change (or None)."""
        call = self.calls.pop(serial, None)
        if call is None:
            return False, [], None
        use = (ok and not call.cancelled and serial > self.applied_serial
               and moves_toward(call.request, self.desired or call.request, applied))
        cancel: list[int] = []
        if use:
            self.applied_serial = serial
            cancel = self._cancel([c for c in self.live() if c.serial < serial])
            if self.desired is not None and not changed(call.request, self.desired):
                self.desired = None
        start = None
        if self.waiting and self.desired is not None and changed(call.request if use else applied, self.desired):
            start = self._new_call()
        if not self.live():
            self.waiting = False
            self.desired = None  # nothing runs: the panel shows the scene (a failed change is reported)
        return use, cancel, start
