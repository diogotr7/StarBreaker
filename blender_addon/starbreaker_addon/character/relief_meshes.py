"""The meshes of the relief decals that lie over another object, from the item files of an outfit (WOR-4064).

The host of such a decal can be in another item (the magazine lies over the rifle), so its result belongs to one
outfit. The exporter does this pass for exactly that outfit and writes each changed mesh in the item file
("Relief decals over another object" in `docs/decomposed-export-contract.md`). A change of the outfit then only
swaps meshes: a search here can find another host than the exporter, because an item that the add-on puts in
place is about 1e-7 off.

- `hosts_are_done(finished)`: the exporter did the pass for this outfit.
- `plan_swap(...)` -> the objects that take another mesh, or `None` when the add-on must do the pass: the user edited
  such a mesh, or the mesh that it comes from, and the edit stays (as in `runtime/paint_table.py`).
- `put_on(obj, new, relief, materials)`: the mesh of an item file with its slots and its source.
"""

from __future__ import annotations

from typing import Any, Iterable

import bpy

from ..runtime.constants import PROP_DECAL_FOREIGN_HOST_SLOTS, PROP_SOURCE_MESH
from ..runtime.material_handoff import PACKAGE_PASSES, POM_FOREIGN_HOSTS
from ..runtime.source_mesh import has_source, is_edited

_HOSTS_VERSION = next(step.version for step in PACKAGE_PASSES if step.name == POM_FOREIGN_HOSTS)


def hosts_are_done(finished: dict[str, Any]) -> bool:
    return (finished.get("passes") or {}).get(POM_FOREIGN_HOSTS) == _HOSTS_VERSION


def plan_swap(objects: Iterable[Any], reliefs: dict[Any, dict[str, Any]], stays: set[Any]) -> list[Any] | None:
    """`reliefs`: the entry of each object that has one. `stays`: the objects of the parts that do not change."""
    swap = []
    for obj in objects:
        relief, mesh = reliefs.get(obj), obj.data
        if obj in stays and (relief is not None or not mesh.get(PROP_DECAL_FOREIGN_HOST_SLOTS)):
            continue  # a host that only the add-on found goes
        if has_source(obj) and is_edited(mesh):
            if relief is not None or mesh.get(PROP_DECAL_FOREIGN_HOST_SLOTS):
                return None
        elif relief is not None and mesh.get(PROP_SOURCE_MESH, mesh).library is None:
            return None
        elif relief is not None or has_source(obj):
            swap.append(obj)
    return swap


def put_on(obj: Any, new: Any, relief: dict[str, Any], materials: dict[str, Any]) -> bool:
    """Give `obj` the mesh `new` of its item file. False: the mesh has other slots than the plan says."""
    old = obj.data
    source = old.get(PROP_SOURCE_MESH) or old
    slots = [*source.materials, *(name and materials[name] for name in relief["added_slots"])]
    if len(new.materials) != len(slots):
        return False
    for index, material in enumerate(slots):
        new.materials[index] = material
    new[PROP_SOURCE_MESH] = source
    obj.data = new
    if old.library is None and old.users == 0:
        bpy.data.meshes.remove(old)
    new.name = relief["mesh"]  # the old mesh had it
    return True
