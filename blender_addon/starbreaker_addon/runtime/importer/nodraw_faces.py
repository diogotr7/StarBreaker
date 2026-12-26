"""Take the NoDraw faces of a mesh out of the evaluated mesh (WOR-3495).

The game never draws a NoDraw submaterial. Such faces can lie exactly on the surface
that is drawn (a stencil sheet on a hull plate). A transparent material does not make
them harmless there: Cycles goes on from a transparent hit behind it, so it skips the
coincident plate and shows what is under the hull. The faces have to leave the mesh.

The library mesh stays as it is (``scene.blend`` links it, and another paint can draw the
same slot): the object carries a Geometry Nodes modifier, first in its stack, that
deletes the faces by slot index. ``hide_nodraw_faces`` runs after each visit of an object
(import, refresh, paint switch), also when the exporter finished all its slots, and is idempotent.

The exporter writes the same modifier and node group (``crates/starbreaker-nodes/src/face_modifiers.rs``). Change both
sides together.
"""

from __future__ import annotations

import bpy

from ..constants import NODRAW_FACES_MODIFIER, PROP_TEMPLATE_KEY


def _nodraw_slots(obj: bpy.types.Object) -> tuple[int, ...]:
    """The slots with a NoDraw material that at least one face of the mesh uses."""
    slots = {
        index
        for index, slot in enumerate(obj.material_slots)
        if slot.material is not None and slot.material.get(PROP_TEMPLATE_KEY) == "nodraw"
    }
    if not slots:
        return ()
    polygons = obj.data.polygons
    used = [0] * len(polygons)
    polygons.foreach_get("material_index", used)
    return tuple(sorted(slots.intersection(used)))


def _delete_group(slots: tuple[int, ...]) -> bpy.types.NodeTree:
    """The node group that deletes the faces of ``slots``; objects with the same slots share it."""
    name = f"{NODRAW_FACES_MODIFIER} {','.join(map(str, slots))}"
    group = bpy.data.node_groups.get(name)
    if group is not None:
        return group
    group = bpy.data.node_groups.new(name, "GeometryNodeTree")
    group.interface.new_socket("Geometry", in_out="INPUT", socket_type="NodeSocketGeometry")
    group.interface.new_socket("Geometry", in_out="OUTPUT", socket_type="NodeSocketGeometry")
    nodes, links = group.nodes, group.links
    geometry = nodes.new("NodeGroupInput").outputs[0]
    # By index: Material Selection reads the materials of the mesh data, not the object's slots.
    material_index = nodes.new("GeometryNodeInputMaterialIndex").outputs[0]
    for row, slot in enumerate(slots):
        compare = nodes.new("FunctionNodeCompare")
        compare.data_type = "INT"
        compare.operation = "EQUAL"
        compare.inputs["B"].default_value = slot
        compare.location = (200.0 * (row + 1), -200.0)
        links.new(material_index, compare.inputs["A"])
        delete = nodes.new("GeometryNodeDeleteGeometry")
        delete.domain = "FACE"
        delete.location = (200.0 * (row + 1), 0.0)
        links.new(geometry, delete.inputs["Geometry"])
        links.new(compare.outputs["Result"], delete.inputs["Selection"])
        geometry = delete.outputs["Geometry"]
    output = nodes.new("NodeGroupOutput")
    output.location = (200.0 * (len(slots) + 1), 0.0)
    links.new(geometry, output.inputs[0])
    return group


def hide_nodraw_faces(obj: bpy.types.Object) -> None:
    """Give ``obj`` the modifier that deletes its NoDraw faces, or remove it when it has none."""
    slots = _nodraw_slots(obj)
    modifier = obj.modifiers.get(NODRAW_FACES_MODIFIER)
    if not slots:
        if modifier is not None:
            obj.modifiers.remove(modifier)
        return
    if modifier is None:
        modifier = obj.modifiers.new(NODRAW_FACES_MODIFIER, "NODES")
        # First: a later modifier (the skin medium) adds faces with slot indices of its own.
        obj.modifiers.move(len(obj.modifiers) - 1, 0)
    modifier.node_group = _delete_group(slots)
