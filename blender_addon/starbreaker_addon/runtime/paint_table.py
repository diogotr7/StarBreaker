"""Change the paint of a package from the table that the exporter wrote in the file (WOR-3618).

The exporter writes the finished materials of every paint and, for each paint, which material goes
in which slot. A swap sets the slots and shows or hides helper objects. It builds nothing, and it
needs no package file on disk, except for the slots that the exporter could not finish (number -2):
``paint_build.py`` builds those, in this paint, as the load does. A finished decal that takes the colour of its host has that number
too: the add-on makes its copy (``_bind_split_pom_decal_slots``). The closing passes of the load can
also change slots: a slot shows a copy of its table material (a raised sheet), or the mesh gets slots
after the ones of the exporter (``PROP_DECAL_FOREIGN_HOST_SLOTS``: clones of the surface under a decal,
WOR-2528). A row has no number for such an added slot. When a slot is changed or added, the swap runs
those passes again, in the new paint and on the mesh from before them (``source_mesh.py``). What the
file holds:

- On the package root ``starbreaker_paints``, a JSON text::

      {"schema": 1, "paints": [{"id", "name", "authored", "counts"}], "objects": <count>, "slots": <count>}

  The place in ``paints`` is the paint number. ``counts`` (optional) has the finished materials of the
  paint as the translation report counts them: ``{"translated": <count>, "missing_data": {<cause>: <count>}}``. ``objects`` counts the objects with a slot row or a
  hidden list, ``slots`` the numbers in the slot rows of one paint.
- On the root ``starbreaker_paint_registry``: number as text -> pointer to a material. The pointers
  are users, so Blender keeps the materials of hidden paints on save, clean-up and append.
- On the root ``starbreaker_active_paint``: the id of the paint that the slots show now.
- On an object that a paint changes ``starbreaker_paint_slots_<paint number>``, one for each paint:
  the registry number of each slot, -1 for an empty slot, -2 for a slot that the add-on builds.
- On an object that a paint hides ``starbreaker_paint_hidden``: 0 or 1 for each paint.

The paint hides an object with ``hide_viewport`` and ``hide_render``. What the user had set there is
kept in ``starbreaker_paint_user_hidden`` ([viewport, render]) until a paint shows the object again.
With no such record the user hid nothing, which is also what the exporter means. The eye icon
(``hide_set``) belongs to the user: a swap never touches it.

Two modifiers of an object follow its materials, so a swap sets them again: the one that takes out
the NoDraw faces and the one that moves the glass panes apart (WOR-3495, WOR-3667). So does the
emission sampling of the glows (``emission_gate.sync_emission_sampling``).

Any part of a table makes the package a table package: a broken one is an error, never a reason to
go back to the material builder.
"""

from __future__ import annotations

import json
from typing import Any, Iterable, Iterator, NamedTuple

import bpy

from .constants import (
    PROP_ACTIVE_PAINT,
    PROP_CHOICE_REGISTRY,
    PROP_DECAL_FOREIGN_HOST_SLOTS,
    PROP_PACKAGE_ROOT,
    PROP_PAINT_HIDDEN,
    PROP_PAINT_REGISTRY,
    PROP_PAINT_SLOTS_PREFIX,
    PROP_PAINT_USER_HIDDEN,
    PROP_PAINTS,
    PROP_PALETTE_ID,
    PROP_TRANSLATION_REPORT,
)
from .lighting_mode import sync_game_match_flag
from .material_handoff import is_finished_material, with_paint_counts
from .source_mesh import has_source, put_back_sources

PAINT_TABLE_SCHEMA = 1
EMPTY_SLOT = -1
ADD_ON_BUILDS = -2


class PaintTableError(RuntimeError):
    """The table in the file cannot be used. Nothing was changed."""

    def __init__(self, problem: str) -> None:
        super().__init__(f"The paint table of this package is damaged: {problem}. "
                         "Nothing was changed. Export the package again")


class Paint(NamedTuple):
    id: str
    name: str
    authored: bool
    counts: dict[str, Any] | None = None


class _Part(NamedTuple):
    obj: Any
    slots: list[list[int]] | None  # [paint number][slot]
    hidden: list[int] | None  # [paint number]


class _Table(NamedTuple):
    paints: list[Paint]
    active: int
    registry: dict[int, Any]
    parts: list[_Part]


def has_paint_table(package_root: Any) -> bool:
    return any(package_root.get(name) is not None for name in (PROP_PAINTS, PROP_PAINT_REGISTRY, PROP_ACTIVE_PAINT))


