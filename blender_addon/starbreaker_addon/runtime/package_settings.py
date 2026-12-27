"""The glow and wear sliders of a package with a paint table (WOR-3917), and the wear of every package.

A package with a paint table has the materials of every paint (``paint_table.py``), also of the ones that no slot
shows now. Its settings are on the package root, and each package of the file has its own:

- **Glow** (the engines and the shared glow decals): a slot shows a copy of its material with the
  strength of the slider, only while the slider is up or the engines are on. ``PROP_GLOW_ORIGIN`` of the
  copy points to the material that it stands for, and the slot gets that one back at the end. A paint
  change and the closing passes of a load read the slots, so they take the copies off first
  (``take_off_glow``) and ``sync_glow`` puts them on again after. A copy, and not the material itself: a
  part that is no engine can show the material of an engine.
  A slot that the pass over other objects added is a copy of the material of the part under the decal, so it
  follows the engine that shows that material (``is_over_engine``).
- **Wear**: an input of the material. ``sync_wear`` sets it in the materials of every paint. When another
  package shows the same material (a duplicate of the ship), this one first gets its own.
  A package with no table has its wear on the root too (``package_wear``), and the next build reads it.

A slot can belong to the mesh, and two packages can show one mesh (a duplicate of the ship). Such a slot becomes
one of the object before it changes, here and in the swap.

All projected decals of a material read its values from one group (``receiver_groups.py``). A glow copy, and a
material whose group another package uses too, first gets a copy of the group.

Nothing here builds a material or reads a package file. A package with no table keeps the way of ``package_ops``.
"""

from __future__ import annotations

import json
import math
from typing import Any, Callable, Iterable, Iterator

import bpy

from .constants import (
    INSTANCE_WEAR_INPUT,
    MATERIAL_BUILT_TRANSLATED,
    PROP_CHOICE_REGISTRY,
    PROP_DECAL_FOREIGN_HOST_SLOTS,
    PROP_GLOW_ORIGIN,
    PROP_MATERIAL_SIDECAR,
    PROP_MATERIAL_SOURCE,
    PROP_PACKAGE_READY,
    PROP_PACKAGE_WEAR,
    PROP_PAINT_REGISTRY,
    PROP_PAINT_SLOTS_PREFIX,
    PROP_SUBMATERIAL_JSON,
    PROP_TRANSLATED_WEAR,
    SCENE_WEAR_STRENGTH_PROP,
)
from .material_handoff import copy_for_addon
from .paint_table import has_paint_table, meshes_of_others, own_objects
from .receiver_groups import ReceiverOwners, remove_unused_receiver_groups, value_nodes

ENGINE, SHARED = "engine", "shared"
SetSlot = Callable[[Any, int, Any], Any]


def package_wear(package_root: Any, scene: Any) -> float:
    """The wear of this package, 0 to 1. Until its slider moves: none when the exporter wrote its materials, and
    the slider of the scene when the add-on builds them (one wear for all, as before WOR-3917)."""
    wear = package_root.get(PROP_PACKAGE_WEAR) if package_root is not None else None
    if wear is None:
        if has_paint_table(package_root) or (package_root is not None and PROP_PACKAGE_READY in package_root):
            return 0.0
        wear = getattr(scene, SCENE_WEAR_STRENGTH_PROP, 0.0)
    return max(0.0, min(1.0, float(wear)))


def _set_slot(obj: Any, index: int, material: Any) -> None:
    obj.material_slots[index].material = material


def _slots(objects: Iterable[Any]) -> Iterator[tuple[Any, int, Any]]:
    for obj in objects:
        for index, slot in enumerate(obj.material_slots):
            if slot.material is not None:
                yield obj, index, slot.material


def _registries(objects: Iterable[Any]) -> Iterator[Any]:
    for obj in objects:
        for name in (PROP_PAINT_REGISTRY, PROP_CHOICE_REGISTRY):
            registry = obj.get(name)
            if hasattr(registry, "items"):
                yield registry


def _used_materials(objects: list[Any]) -> set[Any]:
    """The materials in the slots and the registries, and the ones that a glow copy stands for."""
    used = {material for _obj, _index, material in _slots(objects)}
    used |= {m for registry in _registries(objects) for m in registry.values() if isinstance(m, bpy.types.Material)}
    return used | {origin for m in used if (origin := m.get(PROP_GLOW_ORIGIN)) is not None}


class _Others:
    """What the rest of the file uses: the other packages and the objects of the user."""

    def __init__(self, own: list[Any]) -> None:
        mine = set(own)
        self.materials = _used_materials([obj for obj in bpy.data.objects if obj not in mine])
        self._meshes = meshes_of_others(own)

    def set_slot(self, obj: Any, index: int, material: Any) -> None:
        """A slot of a mesh that another package shows too must become one of the object first."""
        slot = obj.material_slots[index]
        if slot.link == "DATA" and obj.data in self._meshes:
            slot.link = "OBJECT"
        _set_slot(obj, index, material)


