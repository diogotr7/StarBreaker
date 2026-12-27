"""Hand ports of the game's two glow surface shaders, ``Ping`` and ``VFX_Transparent`` (WOR-3180).

The owner excluded both families from the shader translation (``missing_data.EXCLUDED_FAMILIES``),
so this module states their pixel shaders with nodes. The source of each rule is ``Ping.cfxb`` and
``VFX_Transparent.cfxb`` of the game's shader cache (version 0x00CC82FA). Both draw no lit surface:
the pixel is a light added to the picture, times what stays of the picture behind it.

- ``Ping`` adds (``SrcBlend = ONE``, ``DestBlend = ONE``): nothing behind it is hidden.
- ``VFX_Transparent`` covers by its alpha (``SrcAlpha`` / ``InvSrcAlpha``), or adds with
  ``%ADDITIVE_BLENDING``.

What a Blender material cannot give, and what stands in for it:

- The scene depth behind the pixel. ``Ping`` (rim, ring) and ``%SOFT_PARTICLE`` fade where the
  surface meets another one; here the other surface is always out of reach of that fade.
- The time: each animation stands at the time 0.
- ``%FLOW_MAP``, ``%DEFORMATION`` and ``%ELECTRICAL_NOISE`` of ``VFX_Transparent`` are left out:
  they move the texture or add sparks. So is the RGB of the vertex colour; its alpha, the
  authored mask of the surface, is read.
"""

from __future__ import annotations

from typing import Any

import bpy

from ...manifest import SubmaterialRecord
from ..record_utils import _authored_attribute_triplet
from .emission_gate import GATED_LABEL, emission_gate
from .graph_emit import COLOR_ATTRIBUTE, UV_LAYERS
from .graph_layout import arrange

#: The value the shader declares for a parameter that a material does not author.
PING_DECLARED = {
    "IntersectionWeight": 1.0, "IntersectionRingSoftening": 1.0, "IntersectionRimSoftening": 4.0,
    "RimWeight": 1.0, "OuterRimPower": 3.0, "InnerRimPower": 0.5, "NoiseOctave0": 4.0, "NoiseOctave1": 0.5,
}
VFX_DECLARED = {
    "CameraDistanceExponent": 1.0, "DistFadeCloseStart": 0.0, "DistFadeCloseEnd": 0.0,
    "DistFadeFarStart": 99999999.0, "DistFadeFarEnd": 99999999.0, "DistanceFadeController": 0.0,
    "EdgeFadeWidth": 1.0, "EdgeFadeCurve": 0.0, "Contrast": 1.0, "StaticAlphaTileScale": 1.0,
}


def _parameters(submaterial: SubmaterialRecord, declared: dict[str, float]) -> dict[str, float]:
    return {name: float(submaterial.public_params.get(name, value)) for name, value in declared.items()}


def _attribute(submaterial: SubmaterialRecord, name: str, absent: float) -> float:
    for entry in submaterial.raw.get("authored_attributes") or []:
        if entry.get("name") == name:
            return float(entry["value"])
    return absent


def _linear_glow(submaterial: SubmaterialRecord) -> float:
    """``MatEmissiveColor.a``: the engine's ``MaterialGlowToLinearGlow`` of the authored ``Glow``."""
    return 400.0 * _attribute(submaterial, "Glow", 0.0) ** 2


class _Nodes:
    """Adds nodes to one tree. An operand is a socket, a number or a vector."""

    def __init__(self, tree: Any) -> None:
        self.nodes, self.links = tree.nodes, tree.links

    def add(self, kind: str, inputs: dict[Any, Any] | None = None, **properties: Any) -> Any:
        node = self.nodes.new(kind)
        for name, value in properties.items():
            setattr(node, name, value)
        for key, value in (inputs or {}).items():
            if isinstance(value, (int, float, tuple)):
                node.inputs[key].default_value = value
            else:
                self.links.new(value, node.inputs[key])
        return node

    def math(self, operation: str, *operands: Any, clamp: bool = False, label: str = "") -> Any:
        return self.add("ShaderNodeMath", dict(enumerate(operands)), operation=operation, use_clamp=clamp, label=label).outputs[0]

    def vector(self, operation: str, *operands: Any, label: str = "") -> Any:
        return self.add("ShaderNodeVectorMath", dict(enumerate(operands)), operation=operation, label=label).outputs[0]

    def scaled(self, vector: Any, factor: Any, label: str = "") -> Any:
        return self.add("ShaderNodeVectorMath", {0: vector, 3: factor}, operation="SCALE", label=label).outputs[0]

    def smoothstep(self, value: Any, start: float, end: float) -> Any:
        return self.add("ShaderNodeMapRange", {0: value, 1: start, 2: end, 3: 0.0, 4: 1.0},
                        data_type="FLOAT", interpolation_type="SMOOTHSTEP").outputs[0]

    def facing(self) -> Any:
        """``abs(dot(N, V))``."""
        geometry = self.add("ShaderNodeNewGeometry")
        dot = self.add("ShaderNodeVectorMath", {0: geometry.outputs["Normal"], 1: geometry.outputs["Incoming"]}, operation="DOT_PRODUCT")
        return self.math("ABSOLUTE", dot.outputs[1], label="Facing")

    def uv(self) -> Any:
        return self.add("ShaderNodeUVMap", uv_map=UV_LAYERS["uv"]).outputs[0]


