"""Change the paint of a package from the table that the exporter wrote in the file (WOR-3618).

The exporter writes the finished materials of every paint and, for each paint, which material goes
in which slot. A swap sets the slots and shows or hides helper objects. It builds nothing, and it
needs no package file on disk, except for the slots that the exporter could not finish (number -2):
``paint_build.py`` builds those, in this paint, as the load does. When a slot does not show its table
material, or the table does not have the result of one of the three passes below, the swap also runs the
closing passes of the load.

**Relief decals over another object** (WOR-2528). Their pass cuts the mesh of the decal and gives it more
slots, and the result depends on the paint. With ``hosts`` in the header the exporter did that for every
paint (WOR-3848): an object has one mesh for each different result, and its rows have a number for the added
slots too, which belong to the mesh. A swap sets the mesh first, then the slots, and the pass does not run.
Two cases go the slow way, in which the pass runs on the mesh from before it (``source_mesh.py``): a table
without ``hosts``, and a package in which the user edited such a mesh, because the edit stays and its faces
need the hosts of the new paint.

**Projected decals** (WOR-3913). With ``starbreaker_paint_decals`` on the root the file has the decal objects of
every paint. All slots of such an object belong to its mesh. A swap sets its mesh and its slots, or hides it in a
paint with no decal there, and the pass does not run. When the add-on makes the decals itself it takes that mark
off (``importer/projected_decals.py``), and each later swap runs the pass, as does one on the slow way.

**Raised sheets** (WOR-3914). With ``sheets`` in the header the table has the copies that cast no shadow
(``importer/raised_sheets.py``) of every paint. The slot rows keep the materials from before that pass, for the slow way.

What the file holds:

- On the package root ``starbreaker_paints``, a JSON text::

      {"schema": 2, "paints": [{"id", "name", "authored", "palette", "counts"}], "looks": [[<sidecar>, <palette>]],
       "hosts": <bool>, "sheets": <bool>, "objects": <count>, "slots": <count>}

  The place in ``paints`` is the paint number. ``counts`` (optional) has the finished materials of the
  paint as the translation report counts them: ``{"translated": <count>, "fallbacks": [<hand-made material>],
  "missing_data": {<cause>: <count>}}``. ``palette`` (optional) is the palette of the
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
- On a decal object that a paint changes: the slot rows, the meshes and the hidden list, as below. The counts of
  ``starbreaker_paints`` do not have these objects.
- On an object with slot rows ``starbreaker_paint_sheets_<paint number>`` (optional): for each slot the number of the
  copy that the object draws when the slot is a raised sheet, else -1. No list: that paint has no sheet there.
- On an object with slot rows ``starbreaker_paint_lifts`` (optional): for each paint the vertex group of its decal offset
  modifier. 0: ``starbreaker_decal_offset``, ``n``: ``starbreaker_decal_offset_<n>``, -1: that paint has no decal there and
  the modifier is off. No list: the modifier is the same in every paint.
- On the root and the empties of the projectors ``starbreaker_paint_texts`` (optional), a JSON text: the name of a
  property -> its text in each paint.
- On a decal object, and on an object whose mesh the pass over other objects changed in some paint:
  ``starbreaker_paint_mesh_<k>``, a pointer to each of its meshes, and ``starbreaker_paint_meshes``, the ``k`` for each paint.
- On an object that a paint hides ``starbreaker_paint_hidden``: 0 or 1 for each paint.

- On a lamp whose shadow blockers are not the same in each paint (WOR-3916): ``starbreaker_paint_blocker_<k>``, a pointer to
  each of its collections, and ``starbreaker_paint_blockers``, the ``k`` for each paint, -1 for no collection.
  ``blockers`` in the header says that the exporter found them in every paint. Else a swap in the Realistic mode runs
  their pass (``area_lights``). ``paint_lamps.py`` sets them.

The paint hides an object with ``hide_viewport`` and ``hide_render``. What the user had set there is
kept in ``starbreaker_paint_user_hidden`` ([viewport, render]) until a paint shows the object again.
With no such record the user hid nothing, which is also what the exporter means. The eye icon
(``hide_set``) belongs to the user: a swap never touches it. A decal object that the Projected Decals control
hides stays hidden: the swap changes the two values that the control puts back (``projected_decal_control.py``).

Two modifiers of an object follow its materials, so a swap sets them again: the one that takes out
the NoDraw faces and the one that moves the glass panes apart (WOR-3495, WOR-3667). So does the
emission sampling of the glows that the paint shows on other faces (``emission_gate.sync_emission_sampling``). The glow and the wear of the
sliders stay as they are (``package_settings.py``).

Any part of a table makes the package a table package: a broken one is an error, never a reason to
go back to the material builder.
"""

