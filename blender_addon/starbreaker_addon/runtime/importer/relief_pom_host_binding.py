"""Bind relief-only POM decal faces to clones of the host material under them (WOR-1388).

Called from ``BuildersMixin._rebind_mesh_decal_for_host`` for the translated relief-only POM
slots (``_relief_pom_multiplies_host``). For each decal face: the host face under it
(``relief_pom_host_mesh.move_host_values_under_decals``, which also moves the host's corner
values onto it), then the clone of that face's host material with the decal in it
(``relief_pom_host_material.build_relief_pom_host_material``), one per (decal, host) pair.
A face whose host material makes no clone keeps the decal slot and gets its own corner
values back. ``restore_decal_faces`` does the same for decal slots that draw no clone.

- ``bind_relief_pom_host_clones(importer, obj, relief_slots)`` -> faces moved.
- ``ensure_relief_pom_host_clone(importer, decal, host)`` -> the clone, or None.
- ``restore_decal_faces(importer, obj, slots)`` -> faces restored.
"""

from __future__ import annotations

from typing import Any

import bpy

from .relief_pom_host_material import RELIEF_POM_HOST_MODE, build_relief_pom_host_material
from .relief_pom_host_mesh import DECAL_LAYER_NAMES, move_host_values_under_decals, restore_decal_values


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
    # When no clone builds, the stale one stays: each mesh's own refresh folds its faces
    # back to the decal slot (`_restore_generated_decal_host_variant_polygons`), where they
    # get the overlay.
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


def bind_relief_pom_host_clones(importer: Any, obj: Any, relief_slots: dict[int, Any]) -> int:
    """Move each face of ``relief_slots`` (slot index -> decal material) to its host clone."""
    polygons = getattr(getattr(obj, "data", None), "polygons", None)
    if not polygons or not relief_slots:
        return 0
    host_by_slot = {
        index: slot.material
        for index, slot in enumerate(getattr(obj, "material_slots", []) or [])
        if slot is not None and importer._material_is_mesh_decal_host_candidate(slot.material)
    }
    decal_faces = [p.index for p in polygons if p.material_index in relief_slots]
    host_faces = [p.index for p in polygons if p.material_index in host_by_slot]
    if not decal_faces:
        return 0
    mesh = importer._local_mesh_for_edit(obj)  # same face order in the copy
    polygons = mesh.polygons
    hosts = move_host_values_under_decals(mesh, decal_faces, host_faces) if host_faces else {}

    slot_by_pair: dict[tuple[int, int], int | None] = {}
    unbound: list[int] = []
    changed = 0
    for face in decal_faces:
        decal = relief_slots[polygons[face].material_index]
        host_face = hosts.get(face)
        host = host_by_slot.get(polygons[host_face].material_index) if host_face is not None else None
        if host is None:
            unbound.append(face)
            continue
        pair = (importer._id_pointer(decal), importer._id_pointer(host))
        if pair not in slot_by_pair:
            clone = ensure_relief_pom_host_clone(importer, decal, host)
            slot_by_pair[pair] = None if clone is None else importer._object_material_index_for_variant(obj, clone)
        target = slot_by_pair[pair]
        if target is None:
            unbound.append(face)
            continue
        polygons[face].material_index = target
        changed += 1
    restore_decal_values(mesh, unbound)
    return changed


def restore_decal_faces(importer: Any, obj: Any, slots: list[tuple[int, Any]]) -> int:
    """Give the faces of decal ``slots`` that draw no host clone their own corner values back
    (a decal that was a host clone in an earlier build, then built another way)."""
    mesh = getattr(obj, "data", None)
    uv_layers = getattr(mesh, "uv_layers", None)
    if uv_layers is None or not any(uv_layers.get(name) is not None for name in DECAL_LAYER_NAMES.values()):
        return 0
    indices = {index for index, _material in slots}
    faces = [p.index for p in mesh.polygons if p.material_index in indices]
    if not faces:
        return 0
    return restore_decal_values(importer._local_mesh_for_edit(obj), faces)
