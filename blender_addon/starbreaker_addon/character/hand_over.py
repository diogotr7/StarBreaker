"""What the user hung on a character or added to it goes to the character that takes its place (WOR-4574).

`HandOver(old, new)` runs while both are in the scene. It pairs the parts of the two by name (`_parts`). All other
objects below the old one are the user's: also another package (a weapon, a second character) with all that hangs on
it, and a copy that the user made of a part. Then:

- `new` takes the place of `old`, and the user's objects hang on the same part of it;
- the constraints (also the ones of a bone) and the drivers that only the old part has go to the new part;
- each pointer of the file to an old part goes to the new one: modifiers, constraints, drivers, the camera focus.
  Blender itself tells who points at the old parts (`bpy.data.user_map`).

`lost()` runs when the old character is gone: a text for each thing of the user that did not stay.
"""

from __future__ import annotations

import re
from collections import defaultdict
from typing import Iterable, Iterator

import bpy

from ..runtime.container_scope import own_objects
from . import picture

_COPY_NUMBER = re.compile(r"\.\d{3,}\Z")
_OURS = "starbreaker"
#: They hold the old character itself, or show it: not a thing of the user that points at it.
_HOLDERS = (bpy.types.Scene, bpy.types.Collection, bpy.types.Screen, bpy.types.WindowManager, bpy.types.WorkSpace)


def base_name(obj: bpy.types.Object) -> str:
    return _COPY_NUMBER.sub("", obj.name)


def is_ours(item) -> bool:
    return any(key.startswith(f"{_OURS}_") for key in item.keys())


def _by_name(objects: Iterable[bpy.types.Object]) -> dict[str, list[bpy.types.Object]]:
    found = defaultdict(list)
    for obj in sorted(objects, key=lambda o: o.name):
        found[base_name(obj)].append(obj)
    return found


def _parts(old: bpy.types.Object, new: bpy.types.Object) -> dict[bpy.types.Object, bpy.types.Object | None]:
    """Each object of the old character itself, with its partner in the new one (`None`: the new one has no such part)."""
    below = own_objects(old)[1:]
    new_parts = _by_name(own_objects(new)[1:])
    partner: dict[bpy.types.Object, bpy.types.Object | None] = {}
    for name, objects in _by_name(obj for obj in below if base_name(obj) in new_parts or is_ours(obj)).items():
        if name in new_parts:
            partner.update(zip(objects, new_parts[name]))  # one more than the new one has: a copy of the user
        else:
            partner.update(dict.fromkeys(objects))
    armature = picture.armature_of(old)
    if armature is not None:
        partner[armature] = picture.armature_of(new)
    of_the_user = {child for obj in below if obj not in partner for child in obj.children_recursive}
    return {old: new, **{obj: other for obj, other in partner.items() if obj not in of_the_user}}


def _drivers(item) -> list[bpy.types.FCurve]:
    data = getattr(item, "animation_data", None)
    return list(data.drivers) if data is not None else []


def _with_targets(constraints) -> Iterator[bpy.types.bpy_struct]:
    for constraint in constraints:
        yield constraint
        yield from getattr(constraint, "targets", ())  # an Armature constraint has a list


def _pointer_owners(user: bpy.types.ID) -> Iterator[bpy.types.bpy_struct]:
    """The parts of `user` that can point at an object."""
    for item in (user, getattr(user, "node_tree", None)):
        for curve in _drivers(item):
            for variable in curve.driver.variables:
                yield from variable.targets
    if isinstance(user, bpy.types.Camera):
        yield user.dof
    if isinstance(user, bpy.types.Object):
        yield from user.modifiers
        yield from _with_targets(user.constraints)
        for bone in user.pose.bones if user.pose is not None else ():
            yield from _with_targets(bone.constraints)
        if user.rigid_body_constraint is not None:
            yield user.rigid_body_constraint


def _move_pointers(owner: bpy.types.bpy_struct, partner: dict) -> None:
    """Each pointer of `owner` to an old part goes to its partner, also in its settings and its node inputs."""
    for prop in owner.bl_rna.properties:
        if prop.type != "POINTER" or prop.identifier == "rna_type":
            continue
        value = getattr(owner, prop.identifier)
        if isinstance(value, bpy.types.Object):
            if partner.get(value) is None or prop.is_readonly:
                continue
            # Blender makes a new hook matrix with a new object: then the hook pulls from another place.
            matrix = owner.matrix_inverse.copy() if isinstance(owner, bpy.types.HookModifier) else None
            setattr(owner, prop.identifier, partner[value])
            if matrix is not None:
                owner.matrix_inverse = matrix
        elif isinstance(value, bpy.types.bpy_struct) and not isinstance(value, bpy.types.ID):
            _move_pointers(value, partner)