from __future__ import annotations

import json
from typing import Any, Iterable, Iterator, NamedTuple

import bpy

from .constants import (
    DECAL_OFFSET_GROUP_NAME,
    DECAL_OFFSET_MODIFIER_NAME,
    PROP_ACTIVE_PAINT,
    PROP_CHOICE_REGISTRY,
    PROP_DECAL_FOREIGN_HOST_SLOTS,
    PROP_DECAL_PROJECTOR,
    PROP_DECALS_OFF,
    PROP_MATERIAL_SIDECAR,
    PROP_PACKAGE_ROOT,
    PROP_PAINT_BLOCKERS,
    PROP_PAINT_DECALS,
    PROP_PAINT_HIDDEN,
    PROP_PAINT_LIFTS,
    PROP_PAINT_LOOKS,
    PROP_PAINT_MESH_PREFIX,
    PROP_PAINT_MESHES,
    PROP_PAINT_REGISTRY,
    PROP_PAINT_SHEETS_PREFIX,
    PROP_PAINT_SLOTS_PREFIX,
    PROP_PAINT_TEXTS,
    PROP_PAINT_USER_HIDDEN,
    PROP_PAINTS,
    PROP_PALETTE_ID,
    PROP_SOURCE_MESH,
    PROP_TRANSLATION_REPORT,
    PROP_UI_PILOT_VIEW_HIDDEN,
)
from .lighting_mode import is_game_match, sync_game_match_flag
from .material_handoff import AREA_LIGHTS, POM_FOREIGN_HOSTS, PROJECTED_DECALS, RAISED_SHEETS, is_finished_material, with_paint_counts
from .paint_changes import Changes
from .paint_lamps import LampRow, lamp_row, show_blockers
from .source_mesh import has_source, is_edited, put_back_sources

PAINT_TABLE_SCHEMA = 2
EMPTY_SLOT = -1
ADD_ON_BUILDS = -2
NO_RECORD = -3
NO_LIFT = -1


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
    has_sheets: bool
    has_blockers: bool
    objects: int
    slots: int


class _Part(NamedTuple):
    obj: Any
    slots: list[list[int]] | None  # [paint number][slot]
    own_slots: int  # the slots before the ones that belong to the mesh
    meshes: list[Any] | None  # [paint number]
    looks: list[int] | None  # [paint number]
    hidden: list[int] | None  # [paint number]
    sheets: list[list[int] | None] | None = None  # [paint number][slot]
    is_decal: bool = False  # the decal mesh of a projector
    lifts: list[int] | None = None  # [paint number]

    def number(self, paint: int, slot: int) -> int:
        """The number of the material that the object draws in the slot."""
        sheets = self.sheets[paint] if self.sheets is not None else None
        return sheets[slot] if sheets is not None and sheets[slot] != EMPTY_SLOT else self.slots[paint][slot]


