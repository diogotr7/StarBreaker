"""The node group of a character's face controls (WOR-1670).

The exporter writes `SB Character Controls <package>`: one output for each
colour or float control of `scene.json` (`face_controls.py`), from one node
inside the group, named by the control's id: an RGB node or a Value node.
The group gives the file's value as it is, also outside the control's range
(the panel shows the range of a value outside it; WOR-1670 review), so live = baked.
Each material input that has a control is linked to the output of the group. A
slider writes the one node in the group (`control_node`): every material that
the control reaches changes.

A pattern control (a texture slot that the character file fills) switches
images: each sample node of the slot has the names of its two images (the
file's and the engine default of the slot) and
`set_pattern` puts one of them on the node. Its state is a property of the
group (`pattern_on`).
"""

from __future__ import annotations

from typing import Any

import bpy

from .face_controls import COLOUR, FLOAT, Control

GROUP_PREFIX = "SB Character Controls "
PROP_PATTERN = "starbreaker_pattern:"
PROP_PATTERN_CONTROL = "starbreaker_pattern_control"
PROP_PATTERN_GROUP = "starbreaker_pattern_group"
PROP_PATTERN_ON = "starbreaker_pattern_on"
PROP_PATTERN_OFF = "starbreaker_pattern_off"


def group_name(package_name: str) -> str:
    return f"{GROUP_PREFIX}{package_name}"


def find_group(package_name: str) -> Any:
    return bpy.data.node_groups.get(group_name(package_name))


def control_node(tree: Any, control: Control) -> Any:
    """The node in the group that holds the value of `control` (an RGB or a Value node)."""
    return tree.nodes.get(control.id) if control.kind in (COLOUR, FLOAT) else None


def pattern_on(tree: Any, control: Control) -> bool:
    return bool(tree.get(PROP_PATTERN + control.id, True))


def set_pattern(tree: Any, control: Control, on: bool) -> int:
    """Switch the pattern of `control` on or off in each material. Returns the number of nodes changed."""
    tree[PROP_PATTERN + control.id] = bool(on)
    changed = 0
    for material in bpy.data.materials:
        node_tree = getattr(material, "node_tree", None)
        if node_tree is None:
            continue
        for node in node_tree.nodes:
            if node.get(PROP_PATTERN_CONTROL) != control.id or node.get(PROP_PATTERN_GROUP) != tree.name:
                continue
            image = bpy.data.images.get(node.get(PROP_PATTERN_ON if on else PROP_PATTERN_OFF) or "")
            if image is not None:
                node.image = image
                changed += 1
    return changed
