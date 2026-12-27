"""The shadow blockers of the lamps in the paint table (WOR-3916). The format is in ``paint_table.py``.

In the Realistic mode a lamp can leave meshes out of its shadows: a collection of its own
(``importer/lamp_blockers.py``). The rays that find them meet the faces that the paint draws, so the collection can
be another one in another paint. The exporter found them in every paint, and a swap takes them from the file.
The exporter counted the light sets of its own file only. ``show_blockers`` gives a collection only while the whole scene
stays within the limit of Cycles, and ``lamps_are_open`` tells a manual refresh to run the pass again (WOR-4057).
``lamps_over_link_limit`` in the Realistic report: the lamps that got none because of other packages in the scene.
In the Game match mode no lamp has one, and a change back to Realistic finds them again for the paint of then.
"""

from __future__ import annotations

import json
from typing import Any, Iterable, NamedTuple

import bpy

from . import light_link_budget as budget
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


def lamps_are_open(scene: Any, package_root: Any) -> bool:
    """True when the finished lamps do not fit in the scene: all packages together are over the limit of Cycles,
    or a lamp of this package got no link because of the other packages, and there can be room now."""
    report = package_root.get(PROP_AREA_LIGHT_REPORT)
    return bool(report and json.loads(report).get("lamps_over_link_limit")) or budget.is_over_limit(scene.objects)


def show_blockers(changes: Any, scene: Any, package_root: Any, objects: Iterable[Any], rows: list[LampRow], target: int) -> list[Any]:
    """Give each lamp the collection of the paint ``target``, or none when the scene has no room for it.
    The collections that it replaced."""
    def is_own(collection: Any) -> bool:
        return collection.get(PROP_AREA_RECEIVERS) in (package_root, package_root.name)

    if not rows:
        return []
    before = {lamp: lamp.light_linking.blocker_collection for lamp, _ in rows}
    wanted = {lamp: blockers[target] for lamp, blockers in rows if before[lamp] is None or is_own(before[lamp])}  # else the user's
    memberships, in_use = budget.scene_links(scene.objects, "blocker_collection", without=wanted)
    new = [collection for collection in dict.fromkeys(wanted.values()) if collection is not None and collection not in in_use]
    fits = {None, *in_use, *budget.grant_receivers(memberships, len(in_use), ((c, c.all_objects) for c in new))}
    replaced = []
    for lamp, blockers in wanted.items():
        old = before[lamp]
        if changes.set_attribute(lamp.light_linking, "blocker_collection", blockers if blockers in fits else None) and old is not None:
            replaced.append(old)
    report = package_root.get(PROP_AREA_LIGHT_REPORT)
    if report:
        shown = [obj.light_linking.blocker_collection for obj in objects if obj.type == "LIGHT"]
        count = sum(collection is not None and is_own(collection) for collection in shown)
        report = {**json.loads(report), "lamps_with_shadow_exclusions": count}
        over_limit = sum(blockers not in fits for blockers in wanted.values())
        if over_limit:  # else the count of before stays: it can be of a lamp with no list, and only the pass clears it
            report["lamps_over_link_limit"] = over_limit
        changes.set_property(package_root, PROP_AREA_LIGHT_REPORT, json.dumps(report, sort_keys=True))
    return replaced
