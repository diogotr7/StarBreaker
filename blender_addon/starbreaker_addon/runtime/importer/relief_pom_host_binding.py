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
- ``ensure_relief_pom_clear_variant(importer, decal)`` -> the variant of a relief decal that
  draws nothing, for its faces over a light (``relief_pom_over_light.py``, WOR-3689).
"""

from __future__ import annotations

from typing import Any

import bpy

from ..constants import PROP_DECAL_HOST_MATERIAL_NAME, PROP_DECAL_HOST_SLOTS
from ..material_handoff import copy_for_addon
from .relief_pom_host_material import RELIEF_POM_HOST_MODE, build_relief_pom_host_material
from .relief_pom_overlay import PROP_MESH_DECAL_MATERIAL_MODE

#: Material property: which generated variant of a decal a material is.
PROP_DECAL_VARIANT_MODE = "starbreaker_mesh_decal_variant_mode"
#: Its value on a clear variant.
RELIEF_POM_CLEAR_MODE = "relief_pom_clear_v1"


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
    clone = copy_for_addon(host)
    if not build_relief_pom_host_material(clone, base):
        _remove(clone)
        return None
    importer._cut_relief_decal_at_hull_edge(clone)
    if stale is not None:
        stale.user_remap(clone)
        _remove(stale)
    clone.name = name
    clone["starbreaker_decal_host_material_key"] = host_key
    clone["starbreaker_decal_host_base_key"] = base_key
    clone[PROP_DECAL_HOST_MATERIAL_NAME] = getattr(host, "name", "")
    clone[PROP_DECAL_VARIANT_MODE] = RELIEF_POM_HOST_MODE
    importer._set_decal_host_variant_identity(clone, base_key, host_key, RELIEF_POM_HOST_MODE)
    importer._issue_decal_host_variant(clone)
    return clone


def ensure_relief_pom_clear_variant(importer: Any, decal: Any) -> Any:
    """The variant of ``decal`` that draws nothing, built once per import."""
    base = importer._decal_host_variant_base_material(decal)
    base_key = importer._decal_host_material_key(base)
    # The marker ``__host_`` of the name makes it a generated variant (``is_decal_host_variant``).
    name = f"{importer._decal_host_variant_base_name(decal)}__host_over_light"
    stale = bpy.data.materials.get(name)
    if importer._decal_host_variant_was_issued(stale, base_key, RELIEF_POM_CLEAR_MODE):
        return stale
    clear = base.copy()
    clear.use_nodes = True
    nodes = clear.node_tree.nodes
    nodes.clear()
    surface = nodes.new("ShaderNodeBsdfTransparent")
    surface.label = "Relief over a light is clear (WOR-3689)"
    surface.inputs[0].default_value = (1.0, 1.0, 1.0, 1.0)
    clear.node_tree.links.new(surface.outputs[0], nodes.new("ShaderNodeOutputMaterial").inputs[0])
    # It has no light. The decal can have the sampling of the lighting mode already (``emission_gate.py``).
    clear.cycles.emission_sampling = "AUTO"
    if stale is not None:  # other meshes can hold the one of an earlier import
        stale.user_remap(clear)
        _remove(stale)
    clear.name = name
    clear[PROP_MESH_DECAL_MATERIAL_MODE] = clear[PROP_DECAL_VARIANT_MODE] = RELIEF_POM_CLEAR_MODE
    importer._set_decal_host_variant_identity(clear, base_key, RELIEF_POM_CLEAR_MODE)
    importer._issue_decal_host_variant(clear)
    return clear
