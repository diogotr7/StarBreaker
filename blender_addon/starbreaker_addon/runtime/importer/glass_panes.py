"""Move the outer and the inner pane of a window apart (WOR-3667).

The game models both panes of a canopy at the same place, with opposite normals, and draws
each with ``CullMode = Back``. In Cycles the back face of a culled pane is see-through, but a
ray that hits the inner pane first goes on behind it and skips the outer pane that lies on it:
no glass is drawn there (streaks, squares, thin lines). Which pane it hits first is rounding.

Each pane therefore moves ``GLASS_PANE_OFFSET`` along its own normal: the outer pane out, the
inner pane in, so a ray always meets the pane that faces it first. No search for pairs.

As in ``nodraw_faces.py`` the library mesh stays as it is: the object carries a Geometry
Nodes modifier that moves the vertices of the glass slots. A vertex that a frame face shares
with the glass moves too, so no gap opens there. ``separate_glass_panes`` runs after each
slot rebuild (import, refresh, paint switch) and is idempotent.

The exporter writes the same modifier and node group (``crates/starbreaker-nodes/src/face_modifiers.rs``). Change both
sides together.
"""

from __future__ import annotations

import json

import bpy

from ..constants import (
    GLASS_PANE_OFFSET,
    GLASS_PANES_MODIFIER,
    NODRAW_FACES_MODIFIER,
    PROP_SHADER_FAMILY,
    PROP_SUBMATERIAL_JSON,
)


def _is_culled_glass(material: bpy.types.Material | None) -> bool:
    if material is None or material.get(PROP_SHADER_FAMILY) != "GlassPBR":
        return False
    alpha_config = json.loads(material.get(PROP_SUBMATERIAL_JSON, "{}")).get("alpha_config")
    return isinstance(alpha_config, dict) and alpha_config.get("cull_back") is True


def _glass_slots(obj: bpy.types.Object) -> tuple[int, ...]:
    """The slots with a culled glass material that at least one face of the mesh uses."""
    slots = {index for index, slot in enumerate(obj.material_slots) if _is_culled_glass(slot.material)}
    if not slots:
        return ()
    polygons = obj.data.polygons
    used = [0] * len(polygons)
    polygons.foreach_get("material_index", used)
    return tuple(sorted(slots.intersection(used)))


def _offset_group(slots: tuple[int, ...]) -> bpy.types.NodeTree:
    """The node group that moves the faces of ``slots``; objects with the same slots share it."""
    name = f"{GLASS_PANES_MODIFIER} {','.join(map(str, slots))}"
    group = bpy.data.node_groups.get(name)
    if group is not None:
        return group
    group = bpy.data.node_groups.new(name, "GeometryNodeTree")
    group.interface.new_socket("Geometry", in_out="INPUT", socket_type="NodeSocketGeometry")
    group.interface.new_socket("Geometry", in_out="OUTPUT", socket_type="NodeSocketGeometry")
    nodes, links = group.nodes, group.links
    # By index: Material Selection reads the materials of the mesh data, not the object's slots.
    material_index = nodes.new("GeometryNodeInputMaterialIndex").outputs[0]
    selected = None
    for row, slot in enumerate(slots):
        compare = nodes.new("FunctionNodeCompare")
        compare.data_type = "INT"
        compare.operation = "EQUAL"
        compare.inputs["B"].default_value = slot
        compare.location = (200.0, -200.0 * (row + 1))
        links.new(material_index, compare.inputs["A"])
        if selected is None:
            selected = compare.outputs["Result"]
            continue
        either = nodes.new("FunctionNodeBooleanMath")
        either.operation = "OR"
        either.location = (400.0, -200.0 * (row + 1))
        links.new(selected, either.inputs[0])
        links.new(compare.outputs["Result"], either.inputs[1])
        selected = either.outputs[0]
    # Compare on the faces: on a vertex between two slots the index would be a mix of both.
    on_faces = nodes.new("GeometryNodeFieldOnDomain")
    on_faces.data_type = "BOOLEAN"
    on_faces.domain = "FACE"
    on_faces.location = (600.0, -200.0)
    links.new(selected, on_faces.inputs[0])
    normal = nodes.new("GeometryNodeInputNormal")
    normal.location = (400.0, 200.0)
    offset = nodes.new("ShaderNodeVectorMath")
    offset.operation = "SCALE"
    offset.inputs["Scale"].default_value = GLASS_PANE_OFFSET
    offset.location = (600.0, 200.0)
    links.new(normal.outputs[0], offset.inputs[0])
    move = nodes.new("GeometryNodeSetPosition")
    move.location = (800.0, 0.0)
    links.new(nodes.new("NodeGroupInput").outputs[0], move.inputs["Geometry"])
    links.new(on_faces.outputs[0], move.inputs["Selection"])
    links.new(offset.outputs[0], move.inputs["Offset"])
    output = nodes.new("NodeGroupOutput")
    output.location = (1000.0, 0.0)
    links.new(move.outputs[0], output.inputs[0])
    return group


def separate_glass_panes(obj: bpy.types.Object) -> None:
    """Give ``obj`` the modifier that moves its glass panes, or remove it when it has none."""
    slots = _glass_slots(obj)
    modifier = obj.modifiers.get(GLASS_PANES_MODIFIER)
    if not slots:
        if modifier is not None:
            obj.modifiers.remove(modifier)
        return
    if modifier is None:
        modifier = obj.modifiers.new(GLASS_PANES_MODIFIER, "NODES")
        # Before a modifier that adds faces with slot indices of its own (the skin medium).
        first = 1 if obj.modifiers[0].name == NODRAW_FACES_MODIFIER else 0
        obj.modifiers.move(len(obj.modifiers) - 1, first)
    modifier.node_group = _offset_group(slots)
