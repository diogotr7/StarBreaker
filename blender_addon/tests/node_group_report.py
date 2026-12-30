"""``described``: a node group as JSON, for the fixtures that the exporter tests its groups with."""

from __future__ import annotations

import bpy


def value(socket: bpy.types.NodeSocket):
    """The value of an unlinked socket; an object or a material by its name."""
    if socket.is_linked or socket.hide_value or not hasattr(socket, "default_value"):
        return None
    item = socket.default_value
    return getattr(item, "name", item)


def described(group: bpy.types.NodeTree) -> dict:
    """A node group, for the test of its port in the exporter (``crates/starbreaker-nodes/tests/group_fixture``).

    Sockets by name: Blender 5.3 has other identifiers for the same sockets."""
    settings = ("data_type", "domain", "operation", "transform_space", "input_type")
    return {
        "name": group.name,
        "interface": [[item.in_out, item.identifier, item.name, item.socket_type] for item in group.interface.items_tree],
        "nodes": [{
            "name": node.name, "type": node.bl_idname, "location": list(node.location),
            "settings": {key: getattr(node, key) for key in settings if hasattr(node, key)},
            "inputs": [[s.name, s.bl_idname, value(s)] for s in node.inputs if s.enabled and not s.is_unavailable],
            "outputs": [[s.name, s.bl_idname] for s in node.outputs if s.enabled and not s.is_unavailable],
        } for node in group.nodes],
        # From the first to the last one made: Blender lists a new link at the end.
        "links": [[k.from_node.name, k.from_socket.name, k.to_node.name, k.to_socket.name] for k in group.links],
        "drivers": [
            [c.data_path, c.driver.expression, [[v.name, v.type, v.targets[0].id.name, v.targets[0].data_path] for v in c.driver.variables]]
            for c in (group.animation_data.drivers if group.animation_data else ())
        ],
    }
