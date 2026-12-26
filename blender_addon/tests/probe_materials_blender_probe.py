"""Blender side of ``test_probe_materials_blender.py``: the materials that the add-on makes for a
probe box and for lit fog, as JSON. The values are synthetic, not game data.

    blender -b --factory-startup --python-exit-code 1 --python probe_materials_blender_probe.py -- <out.json>
"""

import json
import sys
from pathlib import Path

import bpy
from mathutils import Euler, Matrix

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from starbreaker_addon.runtime.importer.environment_probe_nodes import build_fill_material  # noqa: E402
from starbreaker_addon.runtime.importer.fog_volumes import _fog_material  # noqa: E402

SETTINGS = ("operation", "use_clamp", "vector_type", "convert_from", "convert_to", "interpolation", "interpolation_type", "projection")
LIGHTS = [{"position": (1.0, 2.0, 3.0), "radius": 5.0, "colour": (1.5, 0.5, 1.0)}]
MEDIUM = {"density": 0.1, "offset": 0.25, "inv_soft_edge": 1.6, "noise_offset": 0.5}


def value(socket):
    found = getattr(socket, "default_value", None)
    return found if found is None or isinstance(found, (int, float, str)) else list(found)


def dump(material) -> dict:
    tree = material.node_tree
    return {
        "nodes": [{
            "name": node.name, "type": node.bl_idname,
            "settings": {name: getattr(node, name) for name in SETTINGS if hasattr(node, name)},
            "image": node.image.name if getattr(node, "image", None) else None,
            "inputs": [[socket.identifier, socket.enabled, value(socket)] for socket in node.inputs],
        } for node in tree.nodes],
        "links": sorted([link.from_node.name, link.from_socket.identifier, link.to_node.name, link.to_socket.identifier] for link in tree.links),
    }


images = {name: bpy.data.images.new(name, 2, 1) for name in ("near small", "near large", "far small", "far large")}
own = {
    "local": None, "half": [1.0, 2.0, 4.0], "falloff_max": 0.25, "color": (1.0, 0.5, 0.25), "intensity": 2.0, "specular_multiplier": 0.5,
    "diffuse_image": images["near small"], "specular_image": images["near large"],
}
other = {
    **own, "local": Matrix.LocRotScale((1.0, -2.0, 0.5), Euler((0.1, 0.2, 0.3)), None), "falloff_max": 0.0, "intensity": 3.0,
    "diffuse_image": images["far small"], "specular_image": images["far large"],
}
rows = [[1.0, 0.0, 0.0, 0.5], [0.0, 0.0, 2.0, -1.0], [0.0, -4.0, 0.0, 0.25], [0.0, 0.0, 0.0, 1.0]]
fog = [{"to_box": rows, "to_cube": rows, "image": images[name], "color": (1.0, 0.5, 0.25), "intensity": 2.0} for name in ("near small", "far small")]

target = Path(sys.argv[sys.argv.index("--") + 1])
target.write_text(json.dumps({
    # The other probe is first in the engine's order.
    "box": dump(build_fill_material(bpy.data.materials.new("box"), [other, own], LIGHTS)),
    "fog": dump(_fog_material("fog", "ellipsoid", (0.25, 0.5, 1.0), MEDIUM, fog, LIGHTS)),
    "hard fog": dump(_fog_material("hard fog", "box", (0.25, 0.5, 1.0), {**MEDIUM, "inv_soft_edge": None}, fog[:1])),
}), encoding="utf-8")