def paint_list(package_root: Any) -> list[Paint]:
    """The paints in the order of their numbers."""
    return _header(package_root)[0]


def active_paint_id(package_root: Any) -> str:
    value = package_root.get(PROP_ACTIVE_PAINT)
    return value if isinstance(value, str) else ""


def table_materials(objects: Iterable[Any]) -> frozenset[int]:
    """The addresses of the finished materials in the registries (the paints, the hair, beard and brow
    options of a character) of each package root in ``objects``.
    No refresh builds, changes or removes one of these, whatever its slot or its version."""
    return frozenset(m.as_pointer() for m in _finished_materials(objects))


def _finished_materials(objects: Iterable[Any]) -> Iterator[Any]:
    for obj in objects:
        for registry in (obj.get(PROP_PAINT_REGISTRY), obj.get(PROP_CHOICE_REGISTRY)):
            if hasattr(registry, "values"):
                yield from (m for m in registry.values() if _is_finished(m))


def table_uses_group(group: Any) -> bool:
    """True when a table material in the file uses the node group, also inside another group."""
    seen = set()
    trees = [material.node_tree for material in _finished_materials(bpy.data.objects)]
    while trees:
        for node in trees.pop().nodes:
            tree = getattr(node, "node_tree", None)
            if tree is None or tree in seen:
                continue
            if tree == group:
                return True
            seen.add(tree)
            trees.append(tree)
    return False


def is_table_material(importer: Any, material: Any) -> bool:
    known = getattr(importer, "table_materials", None)
    return bool(known) and material is not None and material.as_pointer() in known


def apply_paint_from_table(context: Any, package_root: Any, paint_id: str) -> int:
    """Show the paint ``paint_id``; the number of slots that got another material.

    The whole table is checked before the first change (:class:`PaintTableError`). When a change
    fails, everything is put back and the error goes on.
    """
    table = _read(package_root)
    target = next((number for number, paint in enumerate(table.paints) if paint.id == paint_id), None)
    if target is None:
        raise RuntimeError(f"This package has no paint {paint_id!r}")
    objects = _own_objects(package_root)
    to_build = [part.obj for part in table.parts if part.slots is not None and ADD_ON_BUILDS in part.slots[target]]
    builder = None
    if to_build or any(map(has_source, objects)) or any(_changed_by_the_load(part, table) for part in table.parts):
        from .paint_build import PaintBuilder

        builder = PaintBuilder(context, package_root)  # before the first change: it needs the package files
    in_table = {material.as_pointer() for material in table.registry.values()}
    changes = _Changes()
    changed: list[Any] = []
    replaced: list[Any] = []
    slots = 0
    try:
        if builder is not None:
            replaced = put_back_sources(changes, objects)
        for part in table.parts:
            if part.slots is not None:
                before = slots
                for index, number in enumerate(part.slots[target]):
                    material = part.obj.material_slots[index].material
                    if number != ADD_ON_BUILDS:
                        slots += changes.set_slot(part.obj, index, table.registry.get(number))
                    elif material is not None and (material.as_pointer() in in_table or is_finished_material(material)):
                        changes.set_slot(part.obj, index, None)  # else the builder keeps it, in the old paint
                    else:
                        changes.remember_slot(part.obj, index)
                if slots != before:
                    changed.append(part.obj)
            if part.hidden is not None:
                _set_hidden(changes, part.obj, part.hidden[table.active], part.hidden[target])
        if package_root.get(PROP_PALETTE_ID) == table.paints[table.active].id:
            changes.set_property(package_root, PROP_PALETTE_ID, paint_id)
        if builder is not None:
            slots += builder.build(changes, table.paints[target], [p.obj for p in table.parts if p.slots is not None], to_build)
        _sync_face_modifiers(changed)
        _count_paint(changes, package_root, table.paints[table.active].counts, table.paints[target].counts)
        changes.set_property(package_root, PROP_ACTIVE_PAINT, paint_id)
    except BaseException:
        changes.put_back()
        _sync_face_modifiers([*changed, *to_build])
        raise
    if builder is not None:
        builder.finish()
    else:
        sync_game_match_flag(context)  # a glow is a mesh light by the faces that show it: a hidden paint had none
    for mesh in replaced:
        if mesh.users == 0:
            bpy.data.meshes.remove(mesh)
    context.view_layer.update()
    return slots