def users_of(parts: Iterable[bpy.types.Object]) -> dict[bpy.types.Object, set[bpy.types.ID]]:
    """What points at each of `parts`, without these parts and what holds or shows them."""
    parts = set(parts)
    return {part: {user for user in users if user not in parts and not isinstance(user, _HOLDERS)}
            for part, users in bpy.data.user_map(subset=list(parts)).items()}


class HandOver:
    def __init__(self, old: bpy.types.Object, new: bpy.types.Object,
                 partner: dict[bpy.types.Object, bpy.types.Object | None] | None = None) -> None:
        """`partner`: the pairs of a ship, where names alone do not tell them; as the result of `_parts`. The materials
        of an old ship have no mark, so `lost` cannot tell the ones of the user."""
        self._materials_are_marked = partner is None
        self._lost: list[str] = []
        #: (the new part, its name, the names of the modifiers of the old part). The new part can get some later.
        self._modifiers: list[tuple[bpy.types.Object, str, list[str]]] = []
        self._partner = _parts(old, new) if partner is None else partner
        new.parent, new.parent_type, new.parent_bone = old.parent, old.parent_type, old.parent_bone
        new.matrix_parent_inverse = old.matrix_parent_inverse
        new.matrix_basis = old.matrix_basis
        for part, other in self._partner.items():
            if other is not None:
                self._copy_additions(part, other)
        for user in self._users():
            if user.library is not None:
                continue
            if isinstance(user, bpy.types.Object) and user.parent in self._partner:
                inverse = user.matrix_parent_inverse.copy()
                user.parent = self._nearest(user.parent)
                user.matrix_parent_inverse = inverse
            for owner in _pointer_owners(user):
                _move_pointers(owner, self._partner)
        #: What still points at an old part, by its session number: it can go with the old character.
        self._left = {user.session_uid: user.name for user in self._users()}

    def _users(self) -> set[bpy.types.ID]:
        return set().union(*users_of(self._partner).values())

    def _nearest(self, part: bpy.types.Object) -> bpy.types.Object:
        """The partner of `part`, or of its nearest parent that has one."""
        while self._partner.get(part) is None:
            part = part.parent
        return self._partner[part]

    def _copy_additions(self, part: bpy.types.Object, other: bpy.types.Object) -> None:
        name = base_name(part)
        self._copy_constraints(part, other, name)
        for bone in part.pose.bones if part.pose is not None else ():
            self._copy_constraints(bone, other.pose.bones.get(bone.name) if other.pose is not None else None, bone.name)
        for curve in _drivers(part):
            if any((c.data_path, c.array_index) == (curve.data_path, curve.array_index) for c in _drivers(other)):
                continue
            try:
                other.path_resolve(curve.data_path)
            except ValueError:  # it drives a thing that the new part does not have
                if _OURS not in curve.data_path.lower():
                    self._lost.append(f"the driver of {curve.data_path} on {name}")
                continue
            other.animation_data_create().drivers.from_existing(src_driver=curve)
        self._modifiers.append((other, name, [m.name for m in part.modifiers if not m.name.lower().startswith(_OURS)]))
        data, new_data = part.animation_data, other.animation_data
        if data is not None:
            known = {track.name for track in new_data.nla_tracks} if new_data is not None else set()
            self._lost += [f"the NLA track {track.name} of {name}" for track in data.nla_tracks if track.name not in known]
        for slot in part.material_slots if self._materials_are_marked else ():
            material = slot.material
            if material is not None and material.library is None and not is_ours(material):
                self._lost.append(f"the material {material.name} of {name}")

    def _copy_constraints(self, source, target, name: str) -> None:
        for constraint in source.constraints:
            if target is None:
                self._lost.append(f"the constraint {constraint.name} of {name}")
            elif target.constraints.get(constraint.name) is None:
                target.constraints.copy(constraint)

    def lost(self) -> list[str]:
        """The things of the user that did not stay. Only when the old character is gone and the new one is complete."""
        modifiers = [f"the modifier {modifier} of {name}" for other, name, names in self._modifiers
                     for modifier in names if other.modifiers.get(modifier) is None]
        in_use = {item.session_uid for item, users in bpy.data.user_map().items() if users} if self._left else set()
        links = [f"the link from {name} to a part of the character" for uid, name in self._left.items() if uid in in_use]
        return [*dict.fromkeys([*self._lost, *modifiers, *links])]
