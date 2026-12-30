"""The ship of an old export in the scene: what the program needs to export it again, and the swap (WOR-4575).

`export_again.py` has the queue, the call and the undo step; this module has what is different for a ship. `is_ship`
reads the export stamp of the package. `ShipSwap` works in two steps, because the new ship is checked while the old
one is still there: `take_over` gives the new ship the animations, the place and the objects of the user, and
`finish`, after the old ship is gone, the paint, the light state, the lamps that the user changed and the sliders. Then
`hide` hides the parts and the collections that the user hid.

The exporter gives each object of a ship the same place in the tree and the same name each time, so the path of names
from the package root is the identity of an object. An object of the old ship with no partner in the new one has its
nearest parent with a partner. An object with no path in the new ship and no property of StarBreaker is the user's.

What does not stay: materials, ray visibility and custom properties that the user gave to a part, and parts that the user
moved, showed or deleted by hand (a moved part and a part that the exporter places better now look the same; the exporter
of today hides parts that an older one showed). `finish` gives a sentence for a paint that is gone.
"""

from __future__ import annotations

import json
import stat
from collections import Counter
from pathlib import Path
from typing import Any, Iterator

import bpy

from ..runtime import package_ops as ops
from ..runtime.constants import (
    PROP_ACTIVE_PAINT, PROP_DECAL_OFFSET_EXTERNAL, PROP_DECAL_OFFSET_INTERNAL, PROP_DECALS_OFF, PROP_ENGINE_GLOW_ON,
    PROP_ENGINE_GLOW_STRENGTH, PROP_INSTANCE_GLOW_JSON, PROP_LIGHT_ACTIVE_STATE, PROP_LIGHT_POWER_PER_INTENSITY,
    PROP_PACKAGE_WEAR, PROP_PAINT_HIDDEN, PROP_PAINT_USER_HIDDEN, PROP_PALETTE_ID, PROP_SHARED_GLOW_STRENGTH,
    PROP_STOWED_HIDDEN, PROP_UI_PILOT_VIEW_HIDDEN,
)
from ..runtime.container_scope import own_objects
from ..runtime.importer.area_lights import remove_area_lights
from ..runtime.instance_glow import sync_instance_glow
from ..runtime.lamp_game_terms import PROP_REALISTIC_CHANGED
from ..runtime.light_specular import PROP_LIGHT_SPECULAR_MULTIPLIER
from ..runtime.material_handoff import AREA_LIGHTS
from ..runtime.package_passes import run_passes
from ..runtime.package_settings import sync_wear
from ..runtime.paint_lamps import lamps_are_open
from ..runtime.paint_table import PaintTableError, active_paint_id, has_paint_table, paint_list
from ..runtime.projected_decal_control import is_hidden, set_hidden
from .hand_over import base_name, is_ours

STAMP = ".export_stamp.json"
#: Far more than a stamp has (6 kB). The program has the same limit.
_STAMP_BYTES = 1 << 20
_ENTITY = "EntityClassDefinition."
_ANIMATION_PROPS = (ops._ANIMATION_MODES_PROP, ops._ANIMATION_INSTANCES_PROP)
#: The place of an object in the tree: (name, number) of each parent and of itself.
Path_ = tuple[tuple[str, int], ...]
_PLACE = ("rotation_mode", "location", "rotation_quaternion", "rotation_euler")
_COLLECTION_HIDES = ("hide_viewport", "hide_render")
_LAYER_HIDES = ("exclude", "hide_viewport", "holdout", "indirect_only")


def is_ship(scene_path: Path) -> bool:
    """True when the package has the stamp of a full export of an entity: the program can make it again. A UI-only
    export replaces the stamp and does not say all that the full one had."""
    path = scene_path.with_name(STAMP)
    try:
        info = path.lstat()
        if not stat.S_ISREG(info.st_mode) or info.st_size > _STAMP_BYTES:
            return False
        stamp = json.loads(path.read_text(encoding="utf-8"))
        return stamp["entity"].startswith(_ENTITY) and stamp["options"]["ui_only_files"] is False
    except (OSError, ValueError, KeyError, TypeError, AttributeError, RecursionError):
        return False


