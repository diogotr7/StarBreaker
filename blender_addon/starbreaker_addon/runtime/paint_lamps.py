"""The shadow blockers of the lamps in the paint table (WOR-3916). The format is in ``paint_table.py``.

In the Realistic mode a lamp can leave meshes out of its shadows: a collection of its own
(``importer/lamp_blockers.py``). The rays that find them meet the faces that the paint draws, so the collection can
be another one in another paint. The exporter found them in every paint, and a swap takes them from the file.
In the Game match mode no lamp has one, and a change back to Realistic finds them again for the paint of then.
"""

from __future__ import annotations

import json
from typing import Any, Iterable, NamedTuple

import bpy

from .constants import PROP_AREA_LIGHT_REPORT, PROP_AREA_RECEIVERS, PROP_PAINT_BLOCKER_PREFIX, PROP_PAINT_BLOCKERS


class LampRow(NamedTuple):
    lamp: Any
    blockers: list[Any]  # [paint number]: a collection, or None


def lamp_row(obj: Any, places: list[int]) -> LampRow | None:
    """``places``: the numbers in the list of ``obj``. ``None``: a collection of the list is missing."""
    blockers = [None if place == -1 else obj.get(f"{PROP_PAINT_BLOCKER_PREFIX}{place}") for place in places]
    is_whole = all(place == -1 or isinstance(blocker, bpy.types.Collection) for place, blocker in zip(places, blockers))
    return LampRow(obj, blockers) if is_whole else None


def table_collections(objects: Iterable[Any]) -> set[Any]:
    """The collections of the table on ``objects``. The pass must not remove them: other paints use them."""
    lamps = [obj for obj in objects if PROP_PAINT_BLOCKERS in obj]
    pointers = (obj[key] for obj in lamps for key in obj.keys() if key.startswith(PROP_PAINT_BLOCKER_PREFIX))
    return {pointer for pointer in pointers if isinstance(pointer, bpy.types.Collection)}


def show_blockers(changes: Any, package_root: Any, objects: Iterable[Any], rows: list[LampRow], target: int) -> list[Any]:
    """Give each lamp the collection of the paint ``target``. The collections that it replaced."""
    def is_own(collection: Any) -> bool:
        return collection.get(PROP_AREA_RECEIVERS) in (package_root, package_root.name)

    replaced = []
    for lamp, blockers in rows:
        old = lamp.light_linking.blocker_collection
        if old is not None and not is_own(old):
            continue  # the user's
        if changes.set_attribute(lamp.light_linking, "blocker_collection", blockers[target]) and old is not None:
            replaced.append(old)
    report = package_root.get(PROP_AREA_LIGHT_REPORT)
    if rows and report:
        shown = [obj.light_linking.blocker_collection for obj in objects if obj.type == "LIGHT"]
        count = sum(collection is not None and is_own(collection) for collection in shown)
        report = json.dumps({**json.loads(report), "lamps_with_shadow_exclusions": count}, sort_keys=True)
        changes.set_property(package_root, PROP_AREA_LIGHT_REPORT, report)
    return replaced
