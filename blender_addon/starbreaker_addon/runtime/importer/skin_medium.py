"""Render the skin meshes of one skeleton as one random-walk medium (WOR-2292).

Cycles random-walk subsurface scatters only inside the object a path starts in. A
character's head, body, teeth and eyes are separate objects, so the walk stops at the
open edge where two meet and a dark line shows (the neck seam). The game's
LIGHTINGMODEL_SKIN is a screen-space blur that does not see objects at all.

The rule: within the meshes deformed by one armature, every mesh whose material scatters
by random walk (a Principled BSDF with a random-walk method and some subsurface weight;
the physical property, not a name) is a member. The member with the most vertices is the
host. A Geometry Nodes modifier, last on the host, joins each other member's evaluated
mesh (armature, zone and shape-key results included) with its own slot materials. The
sources keep their objects, data and materials, so face sliders, outfits and hiding still
work on them; drivers keep them out of every ray while the host renders them:

- a source hidden from render (``hide_render``, e.g. under a helmet) leaves the join;
- a hidden host lets every source render itself again.

``SkinMediumMixin.apply_skin_media`` is idempotent and runs after every import and
material refresh.
"""

from __future__ import annotations

import bpy

from ..constants import PROP_SKIN_MEDIUM_HOST, SKIN_MEDIUM_MODIFIER

_RAY_VISIBILITY = (
    "visible_camera",
    "visible_diffuse",
    "visible_glossy",
    "visible_transmission",
    "visible_volume_scatter",
    "visible_shadow",
)
_SLOT_ATTRIBUTE = "starbreaker_skin_medium_slot"


def _tree_scatters(tree: bpy.types.NodeTree | None, seen: set[str]) -> bool:
    if tree is None or tree.name in seen:
        return False
    seen.add(tree.name)
    for node in tree.nodes:
        if node.bl_idname == "ShaderNodeBsdfPrincipled":
            if not str(getattr(node, "subsurface_method", "")).startswith("RANDOM_WALK"):
                continue
            weight = node.inputs.get("Subsurface Weight")
            if weight is not None and (weight.is_linked or weight.default_value > 0.0):
                return True
        elif node.bl_idname == "ShaderNodeGroup" and _tree_scatters(node.node_tree, seen):
            return True
    return False


def _scatters(material: bpy.types.Material | None, cache: dict[str, bool]) -> bool:
    if material is None or not material.use_nodes:
        return False
    if material.name not in cache:
        cache[material.name] = _tree_scatters(material.node_tree, set())
    return cache[material.name]


def _armature(obj: bpy.types.Object) -> bpy.types.Object | None:
    for modifier in obj.modifiers:
        if modifier.type == "ARMATURE" and modifier.object is not None:
            return modifier.object
    return None


def _media(objects: list[bpy.types.Object]) -> list[tuple[bpy.types.Object, list[bpy.types.Object]]]:
    """(host, sources) for every armature that deforms two or more scattering meshes."""
    cache: dict[str, bool] = {}
    groups: dict[str, list[bpy.types.Object]] = {}
    for obj in objects:
        if obj.type != "MESH":
            continue
        armature = _armature(obj)
        if armature is None or not any(_scatters(slot.material, cache) for slot in obj.material_slots):
            continue
        groups.setdefault(armature.name, []).append(obj)
    media = []
    for members in groups.values():
        if len(members) < 2:
            continue
        host = max(members, key=lambda o: (len(o.data.vertices), o.name))
        media.append((host, sorted((o for o in members if o is not host), key=lambda o: o.name)))
    return media


def _hidden_driver(owner: bpy.types.ID, path: str, target: bpy.types.Object, expression: str) -> None:
    """Drive ``owner.path`` from ``target.hide_render`` (a simple expression: no Python)."""
    driver = owner.driver_add(path).driver
    driver.type = "SCRIPTED"
    while driver.variables:
        driver.variables.remove(driver.variables[0])
    var = driver.variables.new()
    var.name = "hidden"
    var.type = "SINGLE_PROP"
    var.targets[0].id_type = "OBJECT"
    var.targets[0].id = target
    var.targets[0].data_path = "hide_render"
    driver.expression = expression


