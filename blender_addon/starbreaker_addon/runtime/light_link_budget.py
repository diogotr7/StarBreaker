"""Cycles' light linking limit for new receiver collections (bpy-free; ``importer/area_lights.py``, WOR-1892).

Cycles keeps at most 64 receiver collections and 64 light sets per scene. A light set is one
distinct membership of an object (the receiver collections that hold it; an object of a receiver
collection counts even when it is not in the scene); objects in none share the default set. Past either limit Cycles prints ``Maximum number of light linking ...
exceeded`` and drops the links of some emitters, which then light every surface (Blender 5.3.1,
measured: 63 one-object sets fit, 64 leak one lamp). ``grant_receivers`` admits new collections,
in the order given, only while both counts stay within the limit.
"""

from __future__ import annotations

from collections import Counter
from collections.abc import Hashable, Iterable, Mapping

CYCLES_LIGHT_LINKING_LIMIT = 64  # Blender's cap on receiver collections and on light sets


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
