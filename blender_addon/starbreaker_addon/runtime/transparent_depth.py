"""Cycles' transparent bounce limit of a scene with a package in it (WOR-2059). bpy-free.

Cycles ends a ray after ``transparent_max_bounces`` transparent surfaces and returns black.
Each discarded pixel of an alpha-tested material (a Transparent BSDF in Blender) is such a
surface. Hair cards stack far deeper than Cycles' default of 8: on the default male, one
view ray crosses up to ~80 beard, brow and hair card faces. Past the limit the render shows
hard black shapes of the cards (the sideburn and moustache patches of WOR-2043).

The engine has no such limit: HairPBR cards draw in the G-buffer pass with a discard and a
depth test, so the nearest kept pixel wins however many cards lie in front of it. So the
scene gets Cycles' own maximum, not a tuned depth. A limit costs nothing where rays meet
fewer layers.

- ``apply(cycles)``: raise a scene's ``cycles.transparent_max_bounces`` to the maximum;
  returns True when it changed the value.
- ``apply_to_context(context)``: the same on the context's scene (package import and
  material refresh call it).
"""

from __future__ import annotations

#: Cycles' hard maximum of ``transparent_max_bounces`` (Blender 5.3 RNA).
TRANSPARENT_MAX_BOUNCES = 1024


def apply(cycles) -> bool:
    if cycles.transparent_max_bounces >= TRANSPARENT_MAX_BOUNCES:
        return False
    cycles.transparent_max_bounces = TRANSPARENT_MAX_BOUNCES
    return True


def apply_to_context(context) -> bool:
    return apply(context.scene.cycles)