# -- glow -------------------------------------------------------------------------------


def take_off_glow(package_root: Any, set_slot: SetSlot | None = None) -> None:
    """Each slot with a glow copy shows the material that the copy stands for."""
    objects = own_objects(package_root)
    set_slot = set_slot or _Others(objects).set_slot
    for obj, index, material in list(_slots(objects)):
        origin = material.get(PROP_GLOW_ORIGIN)
        if origin is not None:
            set_slot(obj, index, origin)


def sync_glow(package_root: Any, sample: bool = True) -> int:
    """Give each slot the glow of the sliders; the number of materials with a glow of a slider.
    ``sample=False``: the caller sets the light sampling of the glows after it."""
    from .package_ops import _write_engine_glow_strength, engine_glow_strength, shared_glow_strength

    objects = own_objects(package_root)
    kind_of = _glow_kinds(package_root, objects)
    others = _Others(objects)
    copies: dict[tuple[Any, str], Any] = {}
    work = []
    for obj, index, material in list(_slots(objects)):
        origin = material.get(PROP_GLOW_ORIGIN)
        kind = kind_of(obj, index, origin or material)
        # A copy that has the glow of the other slider already is not this one's too.
        if (origin is not None and kind is not None and material not in others.materials
                and material not in copies.values()):
            copies.setdefault((origin, kind), material)
        work.append((obj, index, material, origin or material, kind))
    changed = False
    for obj, index, shown, origin, kind in work:
        wanted = origin
        if kind is not None:
            wanted = copies.get((origin, kind))
            if wanted is None:
                wanted = copies[origin, kind] = copy_for_addon(origin)
                wanted.name = f"{origin.name}__{kind}_glow"
                wanted[PROP_GLOW_ORIGIN] = origin
        if wanted != shown:
            others.set_slot(obj, index, wanted)
            changed = True
    owners = ReceiverOwners(others.materials.union(origin for origin, _kind in copies))
    for (origin, kind), copy in copies.items():
        owners.own(copy, kind)
        if kind == ENGINE:
            _write_engine_glow_strength(copy, engine_glow_strength(package_root))
        else:
            _write_shared_glow(copy, shared_glow_strength(package_root))
    for material in list(bpy.data.materials):
        if material.users == 0 and material.get(PROP_GLOW_ORIGIN) is not None:
            bpy.data.materials.remove(material)
    remove_unused_receiver_groups()
    if changed and sample:
        # A material that no slot showed has no light sampling for its glow (``emission_gate.py``).
        from .lighting_mode import sync_game_match_flag

        sync_game_match_flag(bpy.context)
    return len(copies)


def _glow_kinds(package_root: Any, objects: list[Any]) -> Callable[[Any, int, Any], str | None]:
    """The slider that a material in a slot of an object follows now, or ``None``."""
    from .package_ops import (
        _engine_glow_targets, _material_source_index, _normalize_engine_glow_path, _normalize_material_sidecar_path,
        _scene_instance_from_object, _shared_glow_target_submaterial, engine_glow_on, shared_glow_strength,
    )

    engines = _engine_glow_targets(package_root) if engine_glow_on(package_root) else {}
    engine_assets = {asset for asset, _sidecar in engines}
    registry = package_root.get(PROP_PAINT_REGISTRY)
    is_shared = shared_glow_strength(package_root) != 0.0
    assets: dict[Any, str | None] = {}
    rows: dict[Any, list[list[int]]] = {}
    decals: dict[Any, bool] = {}
    hosts: dict[Any, list[tuple[Any, int, Any]]] = {}  # source of a material -> the slots that the parts have for it
    lit: dict[Any, bool] = {}

    def source(material: Any) -> tuple[str | None, int | None]:
        return _normalize_material_sidecar_path(material.get(PROP_MATERIAL_SIDECAR)), _material_source_index(material)

    def is_added(obj: Any, index: int) -> bool:
        return obj.type == "MESH" and index in obj.data.get(PROP_DECAL_FOREIGN_HOST_SLOTS, ())

    def is_over_engine(material: Any) -> bool:
        """For the slot of a relief decal over another part: a copy of the material of that part, so it names the
        same source. The file does not name the part. When a part that is no engine shows the source too,
        the decal stays dark."""
        if not hosts:
            for obj, index, shown in _slots(objects):
                if not is_added(obj, index):
                    shown = shown.get(PROP_GLOW_ORIGIN) or shown
                    hosts.setdefault(source(shown), []).append((obj, index, shown))
        key = source(material)
        if key not in lit:
            lit[key] = key in hosts and all(is_engine(*host) for host in hosts[key])
        return lit[key]

    def is_engine(obj: Any, index: int, material: Any) -> bool:
        if obj not in assets:
            instance = _scene_instance_from_object(obj)
            assets[obj] = _normalize_engine_glow_path(instance.mesh_asset) if instance is not None else None
            rows[obj] = [obj[name] for name in obj.keys() if name.startswith(PROP_PAINT_SLOTS_PREFIX)]
        if assets[obj] not in engine_assets:
            return False
        # The targets name the material file of the ship as built, and a paint can have a file of its own for the
        # part. The faces of a slot are the same in every paint, so one paint with a target there is enough.
        every_paint = [registry.get(str(row[index])) for row in rows[obj] if index < len(row)]
        return any(
            index_there in engines.get((assets[obj], sidecar), ())
            for sidecar, index_there in (source(m) for m in (material, *every_paint) if m is not None))

    def is_decal(material: Any) -> bool:
        if material not in decals:
            record = _record(material)
            decals[material] = record is not None and _shared_glow_target_submaterial(record)
        return decals[material]

    def kind(obj: Any, index: int, material: Any) -> str | None:
        if engines and (is_over_engine(material) if is_added(obj, index) else is_engine(obj, index, material)):
            return ENGINE
        return SHARED if is_shared and is_decal(material) else None

    return kind


