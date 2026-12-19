"""The node group of a character's face controls (WOR-1670).

`ensure_group` makes `SB Character Controls <package>`: one output for each
colour or float control of `scene.json` (`face_controls.py`), from one node
inside the group, named by the control's id: an RGB node or a Value node.
The group gives the file's value as it is, also outside the control's range
(the panel shows the range of a value outside it; WOR-1670 review), so live = baked.
A control id is a node, socket and property name: Blender keeps 63
characters of a name (the longest id is far below that). The material builder
(`runtime/importer/translated.py`) links each input that has a control to the
output of the group (`control_socket`), as it links the palette group. A
slider writes the one node in the group (`control_node`): every material that
the control reaches changes, with no rebuild.

A pattern control (a texture slot that the character file fills) switches
images: each sample node of the slot keeps the names of its two images (the
file's and the engine default of the slot, `shader_graph.slot_defaults`) and
`set_pattern` puts one of them on the node. Its state is a property of the
group (`pattern_on`).

A new build whose controls differ (`face_controls.signature`) makes the
group again with the file's values; a material refresh keeps the values set.
"""

from __future__ import annotations

from typing import Any

import bpy

from .face_controls import COLOUR, FLOAT, PATTERN, Control, signature

GROUP_PREFIX = "SB Character Controls "
NODE_NAME = "SB Character Controls"
PROP_SIGNATURE = "starbreaker_controls_signature"
PROP_PATTERN = "starbreaker_pattern:"
PROP_PATTERN_CONTROL = "starbreaker_pattern_control"
PROP_PATTERN_GROUP = "starbreaker_pattern_group"
PROP_PATTERN_ON = "starbreaker_pattern_on"
PROP_PATTERN_OFF = "starbreaker_pattern_off"


def group_name(package_name: str) -> str:
    return f"{GROUP_PREFIX}{package_name}"


def find_group(package_name: str) -> Any:
    return bpy.data.node_groups.get(group_name(package_name))


def ensure_group(package_name: str, controls: list[Control]) -> Any:
    """The controls group of the package, made again only when the controls changed."""
    name = group_name(package_name)
    tree = bpy.data.node_groups.get(name)
    wanted = signature(controls)
    if tree is not None and tree.get(PROP_SIGNATURE) == wanted:
        return tree
    if tree is None:
        tree = bpy.data.node_groups.new(name, "ShaderNodeTree")
    tree.nodes.clear()
    tree.interface.clear()
    output = tree.nodes.new("NodeGroupOutput")
    for key in [k for k in tree.keys() if k.startswith(PROP_PATTERN)]:
        del tree[key]
    for row, control in enumerate(controls):
        if control.kind == PATTERN:
            tree[PROP_PATTERN + control.id] = bool(control.value)
            continue
        if control.kind == COLOUR:
            tree.interface.new_socket(control.id, in_out="OUTPUT", socket_type="NodeSocketColor")
            node = tree.nodes.new("ShaderNodeRGB")
            node.outputs[0].default_value = (*control.value, 1.0)
            source = node.outputs[0]
        else:
            tree.interface.new_socket(control.id, in_out="OUTPUT", socket_type="NodeSocketFloat")
            node = tree.nodes.new("ShaderNodeValue")
            node.outputs[0].default_value = control.value
            source = node.outputs[0]
        node.name = control.id
        node.label = control.id[:63]
        node.location = (-450, -row * 160)
        tree.links.new(source, output.inputs[control.id])
    tree[PROP_SIGNATURE] = wanted
    return tree


def control_node(tree: Any, control: Control) -> Any:
    """The node in the group that holds the value of `control` (an RGB or a Value node)."""
    return tree.nodes.get(control.id) if control.kind in (COLOUR, FLOAT) else None


def control_socket(nodes: Any, tree: Any, control: Control) -> Any:
    """The output of the controls group in a material tree for `control` (one group node per tree)."""
    node = next((n for n in nodes if n.bl_idname == "ShaderNodeGroup" and n.node_tree == tree), None)
    if node is None:
        node = nodes.new("ShaderNodeGroup")
        node.node_tree = tree
        node.name = node.label = NODE_NAME
    return node.outputs[control.id]


def pattern_on(tree: Any, control: Control) -> bool:
    return bool(tree.get(PROP_PATTERN + control.id, True))


def bind_pattern(node: Any, tree: Any, control: Control, image_on: Any, image_off: Any) -> None:
    """Give the sample node `node` the two images of the pattern control, and the image of its state."""
    node[PROP_PATTERN_CONTROL] = control.id
    node[PROP_PATTERN_GROUP] = tree.name
    node[PROP_PATTERN_ON] = image_on.name
    node[PROP_PATTERN_OFF] = image_off.name
    # The image not on the node has no user: without a fake user a purge or a save drops it.
    image_on.use_fake_user = image_off.use_fake_user = True
    node.image = image_on if pattern_on(tree, control) else image_off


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
