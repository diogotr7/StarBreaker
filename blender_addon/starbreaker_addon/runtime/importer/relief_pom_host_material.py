"""A translated relief-only POM decal drawn as its host's material (WOR-1388).

In the game a relief-only MeshDecal POM (``_mesh_decal_pom_is_control_only``) writes its
normal, diffuse and reflectance over the G-buffer of the host under it (``MeshDecalZPassPS``
-> ``SetGBufferBlending``, an alpha-over on each target, WOR-1400). The host keeps its own
texture and gloss; lighting then runs on the blended normal, so the slopes of a recess turn
away from the light and go dark. Cycles has no G-buffer, so the decal face shades as a copy of
the host material with the decal graph in it:

- albedo = host albedo * lerp(1, decal albedo, coverage), and the reflectance takes the same
  factor: without it a dark seam on a hull that is nearly all reflection stays white
  (WOR-3690). For an Illum decal the game multiplies the lit frame (WOR-3529);
- normal = normalize(lerp(host normal, decal normal, coverage))
- every other surface value stays the host's;
- ``coverage = alpha * (1 - discard)`` of the decal; outside it, and for any ray that is not
  a camera ray, the face is clear (the host face under it renders, and casts the shadow).

The exporter binds each decal face to the host under it in the mesh asset
(``docs/decomposed-export-contract.md``, "Decal host split", WOR-2500): the face keeps its own
corner values in the graph layers, and the ``starbreaker_decal_host_*`` layers hold the host's
(``HOST_LAYER_NAMES``). So the host's nodes in the copy read those, and the copied decal nodes
the graph layers (WOR-2511). The copied decal nodes build the decal tangent frame (normal map
and POM UV frame) from the game tangent layer, not MikkTSpace (``relief_pom_game_tangent.py``,
WOR-2618).
An Illum relief decal (``relief_pom_kind.py``) with a host takes a clone too (WOR-3529). The
multiply overlay only darkens the paint, so the light and dark edges of its relief were lost.

``build_relief_pom_host_material`` fills a fresh copy of the host material. A material whose
decal or host has no ``SB To Principled`` group is not built (False): the face keeps the
WOR-1378 multiply overlay (``relief_pom_overlay.py``).
"""

from __future__ import annotations

from typing import Any, Iterable

import bpy

from ..constants import PROP_PARALLAX_DEPTH
from ..node_utils import _output_socket, new_node
from .graph_emit import COLOR_ATTRIBUTE, UV_LAYERS
from .layer_group_copy import layer_group_copy
from .relief_pom_game_tangent import use_game_tangent
from .relief_pom_overlay import PROP_MESH_DECAL_MATERIAL_MODE
from .to_principled import TO_PRINCIPLED_PREFIX

#: Value of ``PROP_MESH_DECAL_MATERIAL_MODE`` on a material built by this module.
RELIEF_POM_HOST_MODE = "relief_pom_host_v2"
#: The exporter's layer holding the host's corner values, per layer the translated graphs read.
HOST_LAYER_NAMES = {
    UV_LAYERS["uv"]: "starbreaker_decal_host_uv",
    UV_LAYERS["uv2"]: "starbreaker_decal_host_uv2",
    COLOR_ATTRIBUTE: "starbreaker_decal_host_color",
}
#: Suffix of a node group copy whose layer reads point at the host layers.
HOST_LAYER_GROUP_SUFFIX = " (host layers)"
_DECAL_VALUES = ("Albedo", "Alpha", "Discard", "Normal")
_LAYER_PROPS = ("uv_map", "layer_name", "attribute_name")
_UV_NODES = {"ShaderNodeUVMap", "ShaderNodeNormalMap", "ShaderNodeTangent"}
#: Node properties that are not settings (or are copied another way).
_SKIP_PROPS = {
    "rna_type", "name", "label", "location", "location_absolute", "width", "height", "dimensions",
    "parent", "select", "type", "inputs", "outputs", "internal_links", "node_tree", "image",
    "is_active_output", "warning_propagation", "use_custom_color", "color", "hide", "mute",
    "show_options", "show_preview", "show_texture",
}


def _surface_group(tree: Any) -> Any:
    return next(
        (
            n
            for n in tree.nodes
            if n.bl_idname == "ShaderNodeGroup"
            and getattr(n, "node_tree", None) is not None
            and n.node_tree.name.startswith(TO_PRINCIPLED_PREFIX)
        ),
        None,
    )


def _active_output(tree: Any) -> Any:
    outputs = [n for n in tree.nodes if n.bl_idname == "ShaderNodeOutputMaterial"]
    return next((n for n in outputs if getattr(n, "is_active_output", False)), outputs[0] if outputs else None)


def _source(socket: Any) -> Any:
    links = getattr(socket, "links", None)
    return links[0].from_socket if links else None


