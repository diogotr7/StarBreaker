"""The .mtl ID of each material slot, and the record a hidden ID gets (WOR-1333).

Engine rule: a face keeps its .mtl ID when the ship swaps its .mtl for a paint
.mtl, and the ID indexes the new .mtl. So a slot resolves to its ID first (the
ID written on the native mesh material, or for older libraries the ID its
built material recorded or its name in the SOURCE sidecar). The authored ID
indexes the target sidecar directly. A target with no record for the ID hides it there (the exporter drops
NoDraw and hidden submaterials from a sidecar): the slot gets a NoDraw record. A slot past the
paint's .mtl has a record with the engine's default material (WOR-4194, ``material_slots.rs``).
"""
from __future__ import annotations

import json
import re
from collections.abc import Collection
from typing import Any

from ...manifest import MaterialSidecar, SubmaterialRecord
from ..constants import PROP_SOURCE_MATERIAL_ID, PROP_SUBMATERIAL_JSON
from ..package_ops import _canonical_source_name, _scene_instance_from_object


# Versioned native library suffix written by the WOR-3039 exporter.
_NATIVE_LAYOUT_SUFFIX = re.compile(r"__m1-[0-9a-f]{24}_LOD[0-9]+(?:__child)?\.blend\Z", re.IGNORECASE)

# The ``record_key`` of a slot that the sidecar has no record for (``NO_RECORD_KEY`` in the exporter).
NO_RECORD_KEY = "no_record"

DECAL_HOST_VARIANT_MARKERS = ("__decal_", "__host_mat_", "__host_rgb_", "__host_")
_DECAL_HOST_VARIANT_PROPS = (
    "starbreaker_decal_host_material_key",
    "starbreaker_decal_host_channel",
    "starbreaker_decal_host_rgb_key",
    "starbreaker_decal_host_composite_mode",
)


def is_decal_host_variant(material: Any) -> bool:
    """Whether ``material`` is a decal-host variant the import generated."""
    if material is None or not callable(getattr(material, "get", None)):
        return False
    name = getattr(material, "name", "") or ""
    if any(marker in name for marker in DECAL_HOST_VARIANT_MARKERS):
        return True
    return any(material.get(prop) is not None for prop in _DECAL_HOST_VARIANT_PROPS)


def release_generated_slot_overrides(obj: Any, finished_slots: Collection[int] = ()) -> int:
    """Hand each slot whose mesh material is a generated decal-host variant back to the
    mesh (``link = DATA``); return how many changed. Before WOR-1549 a repaint of a second
    instance of a shared mesh overrode such a slot on the object with the clone's host,
    which hid the decal (WOR-1580). The mesh's clone is the binder's result. An override in
    ``finished_slots`` is the exporter's (``material_handoff.py``) and stays."""
    mesh_materials = getattr(getattr(obj, "data", None), "materials", None)
    if mesh_materials is None:
        return 0
    changed = 0
    slots = list(getattr(obj, "material_slots", []) or [])
    for index, (slot, mesh_material) in enumerate(zip(slots, mesh_materials)):
        if index not in finished_slots and is_decal_host_variant(mesh_material) and slot.link == "OBJECT":
            slot.link = "DATA"
            changed += 1
    return changed


def authored_slot_ids(obj: Any) -> list[int | None] | None:
    """Read the native library's IDs from the mesh, underneath object overrides."""
    mesh = obj.data
    mesh_materials = getattr(mesh, "materials", None)
    if mesh_materials is None:
        return None
    values = [
        material.get(PROP_SOURCE_MATERIAL_ID)
        if material is not None and not is_decal_host_variant(material)
        else None
        for material in mesh_materials
    ]
    if all(value is None for value in values):
        # A versioned library can lack IDs on every slot. Use its mesh reference
        # to distinguish it from a legacy library whose names are the only clue.
        library_path = getattr(getattr(mesh, "library", None), "filepath", None)
        if not library_path:
            instance = _scene_instance_from_object(obj)
            library_path = instance.mesh_asset if instance is not None else None
        if not library_path or _NATIVE_LAYOUT_SUFFIX.search(library_path) is None:
            return None
    return [value if type(value) is int and value >= 0 else None for value in values]


def report_unresolved_slots(obj: Any, ship: str, mapping: list[int | None]) -> bool:
    """Report unresolved native slots and indicate whether their layout can be reused."""
    unresolved = {
        index: material
        for index, (slot_id, material) in enumerate(zip(mapping, obj.data.materials))
        if slot_id is None and not is_decal_host_variant(material)
    }
    if not unresolved:
        return False
    face_counts = dict.fromkeys(unresolved, 0)
    for polygon in obj.data.polygons:
        index = polygon.material_index
        if index in face_counts:
            face_counts[index] += 1
    for index, material in unresolved.items():
        name = getattr(material, "name", None)
        if name is not None or face_counts[index]:
            print(
                f"StarBreaker: unresolved material binding: ship={ship!r} object={obj.name!r} "
                f"slot={index} name={name!r} faces={face_counts[index]}"
            )
    return True


