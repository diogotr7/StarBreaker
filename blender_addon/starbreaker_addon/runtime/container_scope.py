"""The empties that the exporter makes for the object containers (``interiors[]``) of a package. No bpy at import."""
from __future__ import annotations

import re
from typing import Any, Iterable

_BLENDER_SUFFIX = re.compile(r"\.\d{3,}$")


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