def _upstream(sockets: Iterable[Any]) -> list[Any]:
    """The nodes that feed ``sockets``, each once, sources first."""
    order: list[Any] = []
    seen: set[str] = set()

    def visit(node: Any) -> None:
        if node.name in seen:
            return
        seen.add(node.name)
        for socket in node.inputs:
            for link in socket.links:
                visit(link.from_node)
        order.append(node)

    for socket in sockets:
        visit(socket.node)
    return order


def _remap_layers(node: Any) -> None:
    """Point a node's layer read at the host layer. An empty UV name reads the active layer,
    the first graph UV layer."""
    for prop in _LAYER_PROPS:
        value = getattr(node, prop, None)
        if value is None:
            continue
        if value == "" and prop == "uv_map" and node.bl_idname in _UV_NODES:
            value = next(iter(HOST_LAYER_NAMES))  # the first graph UV layer
        if value in HOST_LAYER_NAMES:
            setattr(node, prop, HOST_LAYER_NAMES[value])


def _reads_layers(tree: Any, seen: set[str] | None = None) -> bool:
    seen = set() if seen is None else seen
    if tree.name in seen:
        return False
    seen.add(tree.name)
    for node in tree.nodes:
        if any(getattr(node, prop, None) in HOST_LAYER_NAMES for prop in _LAYER_PROPS):
            return True
        if node.bl_idname in _UV_NODES and getattr(node, "uv_map", None) == "":
            return True
        if node.bl_idname == "ShaderNodeTexImage" and not node.inputs["Vector"].links:
            return True
        group = getattr(node, "node_tree", None) if node.bl_idname == "ShaderNodeGroup" else None
        if group is not None and _reads_layers(group, seen):
            return True
    return False


def _host_layer_group(tree: Any) -> Any:
    """``tree``, or its shared copy that reads the host layers when it reads mesh layers."""
    return layer_group_copy(tree, HOST_LAYER_GROUP_SUFFIX, _reads_layers, _point_at_host_layers)


def _point_at_host_layers(tree: Any, node: Any) -> None:
    _remap_layers(node)
    if node.bl_idname == "ShaderNodeGroup" and getattr(node, "node_tree", None) is not None:
        node.node_tree = _host_layer_group(node.node_tree)
    elif node.bl_idname == "ShaderNodeTexImage" and not node.inputs["Vector"].links:
        uv = tree.nodes.new("ShaderNodeUVMap")
        uv.uv_map = HOST_LAYER_NAMES[next(iter(HOST_LAYER_NAMES))]
        uv.location = (node.location.x - 200.0, node.location.y)
        tree.links.new(uv.outputs[0], node.inputs["Vector"])


def _copy_node(node: Any, tree: Any) -> Any:
    new = tree.nodes.new(node.bl_idname)
    new.label = node.label
    new.location = node.location
    for prop in node.bl_rna.properties:
        name = prop.identifier
        if name in _SKIP_PROPS or prop.is_readonly:
            continue
        setattr(new, name, getattr(node, name))  # every writable setting copies (Blender 5.3)
    if node.bl_idname == "ShaderNodeGroup":
        new.node_tree = node.node_tree
        if (depth := node.get(PROP_PARALLAX_DEPTH)) is not None:
            new[PROP_PARALLAX_DEPTH] = depth  # the Parallax control is off (``parallax.py``)
    if hasattr(node, "image"):
        new.image = node.image
    new.mute = node.mute
    # A Value or RGB node has its value on its output.
    for old, fresh in (*zip(node.inputs, new.inputs), *zip(node.outputs, new.outputs)):
        if hasattr(old, "default_value"):
            fresh.default_value = old.default_value
    return new


def copy_nodes(source: Any, nodes: Iterable[Any], tree: Any) -> dict[str, Any]:
    """Copy ``nodes`` of the tree ``source``, with the links between them, into ``tree``: old name -> new node."""
    made = {node.name: _copy_node(node, tree) for node in nodes}
    for link in source.links:
        if link.from_node.name in made and link.to_node.name in made:
            from_index = list(link.from_node.outputs).index(link.from_socket)
            to_index = list(link.to_node.inputs).index(link.to_socket)
            tree.links.new(made[link.from_node.name].outputs[from_index],
                           made[link.to_node.name].inputs[to_index]).is_muted = link.is_muted
    return made


def _copy_decal_values(decal_tree: Any, tree: Any) -> dict[str, Any] | None:
    """Copy the nodes that make the decal's surface values into ``tree``; return the sockets
    (or default values) of ``_DECAL_VALUES``. They read the graph layers, the decal's own."""
    surface = _surface_group(decal_tree)
    if surface is None:
        return None
    inputs = {name: surface.inputs.get(name) for name in _DECAL_VALUES}
    if any(socket is None for socket in inputs.values()):
        return None
    sources = {name: _source(socket) for name, socket in inputs.items()}
    made = copy_nodes(decal_tree, _upstream([s for s in sources.values() if s is not None]), tree)
    values: dict[str, Any] = {}
    for name, source in sources.items():
        if source is None:
            values[name] = inputs[name].default_value
        else:
            values[name] = made[source.node.name].outputs[list(source.node.outputs).index(source)]
    return values