class GlowSurfacesMixin:
    """Build the material of a glow surface (the ``effects`` template, ``templates.py``)."""

    def _build_glow_surface(self, material: bpy.types.Material, submaterial: SubmaterialRecord, plan: Any) -> None:
        tree = material.node_tree
        tree.nodes.clear()
        build = _Nodes(tree)
        if submaterial.shader_family.casefold() == "ping":
            light, behind = self._ping_light(build, submaterial), (1.0, 1.0, 1.0, 1.0)
        else:
            light, behind = self._vfx_transparent_light(build, submaterial)
        # In Game match the glow lights nothing, as every other glow (``emission_gate``).
        gated = build.scaled(light, emission_gate(tree.nodes, tree.links), label=GATED_LABEL)
        emission = build.add("ShaderNodeEmission", {"Color": gated, "Strength": 1.0})
        transparent = build.add("ShaderNodeBsdfTransparent", {"Color": behind})
        surface = build.add("ShaderNodeAddShader", {0: emission.outputs[0], 1: transparent.outputs[0]})
        output = build.add("ShaderNodeOutputMaterial")
        self._wire_surface_shader_to_output(tree.nodes, tree.links, surface.outputs[0], output, plan, submaterial)
        self._configure_material(material, blend_method=plan.blend_method, shadow_method=plan.shadow_method)
        arrange(tree)

    def _glow_texture(self, build: _Nodes, submaterial: SubmaterialRecord, slot: str, coordinate: Any,
                      *, is_color: bool, extension: str = "REPEAT") -> Any:
        """An Image Texture node of ``slot``, or None: the slot has no file (the engine's white)."""
        path = next((t.export_path for t in submaterial.texture_slots if t.slot == slot and t.export_path), None)
        # CHANNEL_PACKED: colour and alpha are two values, and the node is a new one each time.
        node = self._image_node(build.nodes, path, x=0, y=0, is_color=is_color, alpha_mode="CHANNEL_PACKED")
        if node is not None:
            node.extension = extension
            build.links.new(coordinate, node.inputs[0])
        return node

    def _ping_light(self, build: _Nodes, submaterial: SubmaterialRecord) -> Any:
        """``PingPS``: a ring gradient and a rim gradient, each times its own noise."""
        value = _parameters(submaterial, PING_DECLARED)
        # ComputeDepthIntersection with the surface behind out of reach: the ring reads its gradient
        # at 0. ``saturate(depth difference)`` is at most 1, so a softening over 1 dims the rim.
        rim_depth = value["IntersectionWeight"] / max(value["IntersectionRimSoftening"], 1.0) ** 2
        # ComputeRim
        facing, weight = build.facing(), value["RimWeight"]
        outer = build.math("POWER", build.math("SUBTRACT", 1.0, facing), value["OuterRimPower"])
        inner = build.math("POWER", facing, value["InnerRimPower"])
        edge = build.math("MULTIPLY", build.math("MULTIPLY_ADD", outer, 10.0 * weight, inner), 0.1 * weight * rim_depth, label="Rim")

        uv = build.uv()
        small = (value["NoiseOctave0"], value["NoiseOctave1"])
        large = (4.0 * small[0], 2.0 * small[1])

        def noise(slot: str) -> Any | None:
            total = None
            for scale, offset in ((small, (0.2, 0.7)), (large, (0.4, 0.2)), (small, (0.2, 0.7))):
                # The game's V runs down the image, Blender's runs up.
                at = build.vector("MULTIPLY_ADD", uv, (*scale, 0.0), (offset[0], 1.0 - scale[1] - offset[1], 0.0))
                if total is not None:
                    at = build.vector("ADD", at, build.add("ShaderNodeCombineXYZ", {
                        0: build.math("MULTIPLY", total, 0.05), 1: build.math("MULTIPLY", total, -0.05)}).outputs[0])
                texture = self._glow_texture(build, submaterial, slot, at, is_color=False)
                if texture is None:
                    return None
                red = build.add("ShaderNodeSeparateColor", {0: texture.outputs["Color"]}).outputs[0]
                sharp = build.math("POWER", build.math("MULTIPLY_ADD", red, 2.0, -1.0, clamp=True), 8.0)
                total = sharp if total is None else build.math("ADD", sharp, total, label="Noise")
            return total

        def part(noise_slot: str, gradient_slot: str, at: Any, attribute: str, absent: float) -> Any:
            tint = _authored_attribute_triplet(submaterial, attribute) or (absent,) * 3
            position = build.add("ShaderNodeCombineXYZ", {0: at}).outputs[0]
            gradient = self._glow_texture(build, submaterial, gradient_slot, position, is_color=True, extension="EXTEND")
            colour = tint if gradient is None else build.vector("MULTIPLY", gradient.outputs["Color"], tint, label=attribute)
            strength = noise(noise_slot)
            return build.scaled(colour, 3.0 if strength is None else strength)  # white noise: 1 + 1 + 1

        ring = part("TexSlot1", "TexSlot3", 0.0, "Diffuse", 1.0)
        rim = part("TexSlot4", "TexSlot11", edge, "Specular", 0.04)
        emissive = _authored_attribute_triplet(submaterial, "Emissive") or (0.0,) * 3
        strength = max(_linear_glow(submaterial), 1.0) * min(_attribute(submaterial, "Opacity", 1.0), 0.99)
        return build.vector("MULTIPLY", build.vector("ADD", ring, rim), tuple(strength * c for c in emissive), label="Emissive")

    def _vfx_transparent_light(self, build: _Nodes, submaterial: SubmaterialRecord) -> tuple[Any, Any]:
        """``VfxTransparentPS``: the light (colour times alpha) and what stays of the background."""
        value = _parameters(submaterial, VFX_DECLARED)
        uv = build.uv()
        factors = []
        texture = self._glow_texture(build, submaterial, "TexSlot1", uv, is_color=True)
        colour = (1.0, 1.0, 1.0)
        if texture is not None:
            colour = texture.outputs["Color"]
            factors.append(texture.outputs["Alpha"])
        tile = value["StaticAlphaTileScale"]
        mask_at = build.vector("MULTIPLY_ADD", uv, (tile, tile, 0.0), (0.0, 1.0 - tile, 0.0))
        mask = self._glow_texture(build, submaterial, "TexSlot3", mask_at, is_color=False)
        if mask is not None:
            factors.append(mask.outputs["Alpha"])

        # GetDistanceFadeCloseFactor, GetDistanceFadeFarFactor. A band of no length fades nothing.
        close_start, close_end, far_start, far_end = (
            value[f"DistFade{name}"] ** value["CameraDistanceExponent"] for name in ("CloseStart", "CloseEnd", "FarStart", "FarEnd"))
        falloff = 10.0 ** value["DistanceFadeController"]
        if close_end > 0.0 or far_end > far_start:
            distance = build.add("ShaderNodeCameraData").outputs["View Distance"]
            if close_end > 0.0:
                factors.append(build.math("POWER", build.smoothstep(distance, close_start, close_start + close_end), falloff, label="Close Fade"))
            if far_end > far_start:
                near = build.math("SUBTRACT", 1.0, build.smoothstep(distance, far_start, far_end))
                factors.append(build.math("POWER", near, falloff, label="Far Fade"))

        edge = build.math("DIVIDE", build.facing(), value["EdgeFadeWidth"], clamp=True)
        alpha = build.math("POWER", edge, 2.0 ** value["EdgeFadeCurve"], label="Edge Fade")
        for factor in factors:
            alpha = build.math("MULTIPLY", alpha, factor)
        contrast = value["Contrast"]
        if contrast != 1.0:
            alpha = build.math("POWER", alpha, contrast, label="Contrast")
            if texture is not None:  # white stays white
                channels = build.add("ShaderNodeSeparateColor", {0: colour}).outputs
                colour = build.add("ShaderNodeCombineXYZ", {i: build.math("POWER", channels[i], contrast) for i in range(3)}).outputs[0]
        # The vertex shader multiplies the opacity of the material (MatDifColor.a) in twice.
        vertex = build.add("ShaderNodeVertexColor", layer_name=COLOR_ATTRIBUTE)
        opacity = _attribute(submaterial, "Opacity", 1.0) ** 2
        alpha = build.math("MULTIPLY", alpha, build.math("MULTIPLY", vertex.outputs["Alpha"], opacity, label="Opacity"))

        tint = _authored_attribute_triplet(submaterial, "Diffuse") or (1.0,) * 3
        bright = build.vector("MULTIPLY", colour, tuple(c * (1.0 + _linear_glow(submaterial)) for c in tint), label="Diffuse and Glow")
        light = build.scaled(bright, alpha)
        if "ADDITIVE_BLENDING" in submaterial.decoded_feature_flags.tokens:
            return light, (1.0, 1.0, 1.0, 1.0)
        stays = build.math("SUBTRACT", 1.0, alpha, label="Background")
        return light, build.add("ShaderNodeCombineXYZ", {0: stays, 1: stays, 2: stays}).outputs[0]