def _count_paint(changes: _Changes, package_root: Any, old: dict[str, Any] | None, new: dict[str, Any] | None) -> None:
    report = package_root.get(PROP_TRANSLATION_REPORT)
    if report and old and new:
        report = with_paint_counts(json.loads(report), old, new)
        changes.set_property(package_root, PROP_TRANSLATION_REPORT, json.dumps(report, sort_keys=True))


def _changed_by_the_load(part: _Part, table: _Table) -> bool:
    """True when ``part`` has a slot that the exporter did not write, or one that does not show the
    material of the table for the paint of now."""
    if part.slots is None:
        return False
    row, shown = part.slots[table.active], part.obj.material_slots
    return len(shown) > len(row) or any(
        number != ADD_ON_BUILDS and slot.material != table.registry.get(number) for slot, number in zip(shown, row))


def _sync_face_modifiers(objects: Iterable[Any]) -> None:
    """The faces that leave the mesh and the ones that move, for the materials in the slots now."""
    from .importer.glass_panes import separate_glass_panes
    from .importer.nodraw_faces import hide_nodraw_faces

    for obj in objects:
        if obj.type == "MESH":
            hide_nodraw_faces(obj)
            separate_glass_panes(obj)


class _Changes:
    """Sets values and remembers the old ones."""

    def __init__(self) -> None:
        self._undo: list[Any] = []

    def on_undo(self, undo: Any) -> None:
        self._undo.append(undo)

    def set_attribute(self, owner: Any, name: str, value: Any) -> bool:
        old = getattr(owner, name)
        if old == value:
            return False
        self._undo.append(lambda: setattr(owner, name, old))
        setattr(owner, name, value)
        return True

    def set_slot(self, obj: Any, index: int, material: Any) -> bool:
        if obj.material_slots[index].material == material:
            return False
        self.remember_slot(obj, index)
        obj.material_slots[index].material = material
        return True

    def remember_slot(self, obj: Any, index: int) -> None:
        """Something else sets the slot. By index: a new slot moves the others in memory."""
        old = obj.material_slots[index].material
        self._undo.append(lambda: setattr(obj.material_slots[index], "material", old))

    def set_property(self, owner: Any, name: str, value: Any) -> None:
        """``None`` removes the property."""
        if self._value(owner, name) == value:
            return
        self.remember_property(owner, name)
        self._write(owner, name, value)

    def remember_property(self, owner: Any, name: str) -> None:
        """Something else sets the property."""
        old = self._value(owner, name)
        self._undo.append(lambda: self._write(owner, name, old))

    @staticmethod
    def _value(owner: Any, name: str) -> Any:
        value = owner.get(name)
        return list(value) if hasattr(value, "__len__") and not isinstance(value, str) else value

    @staticmethod
    def _write(owner: Any, name: str, value: Any) -> None:
        if value is None:
            owner.pop(name, None)
        else:
            owner[name] = value

    def put_back(self) -> None:
        for undo in reversed(self._undo):
            undo()


def _set_hidden(changes: _Changes, obj: Any, was_hidden: int, hide: int) -> None:
    record = obj.get(PROP_PAINT_USER_HIDDEN)
    if record is not None:
        user = [bool(value) for value in record]
    elif was_hidden:
        user = [False, False]
    else:
        user = [obj.hide_viewport, obj.hide_render]
    changes.set_property(obj, PROP_PAINT_USER_HIDDEN, [int(value) for value in user] if hide and any(user) else None)
    viewport, render = (True, True) if hide else user
    changes.set_attribute(obj, "hide_viewport", viewport)
    changes.set_attribute(obj, "hide_render", render)


# -- reading and checking ------------------------------------------------------------


def _is_finished(material: Any) -> bool:
    if not isinstance(material, bpy.types.Material):
        return False
    tree = material.node_tree
    return tree is not None and len(tree.nodes) > 0


def _header(package_root: Any) -> tuple[list[Paint], int, int]:
    try:
        raw = json.loads(package_root.get(PROP_PAINTS))
        schema = raw["schema"]
    except (TypeError, ValueError, KeyError):
        raise PaintTableError("its paint list cannot be read") from None
    if schema != PAINT_TABLE_SCHEMA:
        raise PaintTableError(f"this add-on cannot read version {schema!r} of it")
    try:
        paints = [Paint(entry["id"], entry["name"], entry["authored"], entry.get("counts")) for entry in raw["paints"]]
        counts = raw["objects"], raw["slots"]
    except (TypeError, KeyError):
        raise PaintTableError("its paint list is not complete") from None
    ids = [paint.id for paint in paints]
    if not ids or not all(isinstance(paint_id, str) and paint_id for paint_id in ids) or len(set(ids)) != len(ids):
        raise PaintTableError("its paint list has no paint, or a paint without its own id")
    if not all(type(count) is int for count in counts):
        raise PaintTableError("its number of objects or slots is missing")
    return paints, *counts


