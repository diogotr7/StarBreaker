"""Layered layout for a node tree that the shader graph emitter made.

``arrange(tree)`` puts each node in a column by its distance from the outputs
of the tree, so each link goes from left to right. It orders each column to
keep the links short, and it stacks the nodes with no overlap. The node sizes
are estimates: Blender knows the real sizes only after it has drawn the editor.
"""

from __future__ import annotations

from typing import Any

ROW_HEIGHT, HEADER_HEIGHT = 22.0, 34.0
COLUMN_GAP, ROW_GAP = 70.0, 28.0
DEFAULT_WIDTH = 140.0
#: Height of the buttons that a node type shows above its sockets.
_EXTRA_HEIGHT = {
    "ShaderNodeMath": 52.0, "ShaderNodeVectorMath": 28.0, "ShaderNodeTexImage": 150.0, "ShaderNodeMix": 82.0,
    "ShaderNodeMapRange": 82.0, "ShaderNodeClamp": 28.0, "ShaderNodeUVMap": 52.0, "ShaderNodeTangent": 52.0,
    "ShaderNodeVertexColor": 28.0, "ShaderNodeSeparateColor": 28.0, "ShaderNodeNormalMap": 52.0,
}
_SWEEPS = 6


def _visible(sockets: Any) -> list[Any]:
    return [s for s in sockets if getattr(s, "enabled", True) and not getattr(s, "hide", False)]


def node_size(node: Any) -> tuple[float, float]:
    height = HEADER_HEIGHT + _EXTRA_HEIGHT.get(node.bl_idname, 0.0) + ROW_HEIGHT * len(_visible(node.outputs))
    for socket in _visible(node.inputs):
        open_vector = getattr(socket, "type", "") == "VECTOR" and not socket.is_linked
        height += ROW_HEIGHT * (4 if open_vector else 1)
    return float(getattr(node, "width", DEFAULT_WIDTH)), height


def arrange(tree: Any) -> None:
    nodes = {node.name: node for node in tree.nodes if node.bl_idname != "NodeFrame"}
    if not nodes:
        return
    users: dict[str, list[str]] = {name: [] for name in nodes}
    makers: dict[str, list[str]] = {name: [] for name in nodes}
    for link in tree.links:
        if link.from_node.name in nodes and link.to_node.name in nodes:
            users[link.from_node.name].append(link.to_node.name)
            makers[link.to_node.name].append(link.from_node.name)

    # Column: the longest path to a node with no user. Not recursive: a parallax graph is deep.
    column: dict[str, int] = {}
    for start in nodes:
        stack = [start]
        while stack:
            name = stack[-1]
            waiting = [user for user in users[name] if user not in column]
            if waiting:
                stack.extend(waiting)
            else:
                column[name] = 1 + max((column[user] for user in users[name]), default=-1)
                stack.pop()
    columns: dict[int, list[str]] = {}
    for name in nodes:
        columns.setdefault(column[name], []).append(name)

    # Order in the column: the mean position of the neighbours, from each side in turn.
    row = {name: index for names in columns.values() for index, name in enumerate(names)}
    for sweep in range(_SWEEPS):
        neighbours = users if sweep % 2 == 0 else makers
        for index in sorted(columns, reverse=sweep % 2 == 1):
            names = columns[index]

            def weight(name: str) -> float:
                near = [row[other] / max(1, len(columns[column[other]])) for other in neighbours[name]]
                return sum(near) / len(near) if near else row[name] / max(1, len(names))

            names.sort(key=weight)
            for position, name in enumerate(names):
                row[name] = position

    sizes = {name: node_size(node) for name, node in nodes.items()}
    x = 0.0
    centre: dict[str, float] = {}
    where: dict[str, tuple[float, float]] = {}
    for index in sorted(columns):
        names = columns[index]
        width = max(sizes[name][0] for name in names)
        x -= width + COLUMN_GAP
        wanted = {}
        for name in names:
            near = [centre[user] for user in users[name] if user in centre]
            wanted[name] = sum(near) / len(near) if near else 0.0
        top: float | None = None
        placed = {}
        for name in names:
            y = wanted[name] + sizes[name][1] / 2
            if top is not None:
                y = min(y, top - ROW_GAP)
            placed[name] = y
            top = y - sizes[name][1]
        shift = sum(wanted[name] - (placed[name] - sizes[name][1] / 2) for name in names) / len(names)
        for name in names:
            y = placed[name] + shift
            where[name] = (x + (width - sizes[name][0]) / 2, y)
            centre[name] = y - sizes[name][1] / 2

    # One write for all nodes: Blender does work for each write of one position.
    flat = [0.0] * (2 * len(tree.nodes))
    tree.nodes.foreach_get("location", flat)
    for index, node in enumerate(tree.nodes):
        if node.name in where:
            flat[2 * index], flat[2 * index + 1] = where[node.name]
    tree.nodes.foreach_set("location", flat)