def _source_branch(group: bpy.types.NodeTree, source: bpy.types.Object, row: int) -> bpy.types.NodeSocket:
    """The source's evaluated mesh in host space with its slot materials; empty when hidden."""
    nodes, links = group.nodes, group.links
    y = -300.0 * row
    info = nodes.new("GeometryNodeObjectInfo")
    info.transform_space = "RELATIVE"
    info.inputs["Object"].default_value = source
    info.location = (-1200.0, y)
    # Each Set Material changes the material index, so pick the faces by the index they
    # came with, kept in an attribute for the length of the chain.
    store = nodes.new("GeometryNodeStoreNamedAttribute")
    store.data_type = "INT"
    store.domain = "FACE"
    store.inputs["Name"].default_value = _SLOT_ATTRIBUTE
    links.new(info.outputs["Geometry"], store.inputs["Geometry"])
    links.new(nodes.new("GeometryNodeInputMaterialIndex").outputs[0], store.inputs["Value"])
    geometry = store.outputs["Geometry"]
    for index, slot in enumerate(source.material_slots):
        if slot.material is None:
            continue
        slot_index = nodes.new("GeometryNodeInputNamedAttribute")
        slot_index.data_type = "INT"
        slot_index.inputs["Name"].default_value = _SLOT_ATTRIBUTE
        compare = nodes.new("FunctionNodeCompare")
        compare.data_type = "INT"
        compare.operation = "EQUAL"
        links.new(slot_index.outputs["Attribute"], compare.inputs["A"])
        compare.inputs["B"].default_value = index
        set_material = nodes.new("GeometryNodeSetMaterial")
        set_material.inputs["Material"].default_value = slot.material
        links.new(geometry, set_material.inputs["Geometry"])
        links.new(compare.outputs["Result"], set_material.inputs["Selection"])
        geometry = set_material.outputs["Geometry"]
    remove = nodes.new("GeometryNodeRemoveAttribute")
    remove.inputs["Name"].default_value = _SLOT_ATTRIBUTE
    links.new(geometry, remove.inputs["Geometry"])
    switch = nodes.new("GeometryNodeSwitch")
    switch.input_type = "GEOMETRY"
    switch.name = f"Show {source.name}"
    switch.location = (400.0, y)
    links.new(remove.outputs["Geometry"], switch.inputs["True"])
    _hidden_driver(group, f'nodes["{switch.name}"].inputs["Switch"].default_value', source, "1 - hidden")
    return switch.outputs["Output"]


def _medium_group(host: bpy.types.Object, sources: list[bpy.types.Object]) -> bpy.types.NodeTree:
    name = f"{SKIN_MEDIUM_MODIFIER} {host.name}"
    group = bpy.data.node_groups.get(name)
    if group is None:
        group = bpy.data.node_groups.new(name, "GeometryNodeTree")
        group.interface.new_socket("Geometry", in_out="INPUT", socket_type="NodeSocketGeometry")
        group.interface.new_socket("Geometry", in_out="OUTPUT", socket_type="NodeSocketGeometry")
    group.animation_data_clear()
    group.nodes.clear()
    group_in = group.nodes.new("NodeGroupInput")
    group_out = group.nodes.new("NodeGroupOutput")
    join = group.nodes.new("GeometryNodeJoinGeometry")
    group_out.location = (900.0, 0.0)
    join.location = (700.0, 0.0)
    # The multi-input lists its links newest first: link the host last so its faces come
    # first and keep material indices 0..N-1, which the host's object-linked slots override.
    for row, source in enumerate(sources, start=1):
        group.links.new(_source_branch(group, source, row), join.inputs[0])
    group.links.new(group_in.outputs[0], join.inputs[0])
    group.links.new(join.outputs[0], group_out.inputs[0])
    return group


def _set_host(host: bpy.types.Object, sources: list[bpy.types.Object]) -> None:
    modifier = host.modifiers.get(SKIN_MEDIUM_MODIFIER)
    if modifier is None:
        modifier = host.modifiers.new(SKIN_MEDIUM_MODIFIER, "NODES")
    last = len(host.modifiers) - 1
    index = host.modifiers.find(SKIN_MEDIUM_MODIFIER)
    if index != last:  # after the armature: the sources come in already posed
        host.modifiers.move(index, last)
    modifier.node_group = _medium_group(host, sources)


def _clear_host(obj: bpy.types.Object) -> None:
    modifier = obj.modifiers.get(SKIN_MEDIUM_MODIFIER)
    if modifier is None:
        return
    group = modifier.node_group
    obj.modifiers.remove(modifier)
    if group is not None and group.users == 0:
        bpy.data.node_groups.remove(group)


def _set_source(source: bpy.types.Object, host: bpy.types.Object) -> None:
    for path in _RAY_VISIBILITY:
        _hidden_driver(source, path, host, "hidden")
    source[PROP_SKIN_MEDIUM_HOST] = host.name


def _clear_source(obj: bpy.types.Object) -> None:
    if PROP_SKIN_MEDIUM_HOST not in obj:
        return
    for path in _RAY_VISIBILITY:
        obj.driver_remove(path)
        setattr(obj, path, True)
    del obj[PROP_SKIN_MEDIUM_HOST]


def apply_skin_media(package_root: bpy.types.Object) -> None:
    """Join each skeleton's random-walk skin meshes into one render medium (idempotent)."""
    objects = [package_root, *package_root.children_recursive]
    media = _media(objects)
    hosts = {host.name for host, _ in media}
    sources = {source.name for _, members in media for source in members}
    for obj in objects:
        if obj.name not in hosts:
            _clear_host(obj)
        if obj.name not in sources:
            _clear_source(obj)
    for host, members in media:
        _set_host(host, members)
        for source in members:
            _set_source(source, host)


class SkinMediumMixin:
    """Importer pass: the skin media of a package (see the module doc)."""

    def apply_skin_media(self, package_root: bpy.types.Object) -> None:
        apply_skin_media(package_root)
