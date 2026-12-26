"""Lamp terms only the game has, switched by the lighting mode (WOR-1994).

Rule: ``blender_addon/AGENTS.md``, "Lighting mode". Four lamp terms follow the engine but are not
physical, so they run in Game match only:

- the camera-distance fade (WOR-1966, ``lamp_camera_fade.py``): each lamp dimmed by its distance to
  the camera through its ``LightFadeParams`` (node ``camera fade``, built by the Game match pass);
- the radius fade ``saturate((1 - d/R) / f)^2``: the engine cuts every light off at its radius
  (node ``fade window``, punctual and planar lamps);
- the light clip box (WOR-1533): no light outside an authored box (node ``box squared``);
- the ``specular_multiplier`` split (WOR-1576, ``light_specular.py``): the lamp hidden from glossy
  rays plus a glossy-only copy at ``k`` times the energy (the copy's data carries ``k``).

In Realistic ``apply_lamp_game_terms`` mutes the links out of each named node, so the input they
fed reads its own value, set to 1; it hides the glossy copies from render and shows every other
lamp to glossy rays. The window's falloff curve and the light power stay in both modes: they are
the light's calibration. Game match unmutes the links and undoes what the Realistic run marked.
The exporter (``starbreaker-blend`` ``light_tree.rs``, ``light_tree_clip.rs``) and
``importer/light_power.py`` give the nodes these names (``lamp_camera_fade.py`` its own). ``area_lights.apply_area_lights`` calls it.
"""

from __future__ import annotations

from typing import Any, Iterable

from .lamp_camera_fade import CAMERA_FADE_NODE
from .light_specular import PROP_LIGHT_SPECULAR_MULTIPLIER

#: Names of the lamp-tree nodes whose output is a game-only factor (``importer/light_power.py`` has
#: the same; it is loaded on its own in tests, so it cannot import them from here).
FADE_NODE = "fade window"
CLIP_BOX_NODE = "box squared"
GAME_TERM_NODES = (FADE_NODE, CLIP_BOX_NODE, CAMERA_FADE_NODE)
#: On a lamp object the Realistic run changed: ``hide_render`` (a glossy copy) or ``visible_glossy``.
PROP_REALISTIC_CHANGED = "starbreaker_realistic_changed"


def apply_lamp_game_terms(lamps: Iterable[Any], game_match: bool) -> dict[str, int]:
    """Switch the game-only terms of ``lamps`` on (Game match) or off (Realistic); return counts."""
    counts = {"game_term_links_muted": 0, "glossy_copies_hidden": 0, "lamps_glossy_shown": 0}
    for lamp in lamps:
        tree = getattr(lamp.data, "node_tree", None)
        for link in tree.links if tree is not None else ():
            if link.from_node.name not in GAME_TERM_NODES:
                continue
            link.is_muted = not game_match
            if not game_match:
                link.to_socket.default_value = 1.0
                counts["game_term_links_muted"] += 1
        if game_match:
            if lamp.get(PROP_REALISTIC_CHANGED):
                if PROP_LIGHT_SPECULAR_MULTIPLIER in lamp.data:
                    lamp.hide_render = False
                else:
                    lamp.visible_glossy = False
                del lamp[PROP_REALISTIC_CHANGED]
            continue
        if PROP_LIGHT_SPECULAR_MULTIPLIER in lamp.data:
            if not lamp.hide_render:
                lamp.hide_render = True
                lamp[PROP_REALISTIC_CHANGED] = True
            counts["glossy_copies_hidden"] += lamp.hide_render
        else:
            if not lamp.visible_glossy:
                lamp.visible_glossy = True
                lamp[PROP_REALISTIC_CHANGED] = True
            counts["lamps_glossy_shown"] += bool(lamp.get(PROP_REALISTIC_CHANGED))
    return counts