def _registry(package_root: Any) -> dict[int, Any]:
    group = package_root.get(PROP_PAINT_REGISTRY)
    if not hasattr(group, "items"):
        raise PaintTableError("its list of materials is missing")
    registry = {}
    for key, material in group.items():
        if not key.isdecimal():
            raise PaintTableError(f"material number {key!r} is not a number")
        if not _is_finished(material):
            raise PaintTableError(f"material number {key} is missing or not finished")
        registry[int(key)] = material
    return registry


def _own_objects(package_root: Any) -> list[Any]:
    """The objects of this package, without the ones of another package parented under it."""
    objects = [package_root, *package_root.children_recursive]
    other = {child for obj in objects[1:] if obj.get(PROP_PACKAGE_ROOT) for child in (obj, *obj.children_recursive)}
    return [obj for obj in objects if obj not in other] if other else objects


def _numbers(obj: Any, name: str) -> list[int]:
    value = obj.get(name)
    if value is None:
        raise PaintTableError(f"{obj.name!r} has no {name}")
    if isinstance(value, str) or not hasattr(value, "__len__"):  # an IDPropertyArray has no __iter__
        raise PaintTableError(f"{name} of {obj.name!r} is not a list")
    numbers = list(value)
    if not all(type(number) is int for number in numbers):
        raise PaintTableError(f"{name} of {obj.name!r} is not a list of whole numbers")
    return numbers


def _part(obj: Any, paint_count: int, registry: dict[int, Any]) -> _Part | None:
    names = {key for key in obj.keys() if key.startswith(PROP_PAINT_SLOTS_PREFIX)}
    has_hidden = PROP_PAINT_HIDDEN in obj.keys()
    if not names and not has_hidden:
        return None
    if obj.library is not None:
        raise PaintTableError(f"{obj.name!r} is linked from another file, so its slots cannot change")
    slots = hidden = None
    if names:
        wanted = [f"{PROP_PAINT_SLOTS_PREFIX}{number}" for number in range(paint_count)]
        if names - set(wanted):
            raise PaintTableError(f"{obj.name!r} has a row for a paint that is not in the list")
        slots = [_numbers(obj, name) for name in wanted]
        added = set(obj.data.get(PROP_DECAL_FOREIGN_HOST_SLOTS, ())) if obj.type == "MESH" else set()
        for row in slots:
            if set(range(len(obj.material_slots))) - added != set(range(len(row))):
                raise PaintTableError(f"{obj.name!r} has {len(obj.material_slots)} slots, but a row of {len(row)}")
            for number in row:
                if number not in (EMPTY_SLOT, ADD_ON_BUILDS) and number not in registry:
                    raise PaintTableError(f"{obj.name!r} needs material number {number}, which is missing")
        if any(slot.link != "OBJECT" for slot in obj.material_slots[:len(slots[0])]):
            raise PaintTableError(f"a slot of {obj.name!r} belongs to the shared mesh, not to the object")
    if has_hidden:
        hidden = _numbers(obj, PROP_PAINT_HIDDEN)
        if len(hidden) != paint_count or set(hidden) - {0, 1}:
            raise PaintTableError(f"{PROP_PAINT_HIDDEN} of {obj.name!r} does not have a 0 or 1 for each paint")
    return _Part(obj, slots, hidden)


def _read(package_root: Any) -> _Table:
    paints, object_count, slot_count = _header(package_root)
    active = next((n for n, paint in enumerate(paints) if paint.id == active_paint_id(package_root)), None)
    if active is None:
        raise PaintTableError("the active paint is not in its paint list")
    registry = _registry(package_root)
    parts = [part for obj in _own_objects(package_root) if (part := _part(obj, len(paints), registry))]
    slots = sum(len(part.slots[0]) for part in parts if part.slots is not None)
    # More is fine: the user can duplicate a part, and the copy has complete rows of its own.
    if len(parts) < object_count or slots < slot_count:
        raise PaintTableError(f"it is for {object_count} objects with {slot_count} slots, but only "
                              f"{len(parts)} objects with {slots} slots are here (was a part deleted?)")
    return _Table(paints, active, registry, parts)