def _record(material: Any) -> Any | None:
    from ..manifest import SubmaterialRecord

    raw = material.get(PROP_SUBMATERIAL_JSON)
    return SubmaterialRecord.from_value(json.loads(raw)) if raw else None


def _write_shared_glow(copy: Any, strength: float) -> None:
    from .package_ops import _submaterial_authored_glow

    glow = _submaterial_authored_glow(_record(copy)) + strength
    # A translated graph's input is the shader's linear glow (docs/decomposed-export-contract.md).
    if copy.get(PROP_MATERIAL_SOURCE) == MATERIAL_BUILT_TRANSLATED:
        glow = 400.0 * glow * glow
    write_input(copy, "Emission Strength", glow)


def _inputs(material: Any, name: str) -> Iterator[Any]:
    for node in value_nodes(material):
        socket = node.inputs.get(name) if node.bl_idname == "ShaderNodeGroup" else None
        if socket is not None:
            yield socket


def write_input(material: Any, name: str, value: float) -> bool:
    """Set the input ``name`` of the groups in the material; whether it has one. Thousands of decals can share
    the group with the input, and each write updates them all, so an equal value is not written again."""
    found = False
    for socket in _inputs(material, name):
        found = True
        if not math.isclose(socket.default_value, value, rel_tol=1e-6, abs_tol=1e-6):
            socket.default_value = value
    return found


# -- wear -------------------------------------------------------------------------------


def sync_wear(package_root: Any) -> int:
    """Set the wear of the package in the materials of every paint; the number of materials that changed.

    The input decides, not ``PROP_TRANSLATED_WEAR``: a relief decal on a host with no wear is a copy of the host,
    so it has no mark, and the nodes of the decal in it have the input."""
    wear = package_wear(package_root, bpy.context.scene)
    objects = own_objects(package_root)
    stale = {m for m in _used_materials(objects)
             if m.library is None and any(not math.isclose(socket.default_value, wear, abs_tol=1e-6)
                                          for socket in _inputs(m, INSTANCE_WEAR_INPUT))}
    if not stale:
        return 0
    others = _Others(objects)
    own = {material: material.copy() for material in stale & others.materials}
    if own:
        _replace(objects, own, others)
    changing = [own.get(material, material) for material in stale]
    owners = ReceiverOwners(others.materials)
    for material in changing:
        owners.own(material, INSTANCE_WEAR_INPUT)
    set_wear(changing, wear)
    remove_unused_receiver_groups()
    return len(stale)


def set_wear(materials: Iterable[Any], wear: float) -> None:
    for material in materials:
        write_input(material, INSTANCE_WEAR_INPUT, wear)
        if PROP_TRANSLATED_WEAR in material:
            material[PROP_TRANSLATED_WEAR] = wear


def _replace(objects: list[Any], own: dict[Any, Any], others: _Others) -> None:
    for registry in _registries(objects):
        for key, material in list(registry.items()):
            if material in own:
                registry[key] = own[material]
    for obj, index, material in list(_slots(objects)):
        if material in own:
            material = own[material]
            others.set_slot(obj, index, material)
        origin = material.get(PROP_GLOW_ORIGIN)
        if origin in own and material not in others.materials:
            material[PROP_GLOW_ORIGIN] = own[origin]