def by_path(root: bpy.types.Object) -> dict[Path_, bpy.types.Object]:
    """The objects of the package by path, parents first. Of two objects with one name (`door`, `door.001`) under the same
    parent, the second one has the number 1: the exporter does not write such a pair, so it is a copy of the user."""
    paths: dict[bpy.types.Object, Path_] = {root: ()}
    names: Counter = Counter()
    objects = own_objects(root)
    for obj in sorted(objects[1:], key=lambda o: (len(o.name), o.name)):
        key = (obj.parent, base_name(obj))
        paths[obj] = ((base_name(obj), names[key]),)
        names[key] += 1
    for obj in objects[1:]:  # parents come first
        paths[obj] = (*paths[obj.parent], *paths[obj])
    return {paths[obj]: obj for obj in objects}


def _lamps(objects) -> Iterator[tuple[Any, bpy.types.Light]]:
    for key, obj in objects:
        if obj.type == "LIGHT" and obj.data.get(ops.PROP_LIGHT_STATES_JSON):
            yield key, obj.data


def _changed_lamp(light: bpy.types.Light) -> tuple[float, tuple[float, ...]] | None:
    """The energy and the colour of a lamp that the user changed, else None: the file has the values of its state. A
    lamp of a very old export has no `PROP_LIGHT_POWER_PER_INTENSITY`, so its values say nothing."""
    if light.get(PROP_LIGHT_POWER_PER_INTENSITY) is None:
        return None
    pristine = light.copy()
    try:
        if not ops._apply_state_to_light(pristine, light.get(PROP_LIGHT_ACTIVE_STATE) or "defaultState"):
            return None
        same = abs(pristine.energy - light.energy) <= 1e-3 * max(1e-3, abs(pristine.energy)) and all(
            abs(a - b) <= 1e-3 for a, b in zip(pristine.color, light.color))
        return None if same else (light.energy, tuple(light.color))
    finally:
        bpy.data.lights.remove(pristine)


def _paint_number(root: bpy.types.Object) -> int | None:
    """The place of the active paint in the list of paints; `None` when the ship does not say it."""
    try:
        return [paint.id for paint in paint_list(root)].index(active_paint_id(root))
    except (PaintTableError, ValueError):
        return None


def _paint_hides(obj: bpy.types.Object, paint: int | None) -> bool:
    hidden = obj.get(PROP_PAINT_HIDDEN)
    return hidden is not None and (paint is None or bool(hidden[paint]))


def _render_mark(obj: bpy.types.Object) -> str | None:
    """The mark on a part that the lighting mode hid from the render."""
    if PROP_UI_PILOT_VIEW_HIDDEN in obj:
        return PROP_UI_PILOT_VIEW_HIDDEN
    # On a lamp that is not a glossy copy the mark tells of its `visible_glossy`.
    is_glossy_copy = obj.type == "LIGHT" and PROP_LIGHT_SPECULAR_MULTIPLIER in obj.data
    return PROP_REALISTIC_CHANGED if is_glossy_copy and PROP_REALISTIC_CHANGED in obj else None


def _hidden(obj: bpy.types.Object, paint: int | None) -> tuple[bool, bool]:
    """`hide_viewport` and `hide_render` without what the add-on hides: only the user and the exporter are left. `paint`:
    `_paint_number` of the ship."""
    if (of_the_user := obj.get(PROP_PAINT_USER_HIDDEN)) is not None:
        return bool(of_the_user[0]), bool(of_the_user[1])
    if obj.get(PROP_STOWED_HIDDEN) or _paint_hides(obj, paint):
        return False, False
    viewport, render = obj.get(PROP_DECALS_OFF) or (obj.hide_viewport, obj.hide_render)
    return bool(viewport), bool(render) and _render_mark(obj) is None


def _hide(obj: bpy.types.Object, viewport: bool, render: bool, paint: int | None) -> None:
    """Hide a part for the user, in the way that a change of the paint, the lighting mode or the decals does not undo."""
    if _paint_hides(obj, paint):
        obj[PROP_PAINT_USER_HIDDEN] = [int(viewport), int(render)]
        return
    if render and (mark := _render_mark(obj)):
        del obj[mark]
    if (kept := obj.get(PROP_DECALS_OFF)) is not None:
        obj[PROP_DECALS_OFF] = [int(kept[0] or viewport), int(kept[1] or render)]
        return
    obj.hide_viewport, obj.hide_render = obj.hide_viewport or viewport, obj.hide_render or render


def _ship_collections(root: bpy.types.Object) -> set[bpy.types.Collection]:
    return {c for owner in root.users_collection for c in (owner, *owner.children_recursive)}


