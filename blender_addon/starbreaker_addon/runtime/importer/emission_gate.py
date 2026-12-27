"""The emission gate of a material: in Game match a glow is seen by camera rays and their first reflection (WOR-1973, WOR-2041).

The engine's emissive surface casts no light: its glow reaches other surfaces only as baked into
an environment probe. Cycles uses every emissive mesh as a mesh light, so an exterior hull under
glow panels was 2.24x the game in its dark band (Clipper, WOR-1956); with the glow off it was
0.96x. Hiding the mesh from diffuse rays is the wrong tool: the mesh must still occlude and
shade with its BSDF.

``emission_gate`` returns a factor ``max(Is Camera Ray, view through glass, first reflection,
1 - game_match)``. The scene flag ``SCENE_GAME_MATCH_FLAG_PROP`` is read at render time (a View
Layer Attribute node), so the Realistic mode keeps the glow on every ray (Cycles' own glow light)
and a mode switch rebuilds no material.

First reflection (WOR-2041): the engine's screen-space reflections (``SSRRaytracePS`` and
``SSRCompositionPS`` run before the tiled shading in the Hyun deep-space cockpit capture) show a
glow on screen in the glossy surfaces around it. A glossy ray straight from the camera's first hit
(one glossy bounce, no diffuse bounce) is that reflection, so it keeps the glow. Without it the
Hyun cockpit, whose surfaces are mostly metal, was 0.72 of the game; with it 0.83. Deeper glossy
rays and every diffuse ray still lose the glow. Known overshoot of this SSR stand-in: Cycles traces
the whole scene, so the reflection also shows glows that SSR cannot see (off screen, behind the
camera).

Light sampling: Cycles evaluates a mesh light's shader for a light sample with no camera or glossy
flag, so the gate is 0 there, and the glossy hit that the gate lets through kept only its multiple
importance weight (a rough metal reflected 0.83 of the glow). ``sync_emission_sampling`` turns
emission sampling off on each gated material in Game match, where the glow lights nothing, so a
reflection takes the whole glow. Realistic gets Cycles' ``AUTO`` back for a glow that is evenly lit
over its faces, and ``NONE`` for a mostly dark one, which as a mesh light wasted its samples
(WOR-2459, WOR-3542; ``emission_evenness``).
"""

from __future__ import annotations

from collections import defaultdict
from typing import Any

from ..constants import SCENE_GAME_MATCH_FLAG_PROP
from .emission_evenness import glow_evenness


GATE_LABEL = "Emission Gate"
#: The node that multiplies a glow colour by the gate (``builders``, ``to_principled``).
GATED_LABEL = "Emission Gated"
#: A textured glow is a mesh light when at least this share of its light samples does useful work
#: (``glow_evenness``). A choice for the noise of a render, not game data: more than half is not wasted.
EVEN_GLOW = 0.5


def _has_label(tree: Any, label: str, seen: dict[Any, bool]) -> bool:
    """True when ``tree`` or a group in it has a node with ``label`` (``seen`` caches the groups for that label)."""
    if tree is None:
        return False
    if tree not in seen:
        seen[tree] = False  # a group that holds itself
        seen[tree] = any(node.label == label
                         or (node.bl_idname == "ShaderNodeGroup" and _has_label(getattr(node, "node_tree", None), label, seen))
                         for node in tree.nodes)
    return seen[tree]


class _GlowTextures:
    """Finds the image textures of the gated glows. ``socket.links`` walks all links of the tree at each
    read, so the links of a tree are read once, by the socket that they end in (WOR-4074)."""

    def __init__(self) -> None:
        self._links: dict[Any, dict[Any, list]] = {}
        self._has_glow: dict[Any, bool] = {}

    def of(self, tree: Any, groups: tuple = ()) -> set:
        """The image textures that give the colour of the gated glows in ``tree`` and the groups in it.
        ``groups`` are the ``(tree, group node)`` pairs around ``tree``, outermost first."""
        found: set = set()
        if not _has_label(tree, GATED_LABEL, self._has_glow):
            return found
        for node in tree.nodes:
            if node.label == GATED_LABEL:
                found |= self._feeding(tree, node.inputs[0], groups, set())
            inner = getattr(node, "node_tree", None) if node.bl_idname == "ShaderNodeGroup" else None
            if inner is not None and (tree, node) not in groups:
                found |= self.of(inner, (*groups, (tree, node)))
        return found

    def _links_to(self, tree: Any, socket: Any) -> list:
        if tree not in self._links:
            links = self._links[tree] = defaultdict(list)
            for link in tree.links:
                links[link.to_socket].append(link)
        return self._links[tree].get(socket, [])

    def _feeding(self, tree: Any, socket: Any, groups: tuple, seen: set) -> set:
        """The ``(image, output socket name)`` pairs that feed the input ``socket`` of a node in ``tree``. A
        Group Input leads to the input of that name of the group node around it, a group node to its Group Output."""
        found: set = set()
        for link in self._links_to(tree, socket):
            node, name = link.from_node, link.from_socket.name
            if (node, name, groups) in seen:
                continue
            seen.add((node, name, groups))
            if node.bl_idname == "ShaderNodeTexImage":
                found.add((node.image, name))
                continue
            around, inner = tree, groups
            if node.bl_idname == "NodeGroupInput":
                entries = []
                if groups:
                    (around, group), inner = groups[-1], groups[:-1]
                    entries = [group.inputs.get(name)]
            elif node.bl_idname == "ShaderNodeGroup":
                around, inner = getattr(node, "node_tree", None), (*groups, (tree, node))
                entries = [out.inputs.get(name) for out in around.nodes if out.bl_idname == "NodeGroupOutput"] if around else []
            else:
                entries = node.inputs
            for entry in entries:
                if entry is not None:
                    found |= self._feeding(around, entry, inner, seen)
        return found


