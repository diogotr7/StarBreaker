"""Shared node groups that a paint table still uses (WOR-3626).

Materials share groups by name. A group of an older add-on is built again in place, and new sockets
cut the links of every material that uses it. The builder repairs the materials that it builds, but
it never builds the materials of a paint table (``runtime/paint_table.py``).

- ``tree_to_rebuild(tree)``: call it before you clear the sockets of a group that you found by name.
- ``group_base_name(name)``: compare group names with it. A group that stepped aside, or that came
  in with an appended package, has a Blender suffix.
- ``merge_double_groups()``: call it after an append, before a build. The builders look for a shared
  group by its exact name, so a second ``SB To Principled Standard.001`` is one they do not know.
"""

from __future__ import annotations

import re
from typing import Any

import bpy

from ..paint_table import table_uses_group

#: The palette tint of a decal. Its builder knows it by its name and nodes: it has no stamp.
TINT_DECAL_ADAPTOR_GROUP = "SB_Tint_Decal_Adaptor"
_BLENDER_SUFFIX = re.compile(r"\.\d{3,}$")


def group_base_name(name: str) -> str:
    return _BLENDER_SUFFIX.sub("", name)


def tree_to_rebuild(tree: Any) -> Any:
    """``tree``, or ``None`` when a table material uses it: it then has a name with a Blender suffix,
    its content and users stay, and the caller makes a new group with the free name."""
    if tree is None or not table_uses_group(tree):
        return tree
    tree.name = f"{group_base_name(tree.name)}.001"  # Blender takes the next free number
    return None


def merge_double_groups() -> int:
    """Move the users of each double of a stamped group to one group, and remove the double.

    A double has the same name without the Blender suffix, the same stamp (the custom properties of
    the builder) and reads the same images, objects and groups. An image counts by its file name: two
    exports hold the same texture in two folders. A group with no stamp is not ours, and one of
    another version waits for its builder. Returns the number of removed groups."""
    kept: dict[Any, Any] = {}
    doubles = []
    signatures: dict[Any, Any] = {}
    # The exact name before .001: it is the name that the builders look for.
    for tree in sorted((t for t in bpy.data.node_groups if t.library is None), key=lambda t: (len(t.name), t.name)):
        stamped = any(key.startswith("starbreaker_") for key in tree.keys())
        if not stamped and group_base_name(tree.name) != TINT_DECAL_ADAPTOR_GROUP:
            continue
        first = kept.setdefault(_signature(tree, signatures), tree)
        if first != tree:
            doubles.append((tree, first))
    for tree, first in doubles:
        tree.user_remap(first)
    if doubles:
        bpy.data.batch_remove([tree for tree, _first in doubles])
    return len(doubles)


def _signature(tree: Any, known: dict[Any, Any]) -> Any:
    if tree not in known:
        reads = []
        for node in tree.nodes:
            image, target, group = (getattr(node, name, None) for name in ("image", "object", "node_tree"))
            reads.append((
                node.bl_idname,
                image and (bpy.path.basename(image.filepath) or image.name),
                target and target.as_pointer(),
                group and _signature(group, known),
            ))
        stamp = sorted((key, repr(value)) for key, value in tree.items() if key.startswith("starbreaker_"))
        known[tree] = hash((tree.bl_idname, group_base_name(tree.name), tuple(stamp), tuple(reads), len(tree.links)))
    return known[tree]
