"""Projected decal blend formulas and the composition reference (bpy-free, WOR-1065).

Paraphrased from the game's ``Decal`` pass (``ProjectedDecalPS``) and its shared
includes; ``docs/retirement/projector-composition.md`` records the rules:

* ``overlay_blend_approx`` / ``overlay_blend``: ``OverlayBlendApprox`` and
  ``OverlayBlend`` of ``layerLib`` (``x = sqrt(ToLinear(0.5))``, ``ToLinear`` the
  exact sRGB curve of ``common``).
* ``add_detail_normals``: ``AddDetailNormals(base, detail, up)`` of ``NormalsCommon``.
* ``blend_normals``: the G-buffer stores ``n / max|n|``, so an alpha-blended normal
  is ``normalize(lerp(Nr / max|Nr|, Nd / max|Nd|, a))``.
* ``compose``: clip, attenuation, opacity, the blend modes, then one alpha-blend per
  G-buffer target with its own weight (colour, normal, gloss/specular).

``compose`` is the reference the ``SB Projected Decal`` node group is tested
against (``importer/projected_decal_nodes.py``). Values are linear; the colour
space of the game's albedo target during blending is not proved (doc, Limits).
"""

from __future__ import annotations

import math
from typing import Any, Sequence

from .detail_utils import RECONSTRUCT_EPSILON, shader_normal_to_blender, unpack_normal_map

Vec3 = tuple[float, float, float]

#: ``GetLuminance`` of the engine (Rec. 709 weights): the reflectance a decal writes.
LUMINANCE_WEIGHTS: Vec3 = (0.2126, 0.7152, 0.0722)
#: ``AlbedoBlendMode`` (``Decal`` shader enum): Over, Overlay, Multiply, InverseOverlay.
ALBEDO_OVER, ALBEDO_OVERLAY, ALBEDO_MULTIPLY, ALBEDO_INVERSE_OVERLAY = 0, 1, 2, 3
#: ``NormalBlendMode``: Over, AddDetail. ``SpecGlossBlendMode``: Over, Overlay.
NORMAL_OVER, NORMAL_ADD_DETAIL = 0, 1
SPEC_GLOSS_OVER, SPEC_GLOSS_OVERLAY = 0, 1


def srgb_to_linear(value: float) -> float:
    """``ToLinear`` of the shader include ``common`` (the exact sRGB curve)."""
    return value / 12.92 if value < 0.04045 else ((value + 0.055) / 1.055) ** 2.4


#: ``x`` of ``OverlayBlendApprox``.
OVERLAY_APPROX_MID = math.sqrt(srgb_to_linear(0.5))


def dot(a: Sequence[float], b: Sequence[float]) -> float:
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]


def normalized(v: Sequence[float]) -> Vec3:
    length = math.sqrt(dot(v, v))
    return (v[0] / length, v[1] / length, v[2] / length)


def lerp(a: float, b: float, t: float) -> float:
    return a + (b - a) * t


def saturate(value: float) -> float:
    return max(0.0, min(1.0, value))


def luminance(rgb: Sequence[float]) -> float:
    return dot(rgb, LUMINANCE_WEIGHTS)


def smoothstep(edge0: float, edge1: float, value: float) -> float:
    t = saturate((value - edge0) / (edge1 - edge0))
    return t * t * (3.0 - 2.0 * t)


def overlay_blend_approx(a: float, b: float) -> float:
    x = OVERLAY_APPROX_MID
    z = 1.0 / (1.0 - x)
    sa, sb = math.sqrt(a), math.sqrt(b)
    result = sa * sb / x if sa < x else z * sa + z * sb - z * sa * sb - (z - 1.0)
    return result * result


def overlay_blend(a: float, b: float) -> float:
    return 2.0 * a * b if a < 0.5 else 2.0 * a + 2.0 * b - 2.0 * a * b - 1.0


def add_detail_normals(base: Sequence[float], detail: Sequence[float], up: Sequence[float]) -> Vec3:
    base = [b + u for b, u in zip(base, up)]
    along = 2.0 * dot(detail, up)
    detail = [along * u - d for d, u in zip(detail, up)]
    bd, bu = dot(base, detail), dot(base, up)
    return normalized([b * bd - d * bu for b, d in zip(base, detail)])


def _max_abs_encoded(n: Sequence[float]) -> list[float]:
    largest = max(abs(n[0]), abs(n[1]), abs(n[2]))
    return [c / largest for c in n]


def blend_normals(receiver: Sequence[float], decal: Sequence[float], weight: float) -> Vec3:
    r, d = _max_abs_encoded(receiver), _max_abs_encoded(decal)
    return normalized([lerp(a, b, weight) for a, b in zip(r, d)])