class _Table(NamedTuple):
    header: _Header
    active: int
    registry: dict[int, Any]
    parts: list[_Part]
    texts: list[tuple[Any, dict[str, list[str]]]]  # object -> property -> [paint number]
    lamps: list[LampRow]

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
    from .importer.emission_evenness import shown_slots
    from .package_ops import forget_shared_glow_targets
    from .package_settings import sync_glow, take_off_glow

    table = _read(package_root)
    target = next((number for number, paint in enumerate(table.paints) if paint.id == paint_id), None)
    if target is None:
        raise RuntimeError(f"This package has no paint {paint_id!r}")
    objects = own_objects(package_root)
    has_meshes = _shows_the_meshes_of_the_table(table, objects)
    has_decals = has_meshes and package_root.get(PROP_PAINT_DECALS) is not None
    has_sheets = has_decals and table.header.has_sheets  # each pass draws on the result of the one before
    is_realistic = not is_game_match(context)
    has_blockers = has_decals and table.header.has_blockers
    # The pass takes the decal objects away and makes new ones.
    parts = [part for part in table.parts if has_decals or not part.is_decal]
    to_build = [part.obj for part in table.parts if part.slots is not None and ADD_ON_BUILDS in part.slots[target]]
    builder = None
    in_table = {material.as_pointer() for material in table.registry.values()}
    changes = Changes(meshes_of_others(objects))
    changed: list[Any] = []
    replaced: list[Any] = []
    slots = 0
    shown_before = shown_slots(bpy.data.objects)
    try:
        take_off_glow(package_root, changes.set_slot)
        for part in parts:
            _show_pilot_view_screen(changes, part.obj)
        if to_build or not has_sheets or (is_realistic and not has_blockers) or any(_changed_by_the_load(part, table) for part in parts):
            from .paint_build import PaintBuilder

            builder = PaintBuilder(context, package_root)  # before the paint changes: it needs the package files
        if not has_meshes:
            replaced = put_back_sources(changes, objects)
        for part in parts:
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
                    shown = part.number(target, index) if has_sheets else number  # else the pass makes the copies
                    if index >= part.own_slots:
                        slots += changes.set_mesh_slot(part.obj, index, table.registry.get(number), table.registry[shown] if shown != number else None)
                    elif number != ADD_ON_BUILDS:
                        slots += changes.set_slot(part.obj, index, table.registry.get(shown))
                    elif material is not None and (material.as_pointer() in in_table or is_finished_material(material)):
                        changes.set_slot(part.obj, index, None)  # else the builder keeps it, in the old paint
                    else:
                        changes.remember_slot(part.obj, index)
                if (slots != before or is_new_mesh) and not part.is_decal:  # the pass cuts the faces that the modifiers leave
                    changed.append(part.obj)
            if part.lifts is not None and part.lifts[target] != part.lifts[table.active]:
                _show_lift(changes, part.obj, part.lifts[target])  # after the mesh, which has the group
            if part.hidden is not None:
                _set_hidden(changes, part.obj, part.hidden[table.active], part.hidden[target])
        paint = table.paints[target]
        if builder is not None:
            slots += builder.build(changes, paint, [p.obj for p in parts if p.slots is not None and not p.is_decal], to_build)
        else:
            _name_look(changes, package_root, table, target)
        for obj, texts in table.texts if has_decals else ():
            for name, values in texts.items():
                changes.set_property(obj, name, values[target])
        old_blockers = show_blockers(changes, context.scene, package_root, objects, table.lamps, target) if is_realistic and has_blockers else []
        _sync_face_modifiers(changed)
        _count_paint(changes, package_root, table.paints[table.active].counts, paint.counts)
        changes.set_property(package_root, PROP_ACTIVE_PAINT, paint_id)
    except BaseException:
        changes.put_back()
        _sync_face_modifiers([*changed, *to_build])
        raise
    forget_shared_glow_targets(package_root)
    if builder is not None:
        in_file = ((POM_FOREIGN_HOSTS, has_meshes), (PROJECTED_DECALS, has_decals), (RAISED_SHEETS, has_sheets),
                   (AREA_LIGHTS, is_realistic and has_blockers))
        builder.finish({name for name, is_there in in_file if is_there})
    else:
        sync_glow(package_root, sample=False)
        sync_game_match_flag(context, shown_before)  # a glow is a mesh light by the faces that show it: a hidden paint had none
    for mesh in replaced:
        if mesh.users == 0:
            bpy.data.meshes.remove(mesh)
    for collection in set(old_blockers):  # those that the pass made after a change of the lighting mode
        if collection.users == 0:
            bpy.data.collections.remove(collection)
    context.view_layer.update()
    return slots


def _shows_the_meshes_of_the_table(table: _Table, objects: list[Any]) -> bool:
    """False: the pass over other objects must run at this swap, on the meshes from before it."""
    if not table.header.has_hosts:  # also when nothing is changed yet: the new paint can have such decals
        return False
    parts = {part.obj: part for part in table.parts if part.meshes is not None and not part.is_decal}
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