def sync_emission_sampling(materials: Any, game_match: bool, objects: Any = ()) -> int:
    """Emission sampling of each gated material. Returns the count.

    Game match: ``NONE`` (the glow lights nothing). Realistic: ``AUTO`` for a glow of one colour and
    for a textured glow that is evenly lit over its faces in ``objects`` (``EVEN_GLOW``), else
    ``NONE``. Cycles picks the point of a mesh light by area, not by texel, so a lit panel or label
    of mostly dark texels spent its light samples on dark texels: in the Clipper cockpit, 76 such
    glows were the panels' blotches (WOR-2459). Without light sampling the glow still lights the
    scene through the rays that hit it (unbiased), but a small strong lamp is then met by a few
    chance rays, each a white pixel on the paint next to it (Lynx roof lamps, WOR-3542).

    ``materials`` can be a part of the file (``lighting_mode.sync_game_match_flag``), but ``objects`` must be all of it: a glow is
    judged by every face that shows it.

    This writes over any value set by hand on a gated material: a per-material sampling choice
    added later must be kept here, or it is lost at each mode switch.
    """
    seen: dict[Any, bool] = {}
    gated = [m for m in materials if getattr(m, "node_tree", None) is not None and _has_label(m.node_tree, GATE_LABEL, seen)]
    finder = _GlowTextures()
    textures = {} if game_match else {m: found for m in gated if (found := finder.of(m.node_tree))}
    share = glow_evenness(textures, objects)
    for material in gated:
        sampled = not game_match and share.get(material, 1.0) >= EVEN_GLOW
        material.cycles.emission_sampling = "AUTO" if sampled else "NONE"
    return len(gated)


def game_match_flag(nodes: Any) -> Any:
    """The output socket of the scene's Game match flag (1 in Game match, 0 in Realistic), read at render time."""
    flag = nodes.new("ShaderNodeAttribute")
    flag.attribute_type, flag.attribute_name = "VIEW_LAYER", SCENE_GAME_MATCH_FLAG_PROP
    flag.label = "Game Match"
    return flag.outputs["Fac"]


def view_through_glass(light_path: Any, math: Any) -> Any:
    """The 0/1 factor of a ray that shows the picture behind a glass: a transmission ray with no
    diffuse or glossy bounce.

    The translated glass refracts the camera ray (its ``refraction``), so what is behind it is met
    by such a ray (the engine's glass is a blend over the picture behind it). Its blend share
    (``transmission``, a Transparent BSDF) keeps the camera ray. ``math(operation, a, b, label=)``
    adds a Math node.
    """
    bounces = math("ADD", light_path.outputs["Diffuse Depth"], light_path.outputs["Glossy Depth"])
    return math("MULTIPLY", light_path.outputs["Is Transmission Ray"],
                math("LESS_THAN", bounces, 0.5), label="View Through Glass")


def emission_gate(nodes: Any, links: Any) -> Any:
    """The output socket of a 0/1 factor that multiplies the emission of a material."""
    light_path = nodes.new("ShaderNodeLightPath")
    flag = game_match_flag(nodes)

    def math(operation: str, first: Any, second: Any, label: str = "") -> Any:
        node = nodes.new("ShaderNodeMath")
        node.operation, node.use_clamp, node.label = operation, False, label
        for index, operand in enumerate((first, second)):
            if isinstance(operand, float):
                node.inputs[index].default_value = operand
            else:
                links.new(operand, node.inputs[index])
        return node.outputs[0]

    bounces = math("ADD", light_path.outputs["Diffuse Depth"], light_path.outputs["Glossy Depth"])
    through_glass = view_through_glass(light_path, math)
    # The engine's screen-space reflection: a glossy ray from the camera's first hit (WOR-2041).
    reflected = math("MULTIPLY", light_path.outputs["Is Glossy Ray"],
                     math("LESS_THAN", bounces, 1.5), label="First Reflection")
    seen = math("MAXIMUM", math("MAXIMUM", light_path.outputs["Is Camera Ray"], through_glass), reflected)
    realistic = math("SUBTRACT", 1.0, flag, label="Realistic")
    return math("MAXIMUM", seen, realistic, label=GATE_LABEL)
