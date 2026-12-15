"""The emission gate of a material: in Game match a glow is seen by camera rays only (WOR-1973).

The engine's emissive surface casts no light: its glow reaches other surfaces only as baked into
an environment probe. Cycles uses every emissive mesh as a mesh light, so an exterior hull under
glow panels was 2.24x the game in its dark band (Clipper, WOR-1956); with the glow off it was
0.96x. Hiding the mesh from diffuse rays is the wrong tool: the mesh must still occlude and
shade with its BSDF.

``emission_gate`` returns a factor ``max(Is Camera Ray, 1 - game_match)``. The scene flag
``SCENE_GAME_MATCH_FLAG_PROP`` is read at render time (a View Layer Attribute node), so the
Realistic mode keeps the glow on every ray (Cycles' own glow light) and a mode switch rebuilds no
material. Glossy rays lose the glow in Game match too: the engine shows reflections of a glow only
through probes and screen-space reflections, which the add-on does not model.
"""

from __future__ import annotations

from typing import Any

from ..constants import SCENE_GAME_MATCH_FLAG_PROP


def emission_gate(nodes: Any, links: Any) -> Any:
    """The output socket of a 0/1 factor that multiplies the emission of a material."""
    light_path = nodes.new("ShaderNodeLightPath")
    flag = nodes.new("ShaderNodeAttribute")
    flag.attribute_type, flag.attribute_name = "VIEW_LAYER", SCENE_GAME_MATCH_FLAG_PROP
    flag.label = "Game Match"

    def math(operation: str, first: Any, second: Any, label: str = "") -> Any:
        node = nodes.new("ShaderNodeMath")
        node.operation, node.use_clamp, node.label = operation, False, label
        for index, operand in enumerate((first, second)):
            if isinstance(operand, float):
                node.inputs[index].default_value = operand
            else:
                links.new(operand, node.inputs[index])
        return node.outputs[0]

    # A view through glass: the translated glass refracts the camera ray (its ``refraction``), so
    # what is behind it is met by a transmission ray that has had no diffuse or glossy bounce (the
    # engine's glass is a blend over the picture behind it). Its blend share (``transmission``,
    # a Transparent BSDF) keeps the camera ray.
    bounces = math("ADD", light_path.outputs["Diffuse Depth"], light_path.outputs["Glossy Depth"])
    through_glass = math("MULTIPLY", light_path.outputs["Is Transmission Ray"],
                         math("LESS_THAN", bounces, 0.5), label="View Through Glass")
    seen = math("MAXIMUM", light_path.outputs["Is Camera Ray"], through_glass)
    realistic = math("SUBTRACT", 1.0, flag.outputs["Fac"], label="Realistic")
    return math("MAXIMUM", seen, realistic, label="Emission Gate")
