"""A translated relief-only MeshDecal POM drawn as a multiply over the surface below it.

A relief-only POM decal (``_mesh_decal_pom_is_control_only``: parallax, a diffuse map, no
decal, stencil or tint-mask signal) is a light-grey relief map (white faces, dark recesses).
In the game it takes the look of the surface under it: the host's colour times the decal's
diffuse, with the host's texture, gloss and reflection (WOR-1378, shot 4 of the Clipper:
white frames of the vent slats render as the dark plate under them, white rivet dots as the
yellow panel under them). The decoded ``MeshDecalZPassPS`` writes its own albedo, reflectance
and smoothness with ``SetGBufferBlending``; the blend state of ``technique DecalZPass`` that
turns that into the game's result is not in the decoded source (shader-graph contract,
"Blended decals"), so this module follows the render. An Illum relief POM decal
(``relief_pom_kind.py``, WOR-2435) always draws this way: ``IllumDecalPS`` with the per-draw
flag ``%_RT_MULTIPLYBLEND`` writes ``lerp(1, albedo, opacity)`` over the lit frame, so its
faces need no host (WOR-3166).

``relief_pom_multiply_overlay`` replaces the surface of such a material: for a camera ray a
Transparent BSDF whose colour is ``lerp(1, albedo, alpha * (1 - discard))``, so Cycles shows
the host face under the decal multiplied by the decal's diffuse; every other ray passes through
clear (no shadow, no second darkening of light that reaches the host through the decal). The
decal's own normal is not drawn here. The decal's own surface stays on an inactive Material
Output: a MeshDecal face over a host with a translated material draws a host clone instead
(``relief_pom_host_material.py``, WOR-1388), which copies the decal values from it. This
overlay is the face's material when there is no such host.

The RGB of the mesh's vertex colour does not tint an Illum relief decal (WOR-3260). The graph
multiplies the albedo by it, but the studded pad of the Storm (``Decal_POM_Int``) has vertex
colour (1, 0, 1) and is neutral grey in the game. In the fleet exports (23 Dec 2026) 54 Illum
relief decals that read it have coloured corners, nearly all blue, magenta or cyan at full
strength: masks, not paint. The vertex alpha still counts, as part of the opacity. A MeshDecal
keeps the RGB: a few of its stitches and buttons have colours that no in-game shot has checked.
"""

from __future__ import annotations

from typing import Any

import bpy

from ..constants import PROP_SHADER_FAMILY
from ..node_utils import _output_socket, new_node
from .graph_emit import COLOR_ATTRIBUTE
from .layer_group_copy import layer_group_copy
from .to_principled import TO_PRINCIPLED_PREFIX

#: Value of ``PROP_MESH_DECAL_MATERIAL_MODE`` on a material built by this module.
RELIEF_POM_MULTIPLY_MODE = "relief_pom_multiply_v1"
PROP_MESH_DECAL_MATERIAL_MODE = "starbreaker_mesh_decal_material_mode"
#: Label of the inactive Material Output that keeps the decal's own surface.
DECAL_SURFACE_OUTPUT_LABEL = "Decal surface (for host clones)"

#: Suffix of a node group copy that takes the vertex colour's RGB as white.
WHITE_VERTEX_GROUP_SUFFIX = " (white vertex colour)"


def _source(socket: Any) -> Any:
    links = getattr(socket, "links", None)
    return links[0].from_socket if links else None


def _feed(links: Any, socket_from: Any, socket_to: Any, value: Any) -> None:
    """Link ``socket_from`` into ``socket_to``, or set ``value`` when there is no source."""
    if socket_from is not None:
        links.new(socket_from, socket_to)
    else:
        socket_to.default_value = value


def _is_tinting_read(node: Any) -> bool:
    return (
        node.bl_idname == "ShaderNodeVertexColor"
        and node.layer_name == COLOR_ATTRIBUTE
        and node.outputs["Color"].is_linked
    )


def _reads_vertex_rgb(tree: Any) -> bool:
    return any(
        _is_tinting_read(node)
        or (node.bl_idname == "ShaderNodeGroup" and node.node_tree is not None and _reads_vertex_rgb(node.node_tree))
        for node in tree.nodes
    )


