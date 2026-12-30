"""The objects of a package, what a duplicate must not share with it, and the empties that the exporter makes for its
object containers (``interiors[]``).
No bpy at import."""
from __future__ import annotations

import re
from typing import Any, Iterable

from .constants import PROP_PACKAGE_ROOT

_BLENDER_SUFFIX = re.compile(r"\.\d{3,}$")


def own_objects(package_root: Any) -> list[Any]:
    """The objects of this package, without the ones of another package parented under it."""
    objects = [package_root, *package_root.children_recursive]
    other = {child for obj in objects[1:] if obj.get(PROP_PACKAGE_ROOT) for child in (obj, *obj.children_recursive)}
    return [obj for obj in objects if obj not in other] if other else objects


def separate_lamp_data(package_root: Any, objects: Iterable[Any]) -> None:
    """Give the lamps of this package their own data where a lamp among ``objects`` of another package has the same.
    A linked duplicate of a ship (Alt D) shares it, and the passes write in it: the camera fade, the shadow, the sampling."""
    own = [obj for obj in own_objects(package_root) if obj.type == "LIGHT"]
    shared = {obj.data for obj in set(objects).difference(own) if obj.type == "LIGHT"}
    for lamp in own:
        if lamp.data in shared:
            lamp.data = lamp.data.copy()


def own_registry(package_root: Any, name: str) -> Any:
    """The list of materials ``name`` of the package root, to write in it. The exporter puts the list in a text (WOR-4551), and a
    duplicate of the ship points at the same text: then this ship gets a copy of it first. An older file has a group, which is
    always of its own."""
    registry = package_root[name]
    if hasattr(registry, "use_fake_user") and (registry.library is not None or registry.users - registry.use_fake_user > 1):
        package_root[name] = registry = registry.copy()
    return registry


def writer_anchor_name(interior: Any, index: int) -> str:
    """The name the Rust ``.blend`` writer gives a container anchor (``interior_parent_empty_name``)."""
    parent = interior.parent_entity_name
    base = f"interior_{parent}_{interior.name}" if parent else f"interior_{interior.name}"
    return f"{base}_{index:03d}"


def interior_anchor(objects: list[Any], index: int, interior: Any) -> Any:
    """The empty of ``interiors[index]`` among ``objects``, or ``None``. An appended one can have a Blender suffix."""
    name = writer_anchor_name(interior, index)
    return next((obj for obj in objects if obj.type == "EMPTY" and _BLENDER_SUFFIX.sub("", obj.name) == name), None)


def container_member_names(package_root: Any, interiors: Iterable[Any]) -> set[str]:
    """Names of the objects below an object-container anchor of this package."""
    names = {writer_anchor_name(interior, index) for index, interior in enumerate(interiors)}
    members: set[str] = set()
    for obj in package_root.children_recursive if names else ():
        if _BLENDER_SUFFIX.sub("", obj.name) in names:
            members.update(child.name for child in obj.children_recursive)
    return members
