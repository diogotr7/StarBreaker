"""Game reflectance (F0) -> Blender Principled BSDF "Specular IOR Level".

The game's material specular value is the reflectance at normal incidence
(F0): its shaders use it directly in the Fresnel term. Blender's Principled
BSDF (4.0+) has no F0 input. For a dielectric it computes

    F0 = ((IOR - 1) / (IOR + 1))^2 * 2 * Specular IOR Level

so a level of 0.5 gives the F0 of the IOR. The hand port keeps the IOR at
:data:`SURFACE_IOR` (Blender's default, F0 0.04 at level 0.5) and divides the
game F0 by ``2 * ((IOR - 1) / (IOR + 1))^2`` = 0.08.

:func:`link_reflectance` makes that link. ``skin.py`` does the same division.
"""

from __future__ import annotations

from typing import Any

from ..node_utils import _input_socket

#: IOR of the Principled BSDF of a hand-port surface.
SURFACE_IOR = 1.5


def specular_level_per_f0(ior: float = SURFACE_IOR) -> float:
    """``Specular IOR Level`` that gives an F0 of 1.0 at ``ior`` (linear)."""
    return 1.0 / (2.0 * ((ior - 1.0) / (ior + 1.0)) ** 2)


def link_reflectance(nodes: Any, links: Any, principled: Any, f0_socket: Any, *, location: tuple[float, float] = (0.0, 0.0)) -> None:
    """Make ``principled`` reflect ``f0_socket`` (the game F0) at normal incidence."""
    level = _input_socket(principled, "Specular IOR Level", "Specular")
    if level is None:
        return
    _input_socket(principled, "IOR").default_value = SURFACE_IOR
    scale = nodes.new("ShaderNodeMath")
    scale.location = location
    scale.operation = "MULTIPLY"
    scale.label = "F0 -> Specular IOR Level"
    links.new(f0_socket, scale.inputs[0])
    scale.inputs[1].default_value = specular_level_per_f0()
    links.new(scale.outputs[0], level)