def _feed(links: Any, value: Any, socket: Any) -> None:
    if hasattr(value, "is_output"):
        links.new(value, socket)
    else:
        socket.default_value = value


def _blend_decal_normal(nodes: Any, links: Any, normal_in: Any, decal_normal: Any, coverage: Any) -> None:
    host_normal = _source(normal_in)
    if host_normal is None:
        host_normal = _output_socket(nodes.new("ShaderNodeNewGeometry"), "Normal")
    blend = new_node(nodes, "ShaderNodeMix")
    blend.data_type, blend.factor_mode, blend.label = "VECTOR", "UNIFORM", "Decal normal over host"
    links.new(coverage.outputs[0], blend.inputs[0])
    links.new(host_normal, blend.inputs[4])
    _feed(links, decal_normal, blend.inputs[5])
    normal = nodes.new("ShaderNodeVectorMath")
    normal.operation = "NORMALIZE"
    links.new(blend.outputs[1], normal.inputs[0])
    links.new(normal.outputs[0], normal_in)


def build_relief_pom_host_material(clone: bpy.types.Material, decal: bpy.types.Material) -> bool:
    """Make ``clone`` (a fresh copy of the host material) the decal face's material."""
    tree = getattr(clone, "node_tree", None)
    decal_tree = getattr(decal, "node_tree", None)
    if tree is None or decal_tree is None:
        return False
    surface, output = _surface_group(tree), _active_output(tree)
    if surface is None or output is None or surface.inputs.get("Albedo") is None or surface.inputs.get("Normal") is None:
        return False
    shade = _source(output.inputs["Surface"])
    if shade is None:
        return False
    for node in list(tree.nodes):  # the host's nodes, before the decal's are added
        _point_at_host_layers(tree, node)
    host_nodes = {node.name for node in tree.nodes}
    values = _copy_decal_values(decal_tree, tree)
    if values is None:
        return False
    for node in [n for n in tree.nodes if n.name not in host_nodes]:
        use_game_tangent(tree, node)
    nodes, links = tree.nodes, tree.links

    keep = nodes.new("ShaderNodeMath")
    keep.operation, keep.label = "SUBTRACT", "1 - decal discard"
    keep.inputs[0].default_value = 1.0
    _feed(links, values["Discard"], keep.inputs[1])
    coverage = nodes.new("ShaderNodeMath")
    coverage.operation, coverage.label = "MULTIPLY", "Decal coverage"
    _feed(links, values["Alpha"], coverage.inputs[0])
    links.new(keep.outputs[0], coverage.inputs[1])

    # Albedo and reflectance: the host's, times the decal's diffuse where the decal covers, so
    # its dark slots stay dark on a host that is nearly all reflection (WOR-3690).
    tint = new_node(nodes, "ShaderNodeMix")
    tint.data_type, tint.factor_mode, tint.label = "VECTOR", "UNIFORM", "Decal diffuse"
    links.new(coverage.outputs[0], tint.inputs[0])
    tint.inputs[4].default_value = (1.0, 1.0, 1.0)
    _feed(links, values["Albedo"], tint.inputs[5])
    for name in ("Albedo", "Reflectance"):
        host_in = surface.inputs[name]
        product = nodes.new("ShaderNodeVectorMath")
        product.operation, product.label = "MULTIPLY", f"Host {name.lower()} x decal"
        _feed(links, _source(host_in) or tuple(host_in.default_value)[:3], product.inputs[0])
        links.new(tint.outputs[1], product.inputs[1])
        links.new(product.outputs[0], host_in)

    # Normal: the decal's over the host's, by coverage.
    _blend_decal_normal(nodes, links, surface.inputs["Normal"], values["Normal"], coverage)

    # Drawn for camera rays where the decal covers; clear elsewhere.
    covered = nodes.new("ShaderNodeMath")
    covered.operation = "GREATER_THAN"
    links.new(coverage.outputs[0], covered.inputs[0])
    covered.inputs[1].default_value = 0.0
    light_path = nodes.new("ShaderNodeLightPath")
    drawn = nodes.new("ShaderNodeMath")
    drawn.operation, drawn.label = "MULTIPLY", "Camera ray, covered"
    links.new(covered.outputs[0], drawn.inputs[0])
    links.new(_output_socket(light_path, "Is Camera Ray"), drawn.inputs[1])
    clear = nodes.new("ShaderNodeBsdfTransparent")
    clear.inputs[0].default_value = (1.0, 1.0, 1.0, 1.0)
    mix = nodes.new("ShaderNodeMixShader")
    mix.label = "Relief POM on its host (WOR-1388)"
    links.new(drawn.outputs[0], mix.inputs[0])
    links.new(clear.outputs[0], mix.inputs[1])
    links.new(shade, mix.inputs[2])
    links.new(mix.outputs[0], output.inputs["Surface"])
    clone[PROP_MESH_DECAL_MATERIAL_MODE] = RELIEF_POM_HOST_MODE
    return True
