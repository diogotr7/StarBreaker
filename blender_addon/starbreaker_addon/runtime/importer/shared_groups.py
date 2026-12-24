"""Shared node groups that a paint table still uses (WOR-3626).

Materials share groups by name. A group of an older add-on is built again in place, and new sockets
cut the links of every material that uses it. The builder repairs the materials that it builds, but
it never builds the materials of a paint table (``runtime/paint_table.py``).

- ``tree_to_rebuild(tree)``: call it before you clear the sockets of a group that you found by name.
- ``group_base_name(name)``: compare group names with it. A group that stepped aside, or that came
  in with an appended package, has a Blender suffix.
"""

from __future__ import annotations

import re
from typing import Any

from ..paint_table import table_uses_group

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
