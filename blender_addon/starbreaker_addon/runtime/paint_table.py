"""Change the paint of a package from the table that the exporter wrote in the file (WOR-3618).

The exporter writes the finished materials of every paint and, for each paint, which material goes
in which slot. A swap sets the slots and shows or hides helper objects. It builds nothing, and it
needs no package file on disk, except for the slots that the exporter could not finish (number -2):
``paint_build.py`` builds those, in this paint, as the load does. When a slot does not show its table
material (a closing pass of the load raised the sheet), the swap also runs those passes again.

**Relief decals over another object** (WOR-2528). Their pass cuts the mesh of the decal and gives it more
slots, and the result depends on the paint. With ``hosts`` in the header the exporter did that for every
paint (WOR-3848): an object has one mesh for each different result, and its rows have a number for the added
slots too, which belong to the mesh. A swap sets the mesh first, then the slots, and the pass does not run.
Two cases go the slow way, in which the pass runs on the mesh from before it (``source_mesh.py``): a table
without ``hosts``, and a package in which the user edited such a mesh, because the edit stays and its faces
need the hosts of the new paint.

What the file holds:

- On the package root ``starbreaker_paints``, a JSON text::

      {"schema": 2, "paints": [{"id", "name", "authored", "palette", "counts"}], "looks": [[<sidecar>, <palette>]],
       "hosts": <bool>, "objects": <count>, "slots": <count>}

  The place in ``paints`` is the paint number. ``counts`` (optional) has the finished materials of the
  paint as the translation report counts them: ``{"translated": <count>, "missing_data": {<cause>: <count>}}``. ``palette`` (optional) is the palette of the
  package root in that paint, null for none. ``objects`` counts the objects with a slot row or a
  hidden list, ``slots`` the numbers in the slot rows of paint 0.
- On the root ``starbreaker_paint_registry``: number as text -> pointer to a material. The pointers
  are users, so Blender keeps the materials of hidden paints on save, clean-up and append.
- On the root ``starbreaker_active_paint``: the id of the paint that the slots show now.
- On an object that a paint changes ``starbreaker_paint_slots_<paint number>``, one for each paint:
  the registry number of each slot, -1 for an empty slot, -2 for a slot that the add-on builds, -3 for a slot
  with no material record in any paint: it stays as it is. The rows of an object with more than one mesh can
  have different lengths.
- On such an object ``starbreaker_paint_looks`` (optional): for each paint the place in ``looks`` of its
  material sidecar and palette, for a later build of the object.
- On an object whose mesh the pass over other objects changed in some paint: ``starbreaker_paint_mesh_<k>``, a
  pointer to each of its meshes, and ``starbreaker_paint_meshes``, the ``k`` for each paint.
- On an object that a paint hides ``starbreaker_paint_hidden``: 0 or 1 for each paint.

The paint hides an object with ``hide_viewport`` and ``hide_render``. What the user had set there is
kept in ``starbreaker_paint_user_hidden`` ([viewport, render]) until a paint shows the object again.
With no such record the user hid nothing, which is also what the exporter means. The eye icon
(``hide_set``) belongs to the user: a swap never touches it.

Two modifiers of an object follow its materials, so a swap sets them again: the one that takes out
the NoDraw faces and the one that moves the glass panes apart (WOR-3495, WOR-3667). So does the
emission sampling of the glows (``emission_gate.sync_emission_sampling``). The glow and the wear of the
sliders stay as they are (``package_settings.py``).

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
    PROP_MATERIAL_SIDECAR,
    PROP_PACKAGE_ROOT,
    PROP_PAINT_HIDDEN,
    PROP_PAINT_LOOKS,
    PROP_PAINT_MESH_PREFIX,
    PROP_PAINT_MESHES,
    PROP_PAINT_REGISTRY,
    PROP_PAINT_SLOTS_PREFIX,
    PROP_PAINT_USER_HIDDEN,
    PROP_PAINTS,
    PROP_PALETTE_ID,
    PROP_SOURCE_MESH,
    PROP_TRANSLATION_REPORT,
    PROP_UI_PILOT_VIEW_HIDDEN,
)
from .lighting_mode import sync_game_match_flag
from .material_handoff import is_finished_material, with_paint_counts
from .source_mesh import has_source, is_edited, put_back_sources

PAINT_TABLE_SCHEMA = 2
EMPTY_SLOT = -1
ADD_ON_BUILDS = -2
NO_RECORD = -3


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
    palette: str | None = None
    names_palette: bool = False


class _Header(NamedTuple):
    paints: list[Paint]
    looks: list[tuple[str | None, str | None]]  # (material sidecar, palette)
    has_hosts: bool
    objects: int
    slots: int


class _Part(NamedTuple):
    obj: Any
    slots: list[list[int]] | None  # [paint number][slot]
    own_slots: int  # the slots before the ones that belong to the mesh
    meshes: list[Any] | None  # [paint number]
    looks: list[int] | None  # [paint number]
    hidden: list[int] | None  # [paint number]


class _Table(NamedTuple):
    header: _Header
    active: int
    registry: dict[int, Any]
    parts: list[_Part]

    @property
    def paints(self) -> list[Paint]:
        return self.header.paints


def has_paint_table(package_root: Any) -> bool:
    return package_root is not None and any(package_root.get(name) is not None for name in (PROP_PAINTS, PROP_PAINT_REGISTRY, PROP_ACTIVE_PAINT))


def paint_list(package_root: Any) -> list[Paint]:
    """The paints in the order of their numbers."""
    return _header(package_root).paints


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
    from .package_ops import forget_shared_glow_targets
    from .package_settings import sync_glow, take_off_glow

    table = _read(package_root)
    target = next((number for number, paint in enumerate(table.paints) if paint.id == paint_id), None)
    if target is None:
        raise RuntimeError(f"This package has no paint {paint_id!r}")
    objects = own_objects(package_root)
    has_meshes = _shows_the_meshes_of_the_table(table, objects)
    to_build = [part.obj for part in table.parts if part.slots is not None and ADD_ON_BUILDS in part.slots[target]]
    builder = None
    in_table = {material.as_pointer() for material in table.registry.values()}
    changes = _Changes(meshes_of_others(objects))
    changed: list[Any] = []
    replaced: list[Any] = []
    slots = 0
    try:
        take_off_glow(package_root, changes.set_slot)
        for part in table.parts:
            _show_pilot_view_screen(changes, part.obj)
        if to_build or not has_meshes or any(_changed_by_the_load(part, table, has_meshes) for part in table.parts):
            from .paint_build import PaintBuilder

            builder = PaintBuilder(context, package_root)  # before the paint changes: it needs the package files
        if not has_meshes:
            replaced = put_back_sources(changes, objects)
        for part in table.parts:
            if part.slots is not None:
                before = slots
                row = part.slots[target]
                is_new_mesh = False
                if not has_meshes:
                    row = row[:part.own_slots]  # the pass adds the others
                elif part.meshes is not None:
                    old = part.obj.data
                    is_new_mesh = changes.set_attribute(part.obj, "data", part.meshes[target])  # it brings its slots
                    if is_new_mesh and old.library is None and old not in replaced:
                        replaced.append(old)
                for index, number in enumerate(row):
                    material = part.obj.material_slots[index].material
                    if number == NO_RECORD:
                        continue
                    if number != ADD_ON_BUILDS:
                        slots += changes.set_slot(part.obj, index, table.registry.get(number))
                    elif material is not None and (material.as_pointer() in in_table or is_finished_material(material)):
                        changes.set_slot(part.obj, index, None)  # else the builder keeps it, in the old paint
                    else:
                        changes.remember_slot(part.obj, index)
                if slots != before or is_new_mesh:
                    changed.append(part.obj)
            if part.hidden is not None:
                _set_hidden(changes, part.obj, part.hidden[table.active], part.hidden[target])
        paint = table.paints[target]
        if builder is not None:
            slots += builder.build(changes, paint, [p.obj for p in table.parts if p.slots is not None], to_build)
        else:
            _name_look(changes, package_root, table, target)
        _sync_face_modifiers(changed)
        _count_paint(changes, package_root, table.paints[table.active].counts, paint.counts)
        changes.set_property(package_root, PROP_ACTIVE_PAINT, paint_id)
    except BaseException:
        changes.put_back()
        _sync_face_modifiers([*changed, *to_build])
        raise
    forget_shared_glow_targets(package_root)
    if builder is not None:
        builder.finish(hosts_are_bound=has_meshes)
    else:
        sync_glow(package_root)
        sync_game_match_flag(context)  # a glow is a mesh light by the faces that show it: a hidden paint had none
    for mesh in replaced:
        if mesh.users == 0:
            bpy.data.meshes.remove(mesh)
    context.view_layer.update()
    return slots


def _shows_the_meshes_of_the_table(table: _Table, objects: list[Any]) -> bool:
    """False: the pass over other objects must run at this swap, on the meshes from before it."""
    if not table.header.has_hosts:  # also when nothing is changed yet: the new paint can have such decals
        return False
    parts = {part.obj: part for part in table.parts if part.meshes is not None}
    if any(has_source(obj) and obj not in parts for obj in objects):  # a run of the pass in this file did that
        return False
    return all(_is_of_the_table(obj, part.meshes) for obj, part in parts.items())


def _is_of_the_table(obj: Any, meshes: list[Any]) -> bool:
    """The mesh of ``obj`` is one of ``meshes`` or a copy of one, with no edit of the user in it or in the
    mesh that it came from."""
    if not has_source(obj):
        return obj.data.library is not None and obj.data in meshes  # as it is in its own file
    sources = [mesh.get(PROP_SOURCE_MESH) or (mesh if mesh.library is not None else None) for mesh in meshes]
    return obj.data[PROP_SOURCE_MESH] in sources and not is_edited(obj.data)


def _name_look(changes: _Changes, package_root: Any, table: _Table, target: int) -> None:
    """What ``PaintBuilder.build`` names on the objects. A later build then makes the new paint."""
    old, new = table.paints[table.active], table.paints[target]
    if new.names_palette:
        changes.set_property(package_root, PROP_PALETTE_ID, new.palette or "")
    elif package_root.get(PROP_PALETTE_ID) == old.id:
        changes.set_property(package_root, PROP_PALETTE_ID, new.id)
    for part in table.parts:
        if part.looks is not None:
            sidecar, palette = table.header.looks[part.looks[target]]
            changes.set_property(part.obj, PROP_MATERIAL_SIDECAR, sidecar)
            changes.set_property(part.obj, PROP_PALETTE_ID, palette)


def _count_paint(changes: _Changes, package_root: Any, old: dict[str, Any] | None, new: dict[str, Any] | None) -> None:
    report = package_root.get(PROP_TRANSLATION_REPORT)
    if report and old and new:
        report = with_paint_counts(json.loads(report), old, new)
        changes.set_property(package_root, PROP_TRANSLATION_REPORT, json.dumps(report, sort_keys=True))


def _changed_by_the_load(part: _Part, table: _Table, has_meshes: bool) -> bool:
    """True when ``part`` has a slot that the exporter did not write, or one that does not show the
    material of the table for the paint of now."""
    if part.slots is None:
        return False
    row, shown = part.slots[table.active], part.obj.material_slots
    if has_meshes and part.meshes is not None and part.obj.data != part.meshes[table.active]:
        row = row[:part.own_slots]  # a copy that the user or the pass made: the mesh of the table replaces it
    elif len(shown) > len(row):
        return True
    return any(number not in (ADD_ON_BUILDS, NO_RECORD) and slot.material != table.registry.get(number)
               for slot, number in zip(shown, row))


def _sync_face_modifiers(objects: Iterable[Any]) -> None:
    """The faces that leave the mesh and the ones that move, for the materials in the slots now."""
    from .importer.glass_panes import separate_glass_panes
    from .importer.nodraw_faces import hide_nodraw_faces

    for obj in objects:
        if obj.type == "MESH":
            hide_nodraw_faces(obj)
            separate_glass_panes(obj)


class _Changes:
    """Sets values and remembers the old ones. ``shared_meshes``: another package shows them too."""

    def __init__(self, shared_meshes: frozenset[Any] = frozenset()) -> None:
        self._undo: list[Any] = []
        self._shared_meshes = shared_meshes

    def on_undo(self, undo: Any) -> None:
        self._undo.append(undo)

    def set_attribute(self, owner: Any, name: str, value: Any) -> bool:
        old = getattr(owner, name)
        if old == value:
            return False
        # A mesh with fewer slots makes Blender forget the slots of the object after them.
        own = [(i, slot.material) for i, slot in enumerate(owner.material_slots) if slot.link == "OBJECT"] if name == "data" else ()

        def undo() -> None:
            setattr(owner, name, old)
            for index, material in own:
                owner.material_slots[index].link = "OBJECT"
                owner.material_slots[index].material = material

        self._undo.append(undo)
        setattr(owner, name, value)
        return True

    def set_slot(self, obj: Any, index: int, material: Any) -> bool:
        if obj.material_slots[index].material == material:
            return False
        slot = obj.material_slots[index]
        if slot.link == "DATA" and obj.data in self._shared_meshes:
            self._undo.append(lambda: setattr(obj.material_slots[index], "link", "DATA"))
            slot.link = "OBJECT"  # the slot of the mesh would change the other package
        self.remember_slot(obj, index)
        slot.material = material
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


def _show_pilot_view_screen(changes: _Changes, obj: Any) -> None:
    """Undo the hide of the Game match mode (``lighting_mode.sync_pilot_view_ui``): it is not the user's.
    The mode hides the screen again after the swap, when the paint shows it."""
    if obj.get(PROP_UI_PILOT_VIEW_HIDDEN) is not None:
        changes.set_attribute(obj, "hide_render", False)
        changes.set_property(obj, PROP_UI_PILOT_VIEW_HIDDEN, None)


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


def _header(package_root: Any) -> _Header:
    try:
        raw = json.loads(package_root.get(PROP_PAINTS))
        schema = raw["schema"]
    except (TypeError, ValueError, KeyError):
        raise PaintTableError("its paint list cannot be read") from None
    if schema != PAINT_TABLE_SCHEMA:
        raise PaintTableError(f"this add-on cannot read version {schema!r} of it")
    try:
        paints = [Paint(entry["id"], entry["name"], entry["authored"], entry.get("counts"), entry.get("palette"), "palette" in entry)
                  for entry in raw["paints"]]
        looks = [(sidecar, palette) for sidecar, palette in raw.get("looks", [])]
        header = _Header(paints, looks, raw.get("hosts") is True, raw["objects"], raw["slots"])
    except (TypeError, ValueError, KeyError):
        raise PaintTableError("its paint list is not complete") from None
    ids = [paint.id for paint in paints]
    if not ids or not all(isinstance(paint_id, str) and paint_id for paint_id in ids) or len(set(ids)) != len(ids):
        raise PaintTableError("its paint list has no paint, or a paint without its own id")
    if not all(type(count) is int for count in (header.objects, header.slots)):
        raise PaintTableError("its number of objects or slots is missing")
    if not all(name is None or isinstance(name, str) for look in looks for name in look):
        raise PaintTableError("a material file or palette in its list is not a name")
    return header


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


def own_objects(package_root: Any) -> list[Any]:
    """The objects of this package, without the ones of another package parented under it."""
    objects = [package_root, *package_root.children_recursive]
    other = {child for obj in objects[1:] if obj.get(PROP_PACKAGE_ROOT) for child in (obj, *obj.children_recursive)}
    return [obj for obj in objects if obj not in other] if other else objects


def meshes_of_others(own: Iterable[Any]) -> frozenset[Any]:
    """The meshes that an object outside ``own`` shows."""
    mine = set(own)
    return frozenset(obj.data for obj in bpy.data.objects if obj.type == "MESH" and obj not in mine)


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


def _per_paint(obj: Any, name: str, paint_count: int, limit: int) -> list[int] | None:
    """One number below ``limit`` for each paint; ``None`` when ``obj`` has no such list."""
    if name not in obj.keys():
        return None
    numbers = _numbers(obj, name)
    if len(numbers) != paint_count or not all(0 <= number < limit for number in numbers):
        raise PaintTableError(f"{name} of {obj.name!r} does not have a number below {limit} for each paint")
    return numbers


def _meshes(obj: Any, paint_count: int) -> list[Any] | None:
    names = [key for key in obj.keys() if key.startswith(PROP_PAINT_MESH_PREFIX)]
    numbers = _per_paint(obj, PROP_PAINT_MESHES, paint_count, len(names))
    if numbers is None:
        return None
    meshes = [obj.get(f"{PROP_PAINT_MESH_PREFIX}{number}") for number in numbers]
    if not all(isinstance(mesh, bpy.types.Mesh) for mesh in meshes):
        raise PaintTableError(f"a mesh of {obj.name!r} is missing")
    return meshes


def _added_slots(mesh: Any) -> set[int]:
    return set(mesh.get(PROP_DECAL_FOREIGN_HOST_SLOTS, ()))


def _part(obj: Any, header: _Header, registry: dict[int, Any]) -> _Part | None:
    paint_count = len(header.paints)
    names = {key for key in obj.keys() if key.startswith(PROP_PAINT_SLOTS_PREFIX)}
    has_hidden = PROP_PAINT_HIDDEN in obj.keys()
    if not names and not has_hidden:
        return None
    if obj.library is not None:
        raise PaintTableError(f"{obj.name!r} is linked from another file, so its slots cannot change")
    slots = hidden = meshes = looks = None
    own = 0
    if names:
        wanted = [f"{PROP_PAINT_SLOTS_PREFIX}{number}" for number in range(paint_count)]
        if names - set(wanted):
            raise PaintTableError(f"{obj.name!r} has a row for a paint that is not in the list")
        slots = [_numbers(obj, name) for name in wanted]
        meshes = _meshes(obj, paint_count)
        looks = _per_paint(obj, PROP_PAINT_LOOKS, paint_count, len(header.looks))
        shown = set(range(len(obj.material_slots))) - (_added_slots(obj.data) if obj.type == "MESH" else set())
        own = len(shown)
        for paint, row in enumerate(slots):
            in_row = set(range(len(row))) - (_added_slots(meshes[paint]) if meshes is not None else set())
            if in_row != shown:
                raise PaintTableError(f"{obj.name!r} has {len(obj.material_slots)} slots, but a row of {len(row)}")
            for number in row:
                if number not in (EMPTY_SLOT, ADD_ON_BUILDS, NO_RECORD) and number not in registry:
                    raise PaintTableError(f"{obj.name!r} needs material number {number}, which is missing")
        if any(slot.link != "OBJECT" for slot in obj.material_slots[:own]):
            raise PaintTableError(f"a slot of {obj.name!r} belongs to the shared mesh, not to the object")
    if has_hidden:
        hidden = _numbers(obj, PROP_PAINT_HIDDEN)
        if len(hidden) != paint_count or set(hidden) - {0, 1}:
            raise PaintTableError(f"{PROP_PAINT_HIDDEN} of {obj.name!r} does not have a 0 or 1 for each paint")
    return _Part(obj, slots, own, meshes, looks, hidden)


def _read(package_root: Any) -> _Table:
    header = _header(package_root)
    active = next((n for n, paint in enumerate(header.paints) if paint.id == active_paint_id(package_root)), None)
    if active is None:
        raise PaintTableError("the active paint is not in its paint list")
    registry = _registry(package_root)
    parts = [part for obj in own_objects(package_root) if (part := _part(obj, header, registry))]
    slots = sum(len(part.slots[0]) for part in parts if part.slots is not None)
    # More is fine: the user can duplicate a part, and the copy has complete rows of its own.
    if len(parts) < header.objects or slots < header.slots:
        raise PaintTableError(f"it is for {header.objects} objects with {header.slots} slots, but only "
                              f"{len(parts)} objects with {slots} slots are here (was a part deleted?)")
    return _Table(header, active, registry, parts)