def _name_look(changes: Changes, package_root: Any, table: _Table, target: int) -> None:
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


def _count_paint(changes: Changes, package_root: Any, old: dict[str, Any] | None, new: dict[str, Any] | None) -> None:
    report = package_root.get(PROP_TRANSLATION_REPORT)
    if report and old and new:
        report = with_paint_counts(json.loads(report), old, new)
        changes.set_property(package_root, PROP_TRANSLATION_REPORT, json.dumps(report, sort_keys=True))


def _changed_by_the_load(part: _Part, table: _Table) -> bool:
    """True when ``part`` has a slot that the exporter did not write, or one that does not show the
    material of the table for the paint of now. For a table with the result of each pass."""
    if part.slots is None:
        return False
    row, shown = part.slots[table.active], part.obj.material_slots
    if part.meshes is not None and part.obj.data != part.meshes[table.active]:
        row = row[:part.own_slots]  # a copy that the user or the pass made: the mesh of the table replaces it
    elif len(shown) > len(row):
        return True
    return any(number not in (ADD_ON_BUILDS, NO_RECORD) and slot.material != table.registry.get(part.number(table.active, index))
               for index, (slot, number) in enumerate(zip(shown, row)))


def _sync_face_modifiers(objects: Iterable[Any]) -> None:
    """The faces that leave the mesh and the ones that move, for the materials in the slots now."""
    from .importer.glass_panes import separate_glass_panes
    from .importer.nodraw_faces import hide_nodraw_faces

    for obj in objects:
        if obj.type == "MESH":
            hide_nodraw_faces(obj)
            separate_glass_panes(obj)


def _show_lift(changes: Changes, obj: Any, lift: int) -> None:
    """The decal offset modifier lifts the decals that the paint shows. Its strength stays: it is the user's slider."""
    modifier = obj.modifiers.get(DECAL_OFFSET_MODIFIER_NAME)
    if modifier is None:  # the user took it off
        return
    if lift != NO_LIFT:
        changes.set_attribute(modifier, "vertex_group", f"{DECAL_OFFSET_GROUP_NAME}_{lift}" if lift else DECAL_OFFSET_GROUP_NAME)
    for show in ("show_viewport", "show_render"):
        changes.set_attribute(modifier, show, lift != NO_LIFT)


def _show_pilot_view_screen(changes: Changes, obj: Any) -> None:
    """Undo the hide of the Game match mode (``lighting_mode.sync_pilot_view_ui``): it is not the user's.
    The mode hides the screen again after the swap, when the paint shows it."""
    if obj.get(PROP_UI_PILOT_VIEW_HIDDEN) is not None:
        changes.set_attribute(obj, "hide_render", False)
        changes.set_property(obj, PROP_UI_PILOT_VIEW_HIDDEN, None)


def _set_hidden(changes: Changes, obj: Any, was_hidden: int, hide: int) -> None:
    record, control = obj.get(PROP_PAINT_USER_HIDDEN), obj.get(PROP_DECALS_OFF)
    if record is not None:
        user = [bool(value) for value in record]
    elif was_hidden:
        user = [False, False]
    else:
        user = [obj.hide_viewport, obj.hide_render] if control is None else [bool(value) for value in control]
    changes.set_property(obj, PROP_PAINT_USER_HIDDEN, [int(value) for value in user] if hide and any(user) else None)
    viewport, render = (True, True) if hide else user
    if control is not None:
        changes.set_property(obj, PROP_DECALS_OFF, [int(viewport), int(render)])
        return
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
        header = _Header(paints, looks, raw.get("hosts") is True, raw.get("sheets") is True,
                         raw.get("blockers") is True, raw["objects"], raw["slots"])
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


def _texts(obj: Any, paint_count: int) -> dict[str, list[str]]:
    try:
        texts = {name: list(values) for name, values in json.loads(obj.get(PROP_PAINT_TEXTS)).items()}
    except (TypeError, ValueError, AttributeError):
        raise PaintTableError(f"the texts of {obj.name!r} cannot be read") from None
    if any(len(values) != paint_count or not all(isinstance(value, str) for value in values) for values in texts.values()):
        raise PaintTableError(f"{obj.name!r} does not have a text for each paint")
    return texts