def recorded_submaterial_index(material: Any) -> int | None:
    """The .mtl ID a built material recorded in its submaterial JSON."""
    if material is None or not callable(getattr(material, "get", None)):
        return None
    payload = material.get(PROP_SUBMATERIAL_JSON)
    if not isinstance(payload, str):
        return None
    try:
        index = json.loads(payload).get("index")
    except (json.JSONDecodeError, AttributeError):
        return None
    return index if isinstance(index, int) else None


def _index_by_name(
    name: str | None,
    slot_index: int,
    by_name: dict[str, SubmaterialRecord],
    by_name_all: dict[str, list[SubmaterialRecord]],
) -> int | None:
    if not name:
        return None
    canonical = _canonical_source_name(name).strip()
    record = by_name.get(canonical)
    if record is not None:
        return record.index
    candidates = by_name_all.get(canonical)
    if not candidates:
        # .mtl names are case-insensitive: a mesh shared between ships can carry another
        # .mtl's spelling (Ironclad turret `Decal_Branding` vs `decal_branding`, WOR-2725).
        folded = canonical.casefold()
        candidates = [
            record for key, records in by_name_all.items() if key.casefold() == folded for record in records
        ]
    if candidates:
        # Several source records share the name: the name does not decide the ID.
        # Kept from the earlier name mapping: the candidate nearest the slot.
        return min(candidates, key=lambda item: abs(item.index - slot_index)).index
    return None


def slot_mtl_ids(
    slot_materials: list[Any],
    mesh_materials: list[Any] | None,
    slot_names: list[str | None] | None,
    source_by_name: dict[str, SubmaterialRecord],
    source_by_name_all: dict[str, list[SubmaterialRecord]],
) -> list[int | None] | None:
    """The .mtl ID of each slot, or None when no slot has an ID or a material to name one.

    A slot whose mesh material is a generated decal-host variant has no ID (WOR-1549);
    an authored slot that an earlier build overrode with one resolves from its mesh
    material and slot name (WOR-1580)."""
    ids: list[int | None] = []
    for slot_index, slot_material in enumerate(slot_materials):
        mesh_material = (
            mesh_materials[slot_index] if mesh_materials is not None and slot_index < len(mesh_materials) else None
        )
        if is_decal_host_variant(mesh_material):
            ids.append(None)
            continue
        # A generated variant (an earlier build's output) gives no ID: a relief clone
        # records its host's. The slot under it may still be authored (WOR-1580).
        if is_decal_host_variant(slot_material):
            slot_material = None
        index = recorded_submaterial_index(slot_material)
        if index is None:
            index = recorded_submaterial_index(mesh_material)
        if index is None:
            names = (
                slot_names[slot_index] if slot_names is not None and slot_index < len(slot_names) else None,
                getattr(slot_material, "name", None),
                getattr(mesh_material, "name", None),
            )
            for name in names:
                index = _index_by_name(name, slot_index, source_by_name, source_by_name_all)
                if index is not None:
                    break
        ids.append(index)
    has_material = any(material is not None for material in (*slot_materials, *(mesh_materials or ())))
    return ids if has_material or any(index is not None for index in ids) else None


def unresolved_placeholder_submaterial(target: MaterialSidecar) -> SubmaterialRecord:
    """The record of a slot whose placeholder names a submaterial the source sidecar lacks.

    The engine draws every slot with a .mtl that has no <SubMaterials> (GetSafeSubMtl; the
    exporter's ``material_slots.rs``). Its sidecar has one record and no root attributes: the
    Nox retro thrusters draw a Scythe mesh with one (WOR-3113). Otherwise the exporter drops
    only NoDraw and hidden submaterials, so the .mtl hides the slot (WOR-2725)."""
    if len(target.submaterials) == 1 and not (target.raw.get("authored_material_set") or {}).get("attributes"):
        return target.submaterials[0]
    return hidden_submaterial(-1, None)


def hidden_submaterial(index: int, source_submaterial: SubmaterialRecord | None) -> SubmaterialRecord:
    """The NoDraw record of an ID the target sidecar hides.

    The exporter writes the same one with the same key, so an identity finds its material (WOR-4101)."""
    name = source_submaterial.submaterial_name if source_submaterial is not None else ""
    return SubmaterialRecord.from_value(
        {
            "index": index, "submaterial_name": name, "record_key": NO_RECORD_KEY,
            "shader": "NoDraw", "shader_family": "NoDraw",
        }
    )
