"""The finished materials of clothes, armour and gear, from the item files of the exporter (WOR-3920).

A `character build` result with `outfit.finished` names, for each worn or carried item, a small `.blend`
with its finished materials and the material of each slot ("Finished materials of an outfit" in
`docs/decomposed-export-contract.md`). The exporter plans them for the whole outfit, so the result is that
of a fresh export in that outfit.

- `plan(root, export_root, previous, outfit)` before the first change: the parts whose materials change. It
  reads each file, and raises `ItemFileError` when the exporter did not finish the outfit, when a file is missing,
  damaged or of another package, or when a part that stays in the scene must take other materials and does not
  have the slots that they are for (the user added one).
- `apply(context, root, plan, added)` when the objects are in place (`added`: the meshes that are new).

Only a part whose `finished` block changed gets new slots: a part that stays has the same materials, and
what the user set on them stays, also a slot that the user added. A loaded material gets the wear of the
character (`package_settings.package_wear`): the exporter writes it with none. The names of one outfit are
one set, so two parts that name the same material share it. The old materials go before the load, so the
loaded ones keep their names. The materials are local: a saved file does not need the item files.

A relief decal over another item has a slot of its own, on a changed copy of the mesh. The exporter writes that
mesh in the item file, for this outfit, and the add-on looks for no host (`relief_meshes.py`, WOR-4064). Such a mesh
that the user edited stays, with the decals of the outfit before. The skin medium runs on each change.

`starbreaker_translation_report` counts the materials of the whole character after each change (WOR-2576).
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
    PROP_PALETTE_ID,
    PROP_SCENE_PATH,
    PROP_SUBMATERIAL_JSON,
    PROP_TEMPLATE_KEY,
    PROP_TRANSLATION_REPORT,
)
from ..runtime.container_scope import own_objects
from ..runtime.material_handoff import PACKAGE_PASSES, POM_FOREIGN_HOSTS, RAISED_SHEETS, is_finished_material
from ..runtime.old_export import is_old_export, old_export_message
from ..runtime.package_settings import package_wear, set_wear
from . import armour, gear_scene, relief_meshes

FINISHED_SCHEMA = 1
#: The properties that a material of the exporter and its copies have in common.
_SOURCE_KEY = (PROP_MATERIAL_SIDECAR, PROP_SUBMATERIAL_JSON, PROP_PALETTE_ID)
_BUILT_MISSING_DATA = "missing_data"
_NO_GRAPH = "the package has no graph for this material"  # `NO_GRAPH_REASON` of the exporter
#: The passes that the exporter does for the whole outfit, with the text for the user.
_OUTFIT_PASSES = {POM_FOREIGN_HOSTS: "the decals over another item", RAISED_SHEETS: "the raised sheets"}


class ItemFileError(RuntimeError):
    """The finished materials of the outfit cannot be used (a plain message)."""


@dataclass(frozen=True)
class Plan:
    export_root: Path
    parts: dict[str, dict[str, Any]]  # each part of the new outfit, by object name: its `finished` block
    changed: frozenset[str]  # the parts that need other materials
    outfit_changed: bool


def _parts(outfit: dict[str, Any] | None) -> dict[str, dict[str, Any]]:
    """The `finished` block of each garment, rigid item and loadout part, by object name."""
    items = [*((outfit or {}).get("pieces") or []), *gear_scene.rigid_objects(outfit).values()]
    return {str(item["object"]): item["finished"] for item in items if item.get("finished")}


def plan(root: Any, export_root: Path, previous: dict[str, Any], outfit: dict[str, Any]) -> Plan:
    old, new = _parts(previous), _parts(outfit)
    changed = frozenset(name for name, block in new.items() if old.get(name) != block)
    if previous != outfit:
        if is_old_export(root):
            raise ItemFileError(old_export_message(root))
        _check_finished(outfit.get("finished") or {}, new, changed)
    package = PurePosixPath(str(root.get(PROP_SCENE_PATH) or "")).parent
    materials = _needed(new, changed)
    meshes = _needed_meshes(new[name] for name in changed)
    for file in sorted(materials.keys() | meshes.keys()):
        if PurePosixPath(file).parent != package:
            raise ItemFileError(f"The materials {file} are of another character. Nothing was changed.")
        for kind, needed, found in zip(("material", "mesh"), (materials, meshes), _names_in(export_root / file)):
            missing = needed.get(file, set()) - found
            if missing:
                raise ItemFileError(f"The item file {file} has no {kind} {min(missing)}. Nothing was changed.")
    _check_slots(root, outfit, new, changed)
    return Plan(export_root, new, changed, previous != outfit)


def _check_finished(finished: dict[str, Any], parts: dict[str, dict[str, Any]], changed: frozenset[str]) -> None:
    """The exporter left nothing to do on the parts that get other materials."""
    if finished.get("schema") != FINISHED_SCHEMA:
        raise ItemFileError("The StarBreaker program did not write the materials of this outfit for this add-on. "
                            "Nothing was changed. Export the character again with the newest program.")
    passes = finished.get("passes") or {}
    unfinished = [_OUTFIT_PASSES[step.name] for step in PACKAGE_PASSES
                  if step.name in _OUTFIT_PASSES and passes.get(step.name) != step.version]
    unfinished += sorted(name for name in changed if parts[name]["left"]
                         or any(m is None for row in parts[name]["material_slots"].values() for m in row))
    if unfinished:
        raise ItemFileError(f"The exporter did not finish the materials of this outfit ({', '.join(unfinished[:5])}). "
                            "Nothing was changed. This is a fault of the exporter: please report it.")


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
        rows = [*parts[name]["material_slots"].values()]
        rows += [relief["added_slots"] for relief in parts[name]["relief_meshes"].values()]
        found = {m for row in rows for m in row if m is not None}
        if found:
            needed.setdefault(str(parts[name]["materials_file"]), set()).update(found)
    return needed


def _needed_meshes(blocks: Iterable[dict[str, Any]]) -> dict[str, set[str]]:
    needed: dict[str, set[str]] = {}
    for block in blocks:
        for relief in block["relief_meshes"].values():
            needed.setdefault(str(block["materials_file"]), set()).add(relief["mesh"])
    return needed


def _names_in(path: Path) -> tuple[set[str], set[str]]:
    """The names of the materials and of the meshes in an item file."""
    try:
        with bpy.data.libraries.load(str(path), link=False) as (source, _target):
            return set(source.materials), set(source.meshes)
    except OSError as exc:
        raise ItemFileError(f"The item file {path} cannot be read ({exc}). Nothing was changed.") from exc


def source_object_name(obj: Any) -> str | None:
    """The name of `obj` in its mesh asset, when the exporter or `armour_scene` stored it."""
    text = obj.get(PROP_INSTANCE_JSON)
    return json.loads(text).get("source_object_name") if text else None


def _entry(obj: Any, entries: dict[str, Any]) -> Any:
    """What `entries` has for `obj`, by the name of the object in its mesh asset."""
    # The last one: an object that an older add-on put in the scene has no stored name.
    names = (source_object_name(obj), obj.name, gear_scene.base_name(obj.name))
    return next((entries[name] for name in names if name in entries), None)


def _find_row(obj: Any, block: dict[str, Any]) -> list[str] | None:
    """The material name of each slot of `obj`, or `None` when it has other slots. A slot after them is one
    that the pass for decals over another object added."""
    row = _entry(obj, block["material_slots"])
    added = set(obj.data.get(PROP_DECAL_FOREIGN_HOST_SLOTS, ()))
    if row is None or set(range(len(obj.material_slots))) - added != set(range(len(row))):
        return None
    return row


def _row(obj: Any, block: dict[str, Any]) -> list[str]:
    row = _find_row(obj, block)
    if row is None or None in row:
        raise ItemFileError(f"The object {obj.name} does not have the slots that StarBreaker names: "
                            "undo, and export the character again.")
    return row


def _meshes(root: Any) -> dict[str, list[Any]]:
    return {name: [o for top in tops for o in _meshes_of(top, name)] for name, tops in gear_scene.entity_tops(root).items()}


def _meshes_of(top: Any, name: str) -> list[Any]:
    """The meshes below `top` that carry the stamp of its package object (not an object that the user put there)."""
    return [o for o in gear_scene.objects_of(top) if o.type == "MESH" and o.get(PROP_ENTITY_NAME) == name]


def apply(context: Any, root: Any, plan: Plan, added: list[Any]) -> None:
    """Put the finished materials of `plan` on, and run the passes that follow them."""
    if not plan.outfit_changed and not added:
        return
    from ..runtime.importer.shared_groups import load_meshes, load_shared
    from ..runtime.validators import _purge_orphaned_managed_materials

    meshes, new = _meshes(root), set(added)
    changed = [n for n in plan.parts if n in plan.changed or new.intersection(meshes.get(n, ()))]
    reliefs, swap = _reliefs(root, plan, meshes, changed)
    touched = dict.fromkeys([*added, *_put_back_meshes(swap)])
    rows = {obj: _row(obj, plan.parts[n]) for n in changed for obj in meshes.get(n, ())}
    known: dict[str, Any] = {}
    for name in plan.parts.keys() - set(changed):
        for obj in meshes.get(name, ()):
            # Only read, to share its materials: one with other slots has nothing to share.
            row = _find_row(obj, plan.parts[name]) or []
            if row and obj in reliefs:
                row = [*row, *reliefs[obj]["added_slots"]]
            for slot, material in zip(obj.material_slots, row):
                if material is not None and is_finished_material(slot.material):
                    known[material] = slot.material
    for obj, row in rows.items():
        for slot in obj.material_slots[:len(row)]:
            slot.link, slot.material = "OBJECT", None
    _purge_orphaned_managed_materials()  # their names are free for the load
    needed = {file: sorted(names - known.keys()) for file, names in sorted(_needed(plan.parts, changed).items())}
    loaded = load_shared({str(plan.export_root / file): names for file, names in needed.items() if names})
    set_wear(loaded.values(), package_wear(root))
    known.update(loaded)
    files = _needed_meshes(plan.parts[name] for name in changed)
    new_meshes = load_meshes({str(plan.export_root / file): sorted(names) for file, names in files.items()})
    for name in changed:
        for obj in meshes.get(name, ()):
            if obj in reliefs:
                path = str(plan.export_root / plan.parts[name]["materials_file"])
                _put_on_relief(obj, new_meshes[path, reliefs[obj]["mesh"]], reliefs[obj], known)
    bpy.data.batch_remove([mesh for mesh in new_meshes.values() if mesh.users == 0])
    for obj, row in rows.items():
        for slot, name in zip(obj.material_slots, row):
            slot.material = known[name]
    close(context, root, list({**touched, **dict.fromkeys(rows)}))


def _reliefs(root: Any, plan: Plan, meshes: dict[str, list[Any]],
             changed: list[str]) -> tuple[dict[Any, dict[str, Any]], list[Any]]:
    """The entry of each object with a relief mesh in the item files, without the ones that the user edited, and
    the objects that take another mesh."""
    found = {obj: _entry(obj, plan.parts[name]["relief_meshes"]) for name in plan.parts for obj in meshes.get(name, ())}
    reliefs = {obj: relief for obj, relief in found.items() if relief is not None}
    stays = {obj for name in plan.parts.keys() - set(changed) for obj in meshes.get(name, ())}
    objects = [obj for obj in own_objects(root) if obj.type == "MESH"]
    swap, edited = relief_meshes.plan_swap(objects, reliefs, stays)
    return {obj: relief for obj, relief in reliefs.items() if obj not in edited}, swap


def _put_on_relief(obj: Any, mesh: Any, relief: dict[str, Any], materials: dict[str, Any]) -> None:
    new = mesh if mesh.users == 0 else mesh.copy()  # each object has its own: the user can edit it
    if not relief_meshes.put_on(obj, new, relief, materials):
        raise ItemFileError(f"The mesh {relief['mesh']} of the item file does not have the slots that StarBreaker names: "
                            "undo, and export the character again.")


def _put_back_meshes(objects: list[Any]) -> list[Any]:
    """Each mesh that the pass for decals over another object changed is again as before it; those objects."""
    from ..runtime.paint_changes import Changes
    from ..runtime.source_mesh import has_source, put_back_sources

    changed = [obj for obj in objects if has_source(obj)]
    replaced = put_back_sources(Changes(), changed)
    bpy.data.batch_remove([mesh for mesh in replaced if mesh.users == 0])
    return changed


def close(context: Any, root: Any, objects: list[Any]) -> None:
    """The report and the passes after a change of `objects`."""
    from ..runtime.package_passes import after_a_change_of_parts

    used = {slot.material for obj in own_objects(root) for slot in obj.material_slots if slot.material is not None}
    root[PROP_TRANSLATION_REPORT] = json.dumps(translation_report(used), sort_keys=True)
    after_a_change_of_parts(context, root, objects)


def translation_report(materials: Iterable[Any]) -> dict[str, Any]:
    """The counts of `materials`, as the exporter makes them (`SceneMaterials::counts_of`). A material and its copies
    (a decal on its host, a raised sheet) have one source record, and count once. A material of the user does not count."""
    sources: dict[tuple[Any, ...], Any] = {}
    for material in sorted(materials, key=lambda m: m.name):
        if material.get(PROP_MATERIAL_SOURCE) is not None:
            sources.setdefault(tuple(material.get(name) for name in _SOURCE_KEY), material)
    translated, fallbacks, missing, examples = 0, [], {}, {}
    for material in sources.values():
        record, built_as = json.loads(material[PROP_SUBMATERIAL_JSON]), material[PROP_MATERIAL_SOURCE]
        name = record.get("submaterial_name") or ""
        lost = record.get("missing_data")
        # A surface that the game does not draw keeps the cause in its record, but is not missing data.
        if built_as == _BUILT_MISSING_DATA or (built_as == MATERIAL_BUILT_TRANSLATED and lost):
            # With no cause in its record, the exporter refused it.
            lost = lost or {"cause": "refused", "reason": _NO_GRAPH}
            missing[lost["cause"]] = missing.get(lost["cause"], 0) + 1
            if lost.get("reason"):
                examples.setdefault(lost["cause"], f"{name}: {lost['reason']}")
        elif built_as == MATERIAL_BUILT_TRANSLATED:
            translated += 1
        elif material.get(PROP_TEMPLATE_KEY) != "nodraw" and (record.get("activation_state") or {}).get("state", "active") == "active":
            fallbacks.append({"material": material.name, "submaterial": name, "family": record.get("shader_family") or "",
                              "source": built_as, "reason": _NO_GRAPH})
    return {"translated": translated, "fallbacks": fallbacks, "missing_data": missing, "missing_data_examples": examples}