def _sheets(obj: Any, slots: list[list[int]], registry: dict[int, Any]) -> list[list[int] | None] | None:
    names = [f"{PROP_PAINT_SHEETS_PREFIX}{paint}" for paint in range(len(slots))]
    sheets = [_numbers(obj, name) if name in obj.keys() else None for name in names]
    for row, sheet in zip(slots, sheets):
        if sheet is not None and (len(sheet) != len(row) or not all(number == EMPTY_SLOT or number in registry for number in sheet)):
            raise PaintTableError(f"a raised sheet of {obj.name!r} needs a material that is missing")
    return sheets if any(sheets) else None


def _lifts(obj: Any, paint_count: int) -> list[int] | None:
    if PROP_PAINT_LIFTS not in obj.keys():
        return None
    lifts = _numbers(obj, PROP_PAINT_LIFTS)
    if len(lifts) != paint_count or min(lifts) < NO_LIFT:
        raise PaintTableError(f"{PROP_PAINT_LIFTS} of {obj.name!r} does not have a decal offset for each paint")
    return lifts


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
    is_decal = PROP_DECAL_PROJECTOR in obj.keys()
    slots = hidden = meshes = looks = sheets = lifts = None
    own = 0
    if names:
        wanted = [f"{PROP_PAINT_SLOTS_PREFIX}{number}" for number in range(paint_count)]
        if names - set(wanted):
            raise PaintTableError(f"{obj.name!r} has a row for a paint that is not in the list")
        slots = [_numbers(obj, name) for name in wanted]
        meshes = _meshes(obj, paint_count)
        if is_decal and (meshes is None or any(len(row) != len(mesh.materials) for row, mesh in zip(slots, meshes))):
            raise PaintTableError(f"a row of {obj.name!r} is not for its mesh")
        looks = _per_paint(obj, PROP_PAINT_LOOKS, paint_count, len(header.looks))
        shown = set(range(len(obj.material_slots))) - (_added_slots(obj.data) if obj.type == "MESH" else set())
        own = 0 if is_decal else len(shown)
        sheets = _sheets(obj, slots, registry)
        lifts = _lifts(obj, paint_count)
        for paint, row in enumerate(slots):
            in_row = set(range(len(row))) - (_added_slots(meshes[paint]) if meshes is not None else set())
            if not is_decal and in_row != shown:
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
    return _Part(obj, slots, own, meshes, looks, hidden, sheets, is_decal, lifts)


def _lamp(obj: Any, paint_count: int) -> LampRow:
    places = _numbers(obj, PROP_PAINT_BLOCKERS)
    if len(places) != paint_count:
        raise PaintTableError(f"{PROP_PAINT_BLOCKERS} of {obj.name!r} does not have a number for each paint")
    row = lamp_row(obj, places)
    if row is None:
        raise PaintTableError(f"a blocker collection of {obj.name!r} is missing")
    return row


def _read(package_root: Any) -> _Table:
    header = _header(package_root)
    active = next((n for n, paint in enumerate(header.paints) if paint.id == active_paint_id(package_root)), None)
    if active is None:
        raise PaintTableError("the active paint is not in its paint list")
    registry = _registry(package_root)
    objects = own_objects(package_root)
    parts = [part for obj in objects if (part := _part(obj, header, registry))]
    # Not the decal meshes: a part with no decal on it is no damage.
    counted = [part for part in parts if not part.is_decal]
    slots = sum(len(part.slots[0]) for part in counted if part.slots is not None)
    # More is fine: the user can duplicate a part, and the copy has complete rows of its own.
    if len(counted) < header.objects or slots < header.slots:
        raise PaintTableError(f"it is for {header.objects} objects with {header.slots} slots, but only "
                              f"{len(counted)} objects with {slots} slots are here (was a part deleted?)")
    texts = [(obj, _texts(obj, len(header.paints))) for obj in objects if PROP_PAINT_TEXTS in obj.keys()]
    lamps = [_lamp(obj, len(header.paints)) for obj in objects if PROP_PAINT_BLOCKERS in obj.keys()]
    return _Table(header, active, registry, parts, texts, lamps)
