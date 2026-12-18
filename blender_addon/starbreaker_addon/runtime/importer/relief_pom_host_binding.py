"""The host of each split POM decal slot, and the relief-only POM host clone (WOR-1388, WOR-2511).

The exporter binds each POM decal face to the host surface under it in the mesh asset
(``docs/decomposed-export-contract.md``, "Decal host split", WOR-2500): bound faces sit in an
extra slot per (decal slot, host slot) pair, and the ``starbreaker_decal_host_slots`` mesh
property names each one's host slot. So binding sets a slot material and the mesh stays
linked (``BuildersMixin._bind_split_pom_decal_slots``). A translated relief-only POM slot
draws the clone of its host's material with the decal in it
(``relief_pom_host_material.build_relief_pom_host_material``), one per (decal, host) pair.

- ``decal_host_slots(mesh)`` -> the host slot of each mesh slot, -1 when it has none.
- ``ensure_relief_pom_host_clone(importer, decal, host)`` -> the clone, or None.
"""

from __future__ import annotations

from typing import Any

import bpy

from ..constants import PROP_DECAL_HOST_SLOTS
from .relief_pom_host_material import RELIEF_POM_HOST_MODE, build_relief_pom_host_material


def decal_host_slots(mesh: Any) -> list[int]:
    """The exporter's host slot of each slot of ``mesh``; empty when it wrote none."""
    get = getattr(mesh, "get", None)
    raw = get(PROP_DECAL_HOST_SLOTS) if callable(get) else None
    return [int(index) for index in raw] if raw is not None else []


def _remove(material: Any) -> None:
    try:
        bpy.data.materials.remove(material, do_unlink=True)
    except TypeError:
        bpy.data.materials.remove(material)


def ensure_relief_pom_host_clone(importer: Any, decal: Any, host: Any) -> Any:
    """The copy of ``host`` that draws ``decal`` on it, built once per import."""
    base = importer._decal_host_variant_base_material(decal)
    host_key = importer._decal_host_material_key(host)
    base_key = importer._decal_host_material_key(base)
    name = f"{importer._decal_host_variant_base_name(decal)}__host_relief_{host_key}"
    stale = bpy.data.materials.get(name)
    if importer._decal_host_variant_was_issued(stale, base_key, host_key, RELIEF_POM_HOST_MODE):
        return stale
    # A clone from an earlier import: the host or the decal may have changed, so build it
    # again. Other meshes can hold the stale one (the name is per decal and host, not per
    # mesh): they get the new clone, or their decal faces would point at an empty slot.
    # When no clone builds, None is returned and the split slot keeps the decal material
    # the refresh gave it (no face moves: the mesh stays linked), so it gets the overlay.
    clone = host.copy()
    # An Illum relief POM is a multiply-blend decal: albedo only (WOR-2435).
    if not build_relief_pom_host_material(clone, base, blend_normal=not importer._illum_pom_is_relief_only(base)):
        _remove(clone)
        return None
    if stale is not None:
        stale.user_remap(clone)
        _remove(stale)
    clone.name = name
    clone["starbreaker_decal_host_material_key"] = host_key
    clone["starbreaker_decal_host_base_key"] = base_key
    clone["starbreaker_decal_host_material_name"] = getattr(host, "name", "")
    clone["starbreaker_mesh_decal_variant_mode"] = RELIEF_POM_HOST_MODE
    importer._set_decal_host_variant_identity(clone, base_key, host_key, RELIEF_POM_HOST_MODE)
    importer._issue_decal_host_variant(clone)
    return clone