def decal_world_normal(texel_rgb: Sequence[float], x_axis: Sequence[float], y_axis: Sequence[float], z_axis: Sequence[float]) -> Vec3:
    """``UnpackNormalMap`` of a decal texel, in the projector frame with Y flipped:
    ``R * (nx, -ny, nz)`` (``attribs.NormalCR = transform_quat_vec(qTSToCR, (1, -1, 1) * NormalTS)``)."""
    n = shader_normal_to_blender(unpack_normal_map(texel_rgb[0], texel_rgb[1]))
    return normalized([n[0] * a + n[1] * b + n[2] * c for a, b, c in zip(x_axis, y_axis, z_axis)])


def decal_layer(material: Any, base: Sequence[float], *, normal_texel: Sequence[float] | None, smoothness_texel: float,
                axes: tuple[Sequence[float], Sequence[float], Sequence[float]], specular_texel: Sequence[float] = (1.0, 1.0, 1.0),
                opacity_texel: float = 1.0) -> dict[str, Any]:
    """The decal's layer values after the material multiplies (``GetLayerAttribsDefault``, then
    ``MatDifColor.rgb``, ``MatSpecColor``): ``base`` is the base colour texel (linear rgb, alpha)."""
    x_axis, y_axis, z_axis = axes
    normal = decal_world_normal(normal_texel, x_axis, y_axis, z_axis) if normal_texel is not None else normalized(z_axis)
    return {
        "albedo": tuple(c * d for c, d in zip(base[:3], material.diffuse)),
        "alpha": base[3] * opacity_texel,
        "normal": normal,
        "smoothness": smoothness_texel * material.gloss,
        "reflectance": luminance([s * m for s, m in zip(specular_texel, material.specular)]),
    }


def attenuation(w: float, normal: Sequence[float], z_axis: Sequence[float], alpha_falloff: float, threshold: float) -> float:
    """``(1 - |2w - 1|^AlphaFalloff) * smoothstep(T, 1, clamp(dot(N, Z), T, 1))`` (``CalculateAngleAttenuation``)."""
    depth = 1.0 - saturate(abs(2.0 * w - 1.0) ** alpha_falloff)
    cosine = max(threshold, min(1.0, dot(normal, z_axis)))
    return depth * smoothstep(threshold, 1.0, cosine)


def compose(receiver: dict[str, Any], decal: dict[str, Any], material: Any, *, local: Sequence[float],
            z_axis: Sequence[float], instance_opacity: float = 1.0) -> dict[str, Any]:
    """One projector on one receiver point. ``local`` is the point in the projector's unit cube."""
    inside = all(abs(c) <= 1.0 for c in local)
    w = (1.0 - local[2]) / 2.0
    receiver_normal = normalized(receiver["normal"])
    atten = attenuation(w, receiver_normal, z_axis, material.alpha_falloff, material.angle_fade_threshold)
    opacity = material.opacity * instance_opacity * atten * decal["alpha"] * (1.0 if inside else 0.0)
    # The blend factors of a fixed-point (UNORM) G-buffer target are clamped to [0, 1].
    weight_color = saturate(opacity * material.color_blend_factor)
    weight_normal = saturate(opacity * material.normal_blend_factor)
    weight_gloss = saturate(opacity * material.glossy_specular_blend_factor)

    r_albedo, d_albedo = receiver["albedo"], decal["albedo"]
    mode = material.albedo_blend_mode
    if mode == ALBEDO_OVERLAY:
        d_albedo = [overlay_blend_approx(a, b) for a, b in zip(r_albedo, d_albedo)]
    elif mode == ALBEDO_MULTIPLY:
        d_albedo = [a * b for a, b in zip(r_albedo, d_albedo)]
    elif mode == ALBEDO_INVERSE_OVERLAY:
        d_albedo = [overlay_blend_approx(b, a) for a, b in zip(r_albedo, d_albedo)]
    d_normal = decal["normal"]
    if material.normal_blend_mode == NORMAL_ADD_DETAIL:
        d_normal = add_detail_normals(receiver_normal, d_normal, z_axis)
    d_reflectance, d_smoothness = decal["reflectance"], decal["smoothness"]
    if material.spec_gloss_blend_mode == SPEC_GLOSS_OVERLAY:
        d_reflectance = overlay_blend_approx(luminance(receiver["reflectance"]), d_reflectance)
        d_smoothness = overlay_blend(receiver["smoothness"], d_smoothness)
    return {
        "albedo": tuple(lerp(a, b, weight_color) for a, b in zip(r_albedo, d_albedo)),
        "normal": blend_normals(receiver_normal, d_normal, weight_normal),
        "smoothness": lerp(receiver["smoothness"], d_smoothness, weight_gloss),
        "reflectance": tuple(lerp(a, d_reflectance, weight_gloss) for a in receiver["reflectance"]),
        "opacity": opacity,
    }


__all__ = [
    "LUMINANCE_WEIGHTS", "OVERLAY_APPROX_MID", "RECONSTRUCT_EPSILON", "add_detail_normals", "attenuation", "blend_normals",
    "compose", "decal_layer", "decal_world_normal", "dot", "luminance", "normalized", "overlay_blend",
    "overlay_blend_approx", "saturate", "smoothstep", "srgb_to_linear",
]
