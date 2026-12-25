"""Probe for ``test_skin_medium_blender.py`` (WOR-2292): one random-walk medium per skeleton.

blender -b --factory-startup --python skin_medium_blender_probe.py -- <result.json>

A synthetic character: a body (two material slots linked to the object, as the material
refresh leaves them), a head that meets it, teeth (skin) and a cloth piece (no
subsurface), all on one armature. Writes what the evaluated scene shows after
``skin_medium.apply_skin_media``.
"""

from __future__ import annotations

import json
import sys
from pathlib import Path

import bpy

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from starbreaker_addon.runtime.importer import skin_medium  # noqa: E402

out = Path(sys.argv[sys.argv.index("--") + 1:][0])


def material(name: str, subsurface: float) -> bpy.types.Material:
    mat = bpy.data.materials.new(name)
    mat.use_nodes = True
    principled = mat.node_tree.nodes["Principled BSDF"]
    principled.inputs["Subsurface Weight"].default_value = subsurface
    principled.subsurface_method = "RANDOM_WALK"
    return mat


def grid(name: str, z: float, rows: int, slots: list[bpy.types.Material], parent) -> bpy.types.Object:
    """A strip of `rows` quads at height `z`; quad i takes slot i % len(slots)."""
    verts = [(x, 0.0, z + r * 0.1) for r in range(rows + 1) for x in (0.0, 0.1)]
    faces = [(2 * r, 2 * r + 1, 2 * r + 3, 2 * r + 2) for r in range(rows)]
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata(verts, [], faces)
    for _ in slots:
        mesh.materials.append(bpy.data.materials.new(f"{name} data"))  # what the library mesh carries
    for i, poly in enumerate(mesh.polygons):
        poly.material_index = i % len(slots)
    obj = bpy.data.objects.new(name, mesh)
    bpy.context.scene.collection.objects.link(obj)
    obj.parent = parent
    for slot, mat in zip(obj.material_slots, slots):
        slot.link = "OBJECT"
        slot.material = mat
    modifier = obj.modifiers.new("StarBreaker Armature", "ARMATURE")
    modifier.object = armature
    return obj


root = bpy.data.objects.new("root", None)
bpy.context.scene.collection.objects.link(root)
armature = bpy.data.objects.new("Armature", bpy.data.armatures.new("Armature"))
bpy.context.scene.collection.objects.link(armature)
armature.parent = root

skin_torso, cloth = material("torso", 1.0), material("bra", 0.0)
skin_head, skin_teeth = material("head", 1.0), material("teeth", 1.0)
body = grid("body", 0.0, 6, [skin_torso, cloth], root)
head = grid("head", 0.6, 2, [skin_head], root)
teeth = grid("teeth", 0.9, 1, [skin_teeth], root)
garment = grid("garment", 0.0, 2, [cloth], root)
head.location.x = 0.5  # a source away from the host's origin still lands where it is

report: dict = {"blender": bpy.app.version_string}


def faces(obj: bpy.types.Object) -> list[tuple[str, float]]:
    """(material name, lowest z in world space) of each evaluated face of `obj`."""
    ev = obj.evaluated_get(bpy.context.evaluated_depsgraph_get())
    mesh = ev.data
    slots = [s.material.name if s.material else None for s in ev.material_slots]
    mats = [m.name if m else None for m in mesh.materials]
    rows = []
    for poly in mesh.polygons:
        index = poly.material_index
        name = slots[index] if index < len(slots) else mats[index]
        z = min((ev.matrix_world @ mesh.vertices[v].co).z for v in poly.vertices)
        x = min((ev.matrix_world @ mesh.vertices[v].co).x for v in poly.vertices)
        rows.append((name, round(z, 4), round(x, 4)))
    return sorted(rows, key=lambda r: (r[1], r[2], r[0] or ""))


def rays(obj: bpy.types.Object) -> bool:
    ev = obj.evaluated_get(bpy.context.evaluated_depsgraph_get())
    return any(getattr(ev, a) for a in ("visible_camera", "visible_diffuse", "visible_glossy",
                                       "visible_transmission", "visible_volume_scatter", "visible_shadow"))


def state(tag: str) -> None:
    bpy.context.view_layer.update()
    report[tag] = {
        "body_faces": faces(body),
        "rays": {o.name: rays(o) for o in (body, head, teeth, garment)},
        "modifiers": {o.name: [m.name for m in o.modifiers] for o in (body, head, teeth, garment)},
        "last_modifier": body.modifiers[-1].name,
    }


def value(socket: bpy.types.NodeSocket):
    """The value of an unlinked socket; an object or a material by its name."""
    if socket.is_linked or socket.hide_value or not hasattr(socket, "default_value"):
        return None
    item = socket.default_value
    return getattr(item, "name", item)


def described(group: bpy.types.NodeTree) -> dict:
    """The medium's node group, for the exporter's port (``crates/starbreaker-nodes/src/skin_medium.rs``).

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
            for c in group.animation_data.drivers
        ],
    }


skin_medium.apply_skin_media(root)
state("joined")
report["group"] = described(body.modifiers[-1].node_group)
skin_medium.apply_skin_media(root)  # a second material refresh
state("again")
head.hide_render = True  # a helmet covers the head (armour_scene._set_hidden)
state("head_hidden")
head.hide_render = False
body.hide_render = True  # the host hidden: the others render themselves
state("body_hidden")
body.hide_render = False
teeth.material_slots[0].material = skin_head  # a refresh gives a new material
skin_medium.apply_skin_media(root)
state("rematerialled")
out.write_text(json.dumps(report, indent=1), encoding="utf-8")