def _view_layers(root: bpy.types.Object) -> dict[tuple[str, str], bpy.types.ViewLayer]:
    """The view layers of all scenes that have the ship, by the names of the scene and of the layer."""
    return {(scene.name, layer.name): layer for scene in root.users_scene for layer in scene.view_layers}


def _collection_owners(root: bpy.types.Object) -> Iterator[tuple[tuple, Any, tuple[str, ...]]]:
    """(key, owner, names) of all that hides a collection of the ship: the collection, and its entry in each view layer."""
    collections = _ship_collections(root)
    for collection in collections:
        yield (base_name(collection), None), collection, _COLLECTION_HIDES
    for place, layer in _view_layers(root).items():
        entries = [layer.layer_collection]
        for entry in entries:  # grows
            entries += entry.children
            if entry.collection in collections and entry != layer.layer_collection:
                yield (base_name(entry.collection), place), entry, _LAYER_HIDES


class ShipSwap:
    """What the user did to the old ship. `take_over(new)`, then the caller removes the old ship, then `finish(new)`."""

    def __init__(self, old: bpy.types.Object) -> None:
        self.old = old
        self.old_objects = by_path(old)
        self.paint = str(old.get(PROP_ACTIVE_PAINT) or old.get(PROP_PALETTE_ID) or "")
        self.props = {name: old[name] for name in (
            *_ANIMATION_PROPS, PROP_PACKAGE_WEAR, PROP_ENGINE_GLOW_ON, PROP_DECAL_OFFSET_EXTERNAL,
            PROP_DECAL_OFFSET_INTERNAL,
        ) if name in old}
        # The importer writes the default of the file on the root: only another value is one of the user.
        for name, control in ((PROP_ENGINE_GLOW_STRENGTH, ops._engine_glow_control(old)),
                              (PROP_SHARED_GLOW_STRENGTH, ops._shared_glow_control_payload(old))):
            if name in old and (control or {}).get("default_strength") != old[name]:
                self.props[name] = float(old[name])
        lamps = list(_lamps(self.old_objects.items()))
        states = Counter(str(light.get(PROP_LIGHT_ACTIVE_STATE) or "") for _, light in lamps)
        self.light_state = states.most_common(1)[0][0] if states else ""
        self.lamps = {key: changed for key, light in lamps if (changed := _changed_lamp(light)) is not None}
        paint = _paint_number(old)
        self.hidden = {key: hidden for key, obj in self.old_objects.items() if any(hidden := _hidden(obj, paint))}
        #: The eye of a part, in each view layer. The exporter closes none, and hides no collection.
        self.eyes = [(key, place) for place, layer in _view_layers(old).items()
                     for key, obj in self.old_objects.items() if obj.hide_get(view_layer=layer)]
        self.collections = {(*key, name) for key, owner, names in _collection_owners(old)
                            for name in names if getattr(owner, name)}
        self.relink_lamps = False
        self.ship: list[bpy.types.Object] = []  # the old objects that go
        self.names: dict[bpy.types.Object, str] = {}  # new object -> the name of its partner
        self.root_name = ""  # only after `continue_with`

    def continue_with(self, objects: dict[Path_, bpy.types.Object], root_name: str) -> None:
        """Another file is open now, with the parts `objects` of the old ship; its root was `root_name` (WOR-4575)."""
        self.old, self.old_objects, self.root_name = objects[()], objects, root_name

    # --- while both ships are there ---

    def take_over(self, new: bpy.types.Object) -> dict[bpy.types.Object, bpy.types.Object]:
        """Give `new` the animations of the old ship. The partner of each object of the old ship itself, for `HandOver`;
        `None` for a part that the new ship does not have."""
        new_objects = by_path(new)
        partner: dict[bpy.types.Object, bpy.types.Object | None] = {}
        for path, obj in self.old_objects.items():  # parents come first
            if path and obj.parent not in partner:
                continue  # below an object of the user
            if path in new_objects:
                partner[obj] = new_objects[path]
            elif is_ours(obj) and path[-1][1] == 0:
                partner[obj] = None
        exact = {obj: to for obj, to in partner.items() if to is not None}
        bpy.context.view_layer.update()
        moved = [(obj, to) for obj, to in exact.items() if isinstance(obj.get(ops._ANIMATION_BIND_TRS_PROP), str)]
        for _, to in moved:  # the rest place of the new export, before anything moves
            ops._store_bind_pose_once(to)
        for obj, to in moved:
            for name in _PLACE:
                setattr(to, name, getattr(obj, name))
        for obj, to in exact.items():
            if obj.animation_data is not None:
                _copy_animation(obj, to)
            if obj.type == to.type == "ARMATURE":
                _copy_pose(obj, to)
            if obj.get(PROP_STOWED_HIDDEN) and not is_hidden(to):
                set_hidden(to, True)
                to[PROP_STOWED_HIDDEN] = True
        # With both ships in the scene the lamps can be over the limit of Cycles; not when the old one is gone.
        self.relink_lamps = lamps_are_open(bpy.context.scene, new)
        self.ship = list(partner)
        # In a file that opened, the new ship has its own names already.
        self.names = {new: self.root_name} if self.root_name else {to: obj.name for obj, to in exact.items()}
        return partner

    def remove_old(self) -> None:
        """Delete the old ship: its objects, the light links of its lamps, and its collections that are then empty."""
        collections = _ship_collections(self.old)
        remove_area_lights(self.old)
        bpy.data.batch_remove(self.ship)
        in_file = set(bpy.data.collections)  # not the master collection of a scene
        bpy.data.batch_remove([c for c in collections if c in in_file and not c.all_objects])

    # --- after the old ship is gone ---

    def finish(self, new: bpy.types.Object) -> list[str]:
        """Write the rest on the new ship; a sentence for each thing that it cannot take."""
        lost = []
        # Beside the old ship they got a number (`door.001`). Scripts and drivers of the user have the old names, and
        # the animation list finds its actions by the name of the root.
        for obj, name in self.names.items():
            obj.name = name
        context = bpy.context
        if self.relink_lamps:
            run_passes(context, new, {AREA_LIGHTS})
        for name, value in self.props.items():
            new[name] = value
        if self.paint and has_paint_table(new) and self.paint != active_paint_id(new):
            if self.paint in {paint.id for paint in paint_list(new)}:
                ops.apply_paint_to_package_root(context, new, self.paint, lost.append)
            else:
                lost.append(f"The paint {self.paint} is not in the new export.")
        objects = by_path(new)
        for key, light in _lamps(objects.items()):
            if self.light_state and self.light_state != light.get(PROP_LIGHT_ACTIVE_STATE):
                ops._apply_state_to_light(light, self.light_state)
            if key in self.lamps:
                light.energy, light.color = self.lamps[key]
        for obj in objects.values():
            if self.light_state and PROP_INSTANCE_GLOW_JSON in obj and sync_instance_glow(obj, self.light_state):
                obj.update_tag()
        if PROP_PACKAGE_WEAR in self.props:
            sync_wear(new)
        if self.props.get(PROP_ENGINE_GLOW_ON) and ops.engine_glow_control_enabled(new):
            ops.sync_engine_glow(new)
        if PROP_SHARED_GLOW_STRENGTH in self.props and ops.shared_glow_control_enabled(new):
            ops.apply_shared_glow_to_package_root(new, self.props[PROP_SHARED_GLOW_STRENGTH])
        for name in (PROP_DECAL_OFFSET_EXTERNAL, PROP_DECAL_OFFSET_INTERNAL):
            if name in self.props:
                ops.set_decal_offset_strength(new, name, self.props[name])
        return lost

    def hide(self, new: bpy.types.Object) -> None:
        """Hide what the user hid. The exporter hides the same parts as before and some more, so a part that only the old
        ship hides is one of the user."""
        objects, paint = by_path(new), _paint_number(new)
        for key, hidden in self.hidden.items():
            if key in objects:
                _hide(objects[key], *hidden, paint)
        layers = _view_layers(new)
        for key, place in self.eyes:
            if key in objects:
                objects[key].hide_set(True, view_layer=layers[place])
        for key, owner, names in list(_collection_owners(new)):
            for name in names:
                if (*key, name) in self.collections:
                    setattr(owner, name, True)


def _copy_animation(old: bpy.types.Object, new: bpy.types.Object) -> None:
    """The action, the tracks with their strips, and the drivers. Blender copies them, so each setting stays."""
    with bpy.context.temp_override(object=old, active_object=old, selected_objects=[new], selected_editable_objects=[new]):
        bpy.ops.object.make_links_data(type="ANIMATION")


def _copy_pose(old: bpy.types.Object, new: bpy.types.Object) -> None:
    """The bones that are not at rest; the exporter writes each one at rest."""
    for bone in old.pose.bones:
        to = new.pose.bones.get(bone.name)
        if to is not None and not bone.matrix_basis.is_identity:
            to.rotation_mode = bone.rotation_mode
            to.matrix_basis = bone.matrix_basis
