"""Cycles' light linking limit for new receiver collections (bpy-free; ``importer/area_lights.py``, WOR-1892).

Cycles keeps at most 64 receiver collections and 64 light sets per scene. A light set is one
distinct membership of an object (the receiver collections that hold it; an object of a receiver
collection counts even when it is not in the scene); objects in none share the default set. Past either limit Cycles prints ``Maximum number of light linking ...
exceeded`` and drops the links of some emitters, which then light every surface (Blender 5.3.1,
measured: 63 one-object sets fit, 64 leak one lamp). ``grant_receivers`` admits new collections,
in the order given, only while both counts stay within the limit. Shadow links (blocker collections)
have the same two limits, counted apart from the receivers.
"""

from __future__ import annotations

from collections import Counter
from collections.abc import Hashable, Iterable, Mapping
from typing import Any

CYCLES_LIGHT_LINKING_LIMIT = 64  # Blender's cap on receiver collections and on light sets


def scene_links(objects: Iterable[Any], attribute: str, without: Iterable[Any] = ()) -> tuple[dict[Any, frozenset], set[Any]]:
    """Each object's link collections, and the collections that emitters use. ``attribute`` of the light
    linking: ``receiver_collection`` or ``blocker_collection``. The links of the lamps ``without`` do not count.

    Cycles also counts a member that is not in the scene (the Empty of an empty room)."""
    objects, without = list(objects), set(without)
    in_use = {getattr(obj.light_linking, attribute) for obj in objects if obj not in without} - {None}
    memberships: dict[Any, frozenset] = {obj: frozenset() for obj in objects}
    for collection in in_use:
        for obj in collection.all_objects:
            memberships[obj] = memberships.get(obj, frozenset()) | {collection}
    return memberships, in_use


def is_over_limit(objects: Iterable[Any], limit: int = CYCLES_LIGHT_LINKING_LIMIT) -> bool:
    """True when Cycles drops links in a scene of these objects."""
    objects = list(objects)
    links = (scene_links(objects, attribute) for attribute in ("receiver_collection", "blocker_collection"))
    return any(len(in_use) > limit or len(set(memberships.values())) > limit for memberships, in_use in links)


def grant_receivers(
    memberships: Mapping[Hashable, frozenset],
    collections_in_use: int,
    planned: Iterable[tuple[Hashable, Iterable[Hashable]]],
    limit: int = CYCLES_LIGHT_LINKING_LIMIT,
) -> list[Hashable]:
    """Keys of ``planned`` (key, scene objects it would hold) that fit, given every scene object's
    current ``memberships`` and the receiver collections already used by other emitters."""
    memberships = dict(memberships)
    sets = Counter(memberships.values())
    granted = []
    for key, members in planned:
        changed = {obj: memberships.get(obj, frozenset()) | {key} for obj in set(members)}
        trial = sets.copy()
        for obj, membership in changed.items():
            if obj in memberships:
                old = memberships[obj]
                trial[old] -= 1
                if not trial[old]:
                    del trial[old]
            trial[membership] += 1
        if collections_in_use + len(granted) + 1 > limit or len(trial) > limit:
            continue
        granted.append(key)
        sets = trial
        memberships.update(changed)
    return granted
