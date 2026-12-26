"""The finished materials of clothes, armour and gear, from the item files of the exporter (WOR-3920).

A `character build` result with `outfit.finished` names, for each worn or carried item, a small `.blend`
with its finished materials and the material of each slot ("Finished materials of an outfit" in
`docs/decomposed-export-contract.md`). The exporter plans them for the whole outfit, so the result is that
of a fresh export in that outfit.

- `plan(root, export_root, previous, outfit)` before the first change: the parts whose materials change, or
  `None` when the exporter did not finish the outfit (the caller builds, as before). It reads each file, and
  raises `ItemFileError` when one is missing, damaged or of another package, or when a part that stays in the
  scene must take other materials and does not have the slots that they are for (the user added one).
- `apply(context, root, plan, added)` when the objects are in place (`added`: the meshes that are new).

Only a part whose `finished` block changed gets new slots: a part that stays has the same materials, and
what the user set on them stays, also a slot that the user added. A loaded material gets the wear of the
character (`package_settings.package_wear`): the exporter writes it with none. The names of one outfit are
one set, so two parts that name the same material share it. The old materials go before the load, so the loaded ones keep their names, which the
material refresh reads. A slot that the exporter could not finish (`null`) goes back to the placeholder of
its mesh, and the refresh builds it. The materials are local: a saved file does not need the item files.

A relief decal over another item (`other_object`) has a slot of its own, on a changed copy of the mesh.
When the outfit changes, each such mesh goes back to the one before (`runtime/source_mesh.py`) and the pass
looks for the hosts again: a host can be gone, or new. The skin medium runs on each change too.

`starbreaker_translation_report` counts the materials that the last change put on, loaded or built, as it
does for a change that the add-on builds.
"""

from __future__ import annotations

import json
from dataclasses import dataclass
from pathlib import Path, PurePosixPath
from typing import Any, Iterable

import bpy

from ..runtime.constants import (
    MATERIAL_BUILT_TRANSLATED,
    PROP_DECAL_FOREIGN_HOST_SLOTS,
    PROP_ENTITY_NAME,
    PROP_INSTANCE_JSON,
    PROP_MATERIAL_SIDECAR,
    PROP_MATERIAL_SOURCE,
    PROP_MESH_ASSET,
    PROP_PALETTE_SCOPE,
    PROP_PALETTE_SCOPE_MAP,
    PROP_SCENE_PATH,
    PROP_TRANSLATION_REPORT,
)
from ..runtime.material_handoff import is_finished_material, set_steps_finished
from ..runtime.package_settings import package_wear, set_wear
from . import armour, gear_scene

FINISHED_SCHEMA = 1
#: The closing passes that read other parts of the outfit than the changed ones. The refresh also runs what needs them.
OUTFIT_PASSES = {"pom_foreign_hosts", "skin_media"}


class ItemFileError(RuntimeError):
    """The finished materials of the outfit cannot be used (a plain message)."""


@dataclass(frozen=True)
class Plan:
    export_root: Path
    finished: dict[str, Any]  # `outfit.finished`
    parts: dict[str, dict[str, Any]]  # each part of the new outfit, by object name: its `finished` block
    changed: frozenset[str]  # the parts that need other materials
    outfit_changed: bool


def _parts(outfit: dict[str, Any] | None) -> dict[str, dict[str, Any]]:
    """The `finished` block of each garment, rigid item and loadout part, by object name."""
    items = [*((outfit or {}).get("pieces") or []), *gear_scene.rigid_objects(outfit).values()]
    return {str(item["object"]): item["finished"] for item in items if item.get("finished")}


def plan(root: Any, export_root: Path, previous: dict[str, Any], outfit: dict[str, Any]) -> Plan | None:
    finished = outfit.get("finished")
    if not finished or finished.get("schema") != FINISHED_SCHEMA:
        return None
    old, new = _parts(previous), _parts(outfit)
    changed = frozenset(name for name, block in new.items() if old.get(name) != block)
    package = PurePosixPath(str(root.get(PROP_SCENE_PATH) or "")).parent
    for file, names in sorted(_needed(new, changed).items()):
        if PurePosixPath(file).parent != package:
            raise ItemFileError(f"The materials {file} are of another character. Nothing was changed.")
        missing = names - _names_in(export_root / file)
        if missing:
            raise ItemFileError(f"The item file {file} has no material {min(missing)}. Nothing was changed.")
    _check_slots(root, outfit, new, changed)
    return Plan(export_root, finished, new, changed, previous != outfit)


