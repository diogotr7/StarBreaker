"""The components of a vector that a node tree reads, with no Separate XYZ that has a free output.

Cycles keeps the values of one material in 255 places of its stack. A node gets a place for each
output that is in use, and the place is free again after the last node that reads it. Separate XYZ
gets a place for all three (``SeparateXYZNode::compile``), and a component that no node reads is never
free again. A relief decal lost up to 117 places in this way, and Cycles then draws it black
("out of SVM stack space", WOR-4053). A dot product with an axis has one output, with the same value.

The exporter's side is ``crates/starbreaker-nodes/src/emit/axes.rs``: change both together.
"""

from __future__ import annotations

from typing import Any


def read_used_axes(tree: Any) -> None:
    """Put a dot product for each component in use in place of a Separate XYZ that has a free output."""
    for node in [node for node in tree.nodes if node.bl_idname == "ShaderNodeSeparateXYZ"]:
        used = [(axis, output) for axis, output in enumerate(node.outputs) if output.is_linked]
        if len(used) == 3:
            continue
        vector = node.inputs[0]
        for axis, output in used:
            dot = tree.nodes.new("ShaderNodeVectorMath")
            dot.operation, dot.label = "DOT_PRODUCT", node.label
            dot.inputs[1].default_value = tuple(float(axis == other) for other in range(3))
            if vector.is_linked:
                tree.links.new(vector.links[0].from_socket, dot.inputs[0])
            else:
                dot.inputs[0].default_value = tuple(vector.default_value)
            for link in list(output.links):
                tree.links.new(dot.outputs[1], link.to_socket)
        tree.nodes.remove(node)
