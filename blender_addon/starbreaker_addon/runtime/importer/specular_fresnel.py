"""The Fresnel terms of ``SB To Principled`` (``to_principled.py``): how the specular share of a
surface is split from its diffuse.

- ``_env_fresnel``: the engine's environment Fresnel, the colour of the Game match added specular (WOR-2441).
- ``_largest_f0``: the largest channel of F0, clamped; the Principled IOR comes from it.
- ``_channel_diffuse``: in Realistic, each channel of the diffuse keeps its own share under a coloured
  F0, where Cycles' layering dims all channels by the largest one (WOR-2518).
"""

from __future__ import annotations

from typing import Any, Callable

from ..constants import (
    ENV_FRESNEL_DIELECTRIC_F0,
    ENV_FRESNEL_GLOSS_DIVISOR_SLOPE,
    ENV_FRESNEL_ROUGH_DIVISOR,
    TO_PRINCIPLED_F0_MAX,
    TO_PRINCIPLED_F0_MIN,
)
from ..node_utils import _input_socket


def _env_fresnel(nodes: Any, links: Any, value: dict[str, Any], coat: Any, math: Callable[..., Any]) -> Any:
    """The engine's specular colour (WOR-2441): ``EnvProbeGGXApprox`` (``ShadeLib``) as
    ``MergedTiledShading`` uses it, ``specular *= envFresnel.rgb`` then ``lerp(specular, coat
    reflection, envFresnel.a * coat)``. With ``F = saturate(1 - N.V)^5``: ``rgb = lerp(F0,
    saturate(mean(F0) / 0.02), F / (40 - 39 * smoothness))``, ``a = lerp(0.02, 1, F)``. The colour is
    ``rgb * (1 - coat * a)``; the coat lobe adds the coat reflection."""
    geometry = nodes.new("ShaderNodeNewGeometry")
    facing = nodes.new("ShaderNodeVectorMath")
    facing.operation, facing.label = "DOT_PRODUCT", "N.V"
    links.new(value["normal"], facing.inputs[0])
    links.new(geometry.outputs["Incoming"], facing.inputs[1])
    away = math("SUBTRACT", 1.0, facing.outputs["Value"], label="Saturate 1 - N.V")
    away.node.use_clamp = True
    grazing = math("POWER", away, 5.0, label="Fresnel Weight")
    gloss_divisor = math("SUBTRACT", ENV_FRESNEL_ROUGH_DIVISOR,
                         math("MULTIPLY", ENV_FRESNEL_GLOSS_DIVISOR_SLOPE, value["smoothness"]))
    mean = nodes.new("ShaderNodeVectorMath")
    mean.operation, mean.label = "DOT_PRODUCT", "Mean F0"
    links.new(value["reflectance"], mean.inputs[0])
    mean.inputs[1].default_value = (1.0 / 3.0,) * 3
    f90 = math("DIVIDE", mean.outputs["Value"], ENV_FRESNEL_DIELECTRIC_F0, label="F90")
    f90.node.use_clamp = True
    fresnel = nodes.new("ShaderNodeMix")
    fresnel.data_type, fresnel.factor_mode, fresnel.clamp_factor, fresnel.label = "VECTOR", "NON_UNIFORM", False, "Env Fresnel"
    links.new(math("DIVIDE", grazing, gloss_divisor, label="Env Fresnel Weight"), fresnel.inputs[1])
    links.new(value["reflectance"], fresnel.inputs[4])
    links.new(f90, fresnel.inputs[5])
    share = math("MULTIPLY_ADD", grazing, 1.0 - ENV_FRESNEL_DIELECTRIC_F0, ENV_FRESNEL_DIELECTRIC_F0, label="Coat Share")
    keep = math("SUBTRACT", 1.0, math("MULTIPLY", coat, share), label="Specular Under Coat")
    colour = nodes.new("ShaderNodeVectorMath")
    colour.operation, colour.label = "SCALE", "Specular Colour"
    links.new(fresnel.outputs[1], colour.inputs[0])
    links.new(keep, colour.inputs[3])
    return colour.outputs[0]


def _largest_f0(nodes: Any, links: Any, value: dict[str, Any], math: Callable[..., Any]) -> Any:
    """The largest channel of the reflectance (F0), clamped to ``TO_PRINCIPLED_F0_MIN`` .. ``_MAX``."""
    separate = nodes.new("ShaderNodeSeparateXYZ")
    links.new(value["reflectance"], separate.inputs[0])
    largest = math("MAXIMUM", math("MAXIMUM", separate.outputs[0], separate.outputs[1]), separate.outputs[2])
    clamp = nodes.new("ShaderNodeClamp")
    clamp.label = "Largest F0"
    links.new(largest, clamp.inputs[0])
    clamp.inputs[1].default_value, clamp.inputs[2].default_value = TO_PRINCIPLED_F0_MIN, TO_PRINCIPLED_F0_MAX
    return clamp.outputs[0]


def _channel_diffuse(nodes: Any, links: Any, main: Any, value: dict[str, Any], realistic: Any, math: Callable[..., Any]) -> None:
    """In Realistic, the base colour of ``main`` times ``(1 - F0_c) / (1 - max F0)``: each channel of the
    diffuse keeps its own share under the specular layer (WOR-2518).

    Cycles dims the layers below the dielectric specular by the largest channel of that layer's albedo
    (``closure_layering_weight``: ``1 - reduce_max(albedo)``). Its tinted Fresnel is ``F_c = F0_c +
    (1 - F0_c) * s(angle)``, so the light left for channel c is ``(1 - F0_c) * (1 - s)`` and the ratio to
    the largest channel's share is ``(1 - F0_c) / (1 - max F0)`` at every angle. A grey F0 keeps its base
    colour. A coloured F0 (Shimmerscale: green F0 0.58 over a purple diffuse) no longer takes the purple
    away with its green share. Game match has no specular layer, so its base colour stays as it is.
    Written as ``albedo + albedo * (max F0 - F0) * realistic / (1 - max F0)``.
    """
    largest = _largest_f0(nodes, links, value, math)
    above = nodes.new("ShaderNodeVectorMath")
    above.operation, above.label = "SUBTRACT", "Largest F0 - F0"
    links.new(largest, above.inputs[0])
    links.new(value["reflectance"], above.inputs[1])
    share = nodes.new("ShaderNodeVectorMath")
    share.operation, share.label = "SCALE", "Diffuse Share Above Largest"
    links.new(above.outputs[0], share.inputs[0])
    links.new(math("DIVIDE", realistic, math("SUBTRACT", 1.0, largest), label="Realistic / (1 - Largest F0)"), share.inputs[3])
    base = _input_socket(main, "Base Color")
    albedo = base.links[0].from_socket
    colour = nodes.new("ShaderNodeVectorMath")
    colour.operation, colour.label = "MULTIPLY_ADD", "Diffuse Per Channel"
    links.new(albedo, colour.inputs[0])
    links.new(share.outputs[0], colour.inputs[1])
    links.new(albedo, colour.inputs[2])
    links.new(colour.outputs[0], base)