def _check_slots(root: Any, outfit: dict[str, Any], parts: dict[str, dict[str, Any]], changed: frozenset[str]) -> None:
    """Each mesh that stays in the scene and takes other materials has the slots that they are for."""
    garments, rigid = armour.garments(outfit), gear_scene.rigid_objects(outfit)
    for name, tops in gear_scene.entity_tops(root).items():
        for top in tops:
            asset = top.get(PROP_MESH_ASSET)
            item = garments.get(asset) or rigid.get(name)
            if item is None or item["mesh_asset"] != asset or item["object"] not in parts:
                continue  # it goes, or it is no part of the plan
            # `armour_scene` gives a garment with another material file its materials again.
            sidecar = item.get("material_sidecar")
            is_restyled = asset in garments and sidecar and top.get(PROP_MATERIAL_SIDECAR) != sidecar
            if item["object"] not in changed and not is_restyled:
                continue
            for obj in _meshes_of(top, name):
                if _find_row(obj, parts[item["object"]]) is None:
                    raise ItemFileError(f"The object {obj.name} does not have the slots that its new materials are for. "
                                        "Nothing was changed. Remove the slots that you added, or take the item off first.")


def _needed(parts: dict[str, dict[str, Any]], names: Iterable[str]) -> dict[str, set[str]]:
    """The material names that the parts `names` need from each item file."""
    needed: dict[str, set[str]] = {}
    for name in names:
        found = {m for row in parts[name]["material_slots"].values() for m in row if m is not None}
        if found:
            needed.setdefault(str(parts[name]["materials_file"]), set()).update(found)
    return needed


def _names_in(path: Path) -> set[str]:
    try:
        with bpy.data.libraries.load(str(path), link=False) as (source, _target):
            return set(source.materials)
    except OSError as exc:
        raise ItemFileError(f"The item file {path} cannot be read ({exc}). Nothing was changed.") from exc


def source_object_name(obj: Any) -> str | None:
    """The name of `obj` in its mesh asset, when the exporter or `armour_scene` stored it."""
    text = obj.get(PROP_INSTANCE_JSON)
    return json.loads(text).get("source_object_name") if text else None


def _find_row(obj: Any, block: dict[str, Any]) -> list[str | None] | None:
    """The material name of each slot of `obj`, or `None` when it has other slots. A slot after them is one
    that the pass for decals over another object added, in a scene from before the source meshes: the pass finds its decal in it."""
    slots = block["material_slots"]
    # The last one: an object that an older add-on put in the scene has no stored name.
    names = (source_object_name(obj), obj.name, gear_scene.base_name(obj.name))
    row = next((slots[name] for name in names if name in slots), None)
    added = set(obj.data.get(PROP_DECAL_FOREIGN_HOST_SLOTS, ()))
    if row is None or set(range(len(obj.material_slots))) - added != set(range(len(row))):
        return None
    return row


def _row(obj: Any, block: dict[str, Any]) -> list[str | None]:
    row = _find_row(obj, block)
    if row is None:
        raise ItemFileError(f"The object {obj.name} does not have the slots that StarBreaker names: "
                            "undo, and export the character again.")
    return row


def _meshes(root: Any) -> dict[str, list[Any]]:
    return {name: [o for top in tops for o in _meshes_of(top, name)] for name, tops in gear_scene.entity_tops(root).items()}


def _meshes_of(top: Any, name: str) -> list[Any]:
    """The meshes below `top` that carry the stamp of its package object (not an object that the user put there)."""
    return [o for o in gear_scene.objects_of(top) if o.type == "MESH" and o.get(PROP_ENTITY_NAME) == name]


