"""Which package objects an object container placed (no bpy calls).

``writer_anchor_name`` is the name the Rust ``.blend`` writer gives a container
anchor; ``container_member_names`` lists the objects below those anchors, and
``container_only_material_names`` the materials only those objects use.

A paint switch uses it (WOR-2032): in the game a paint item tints the vehicle
entity and its loadout, not what its object containers (``interiors[]``) place.
A container brush keeps the material and palette its .mtl authors, also when it
uses the exterior material file (the Clipper's headlight brushes keep
``drak_clipper_default`` colours under the Apis paint).
"""
from __future__ import annotations

import re
from typing import Any, Iterable

from .constants import PROP_INTERIOR_INDEX

_BLENDER_SUFFIX = re.compile(r"\.\d{3,}$")


def writer_anchor_name(interior: Any, index: int) -> str:
    """The name the Rust ``.blend`` writer gives a container anchor (``interior_parent_empty_name``)."""
    parent = interior.parent_entity_name
    base = f"interior_{parent}_{interior.name}" if parent else f"interior_{interior.name}"
    return f"{base}_{index:03d}"


def container_member_names(package_root: Any, interiors: Iterable[Any]) -> set[str]:
    """Names of the objects below an object-container anchor of this package.

    An anchor is the object marked with its interior index (``import_package``)
    or the empty named by the ``.blend`` writer (``scene.blend``)."""
    names = {writer_anchor_name(interior, index): index for index, interior in enumerate(interiors)}
    if not names:
        return set()
    members: set[str] = set()
    for obj in package_root.children_recursive:
        if obj.get(PROP_INTERIOR_INDEX) is None and _BLENDER_SUFFIX.sub("", obj.name) not in names:
            continue
        members.update(child.name for child in obj.children_recursive)
    return members


def container_only_material_names(package_root: Any, interiors: Iterable[Any]) -> set[str]:
    """Materials that only container objects of this package use: a palette-only
    paint leaves them alone (a material shared with the vehicle is repainted)."""
    members = container_member_names(package_root, interiors)
    if not members:
        return set()
    inside: set[str] = set()
    outside: set[str] = set()
    for obj in package_root.children_recursive:
        used = {slot.material.name for slot in obj.material_slots if slot.material is not None}
        (inside if obj.name in members else outside).update(used)
    return inside - outside