def _whiten_vertex_rgb(tree: Any, node: Any) -> None:
    """Feed white where ``node`` feeds the vertex colour's RGB; its alpha links stay."""
    if node.bl_idname == "ShaderNodeGroup" and node.node_tree is not None:
        group = layer_group_copy(node.node_tree, WHITE_VERTEX_GROUP_SUFFIX, _reads_vertex_rgb, _whiten_vertex_rgb)
        if group is not node.node_tree:
            node.node_tree = group
    elif _is_tinting_read(node):
        white = tree.nodes.new("ShaderNodeRGB")
        white.label = "Vertex colour not used (WOR-3260)"
        white.location = node.location
        white.outputs[0].default_value = (1.0, 1.0, 1.0, 1.0)
        for link in list(node.outputs["Color"].links):
            tree.links.new(white.outputs[0], link.to_socket)


def relief_pom_multiply_overlay(material: bpy.types.Material) -> bool:
    """Make the surface of a translated relief-only POM decal a multiply of the surface below.

    Reads the albedo, alpha and discard that the graph links into its ``SB To Principled``
    group. False (no change) if the material has no such group or no Material Output."""
    tree = getattr(material, "node_tree", None)
    if tree is None:
        return False
    nodes, links = tree.nodes, tree.links
    surface = next(
        (
            n
            for n in nodes
            if n.bl_idname == "ShaderNodeGroup"
            and getattr(n, "node_tree", None) is not None
            and n.node_tree.name.startswith(TO_PRINCIPLED_PREFIX)
        ),
        None,
    )
    output = next((n for n in nodes if n.bl_idname == "ShaderNodeOutputMaterial"), None)
    if surface is None or output is None:
        return False
    albedo_in, alpha_in, discard_in = (surface.inputs.get(name) for name in ("Albedo", "Alpha", "Discard"))
    if albedo_in is None or alpha_in is None:
        return False
    if material.get(PROP_SHADER_FAMILY) == "Illum":
        for node in list(nodes):
            _whiten_vertex_rgb(tree, node)

    # Coverage: the opacity of the decal, as the group's opacity (alpha * (1 - discard)).
    keep = nodes.new("ShaderNodeMath")
    keep.operation, keep.label = "SUBTRACT", "1 - discard"
    keep.inputs[0].default_value = 1.0
    _feed(links, _source(discard_in), keep.inputs[1], getattr(discard_in, "default_value", 0.0))
    coverage = nodes.new("ShaderNodeMath")
    coverage.operation, coverage.label = "MULTIPLY", "Decal coverage"
    _feed(links, _source(alpha_in), coverage.inputs[0], alpha_in.default_value)
    links.new(keep.outputs[0], coverage.inputs[1])

    # The multiplier: white outside the decal, the decal's diffuse inside it.
    tint = new_node(nodes, "ShaderNodeMix")
    tint.data_type, tint.factor_mode = "VECTOR", "UNIFORM"
    tint.label = "Decal diffuse over the host"
    links.new(coverage.outputs[0], tint.inputs[0])
    tint.inputs[4].default_value = (1.0, 1.0, 1.0)
    _feed(links, _source(albedo_in), tint.inputs[5], tuple(albedo_in.default_value)[:3])

    multiply = nodes.new("ShaderNodeBsdfTransparent")
    multiply.label = "Multiply the surface below"
    links.new(tint.outputs[1], multiply.inputs[0])
    clear = nodes.new("ShaderNodeBsdfTransparent")
    clear.label = "Clear for other rays"
    clear.inputs[0].default_value = (1.0, 1.0, 1.0, 1.0)
    light_path = nodes.new("ShaderNodeLightPath")
    camera_only = nodes.new("ShaderNodeMixShader")
    camera_only.label = "Relief POM multiply (WOR-1378)"
    links.new(_output_socket(light_path, "Is Camera Ray"), camera_only.inputs[0])
    links.new(clear.outputs[0], camera_only.inputs[1])
    links.new(multiply.outputs[0], camera_only.inputs[2])
    # The decal's own surface stays on the old output, made inactive: Cycles draws the
    # active one, and a host clone (``relief_pom_host_material.py``) copies from the old one.
    overlay_output = nodes.new("ShaderNodeOutputMaterial")
    links.new(camera_only.outputs[0], overlay_output.inputs[0])
    output.label = DECAL_SURFACE_OUTPUT_LABEL
    output.is_active_output = False
    overlay_output.is_active_output = True
    material[PROP_MESH_DECAL_MATERIAL_MODE] = RELIEF_POM_MULTIPLY_MODE
    return True