def apply(context: Any, root: Any, plan: Plan, added: list[Any]) -> None:
    """Put the finished materials of `plan` on, build what is left, and run the closing passes."""
    if not plan.outfit_changed and not added:
        return
    from ..runtime.importer.shared_groups import merge_double_images
    from ..runtime.validators import _purge_orphaned_managed_materials

    touched = dict.fromkeys(added)
    touched.update(dict.fromkeys(_put_back_meshes(root)))
    meshes, new = _meshes(root), set(added)
    changed = [n for n in plan.parts if n in plan.changed or new.intersection(meshes.get(n, ()))]
    rows = {obj: _row(obj, plan.parts[n]) for n in changed for obj in meshes.get(n, ())}
    known: dict[str, Any] = {}
    for name in plan.parts.keys() - set(changed):
        for obj in meshes.get(name, ()):
            # Only read, to share its materials: one with other slots has nothing to share.
            for slot, material in zip(obj.material_slots, _find_row(obj, plan.parts[name]) or ()):
                if material is not None and is_finished_material(slot.material):
                    known[material] = slot.material
    for obj, row in rows.items():
        for slot in obj.material_slots[:len(row)]:
            slot.link, slot.material = "OBJECT", None
    _purge_orphaned_managed_materials()  # their names are free for the load
    images = set(bpy.data.images)
    for file, names in sorted(_needed(plan.parts, changed).items()):
        loaded = _load(plan.export_root / file, sorted(names - known.keys()))
        set_wear(loaded.values(), package_wear(root, context.scene))
        known.update(loaded)
    merge_double_images(set(bpy.data.images) - images)
    for obj, row in rows.items():
        placeholders = obj.data.materials
        for index, (slot, name) in enumerate(zip(obj.material_slots, row)):
            slot.material = placeholders[index] if name is None else known[name]
    _add_palette_scopes(root, plan.finished)
    put_on = {known[name] for row in rows.values() for name in row if name is not None}
    close(context, root, list({**touched, **dict.fromkeys(rows)}), put_on)


def _put_back_meshes(root: Any) -> list[Any]:
    """Each mesh that the pass for decals over another object changed is again as before it; those objects."""
    from ..runtime.paint_table import _Changes
    from ..runtime.source_mesh import has_source, put_back_sources

    objects = [obj for obj in root.children_recursive if has_source(obj)]
    before = [obj.data.as_pointer() for obj in objects]
    replaced = put_back_sources(_Changes(), objects)
    changed = [obj for obj, pointer in zip(objects, before) if obj.data.as_pointer() != pointer]
    bpy.data.batch_remove([mesh for mesh in replaced if mesh.users == 0])
    return changed


def _load(path: Path, names: list[str]) -> dict[str, Any]:
    if not names:
        return {}
    with bpy.data.libraries.load(str(path), link=False) as (_source, target):
        target.materials = list(names)
    return dict(zip(names, target.materials))  # by the name in the file: Blender can add a suffix


def _add_palette_scopes(root: Any, finished: dict[str, Any]) -> None:
    """A material that the add-on builds shares the palette group of the loaded ones."""
    if finished.get("palette_scope") and not root.get(PROP_PALETTE_SCOPE):
        root[PROP_PALETTE_SCOPE] = finished["palette_scope"]
    scopes = json.loads(root.get(PROP_PALETTE_SCOPE_MAP) or "{}")
    root[PROP_PALETTE_SCOPE_MAP] = json.dumps({**(finished.get("palette_scopes") or {}), **scopes}, sort_keys=True)


def close(context: Any, root: Any, objects: list[Any], put_on: set[Any]) -> None:
    """The refresh that keeps finished slots, builds the others of `objects` and runs the closing passes.
    `put_on`: the finished materials that this change set."""
    from ..runtime.package_ops import refresh_materials_for_package_root

    translated = sum(m.get(PROP_MATERIAL_SOURCE) == MATERIAL_BUILT_TRANSLATED for m in put_on)
    root[PROP_TRANSLATION_REPORT] = json.dumps(  # the refresh adds what it builds
        {"translated": translated, "fallbacks": [], "missing_data": {}, "missing_data_examples": {}}, sort_keys=True)
    set_steps_finished(root, OUTFIT_PASSES, False)
    refresh_materials_for_package_root(context, root, target_objects=objects, only_unloaded=True)
