"""Run in Blender: the material settings of each GlassPBR material of a saved package file.

    blender -b <file.blend> --python blender_addon/tests/glass_parity_probe.py -- <result.json>

For each material of shader family ``GlassPBR`` with users: its source (translated or hand
port), the render method, back-face culling, the transparent shadow setting, the group that
the output reads, and the socket that a decal on it takes as host colour
(``BuildersMixin._host_material_color_socket``). Run it on a hand-port file and on a
translated file of the same package and compare (step 18b, WOR-772).
"""

from __future__ import annotations

import json
import sys
from pathlib import Path

import bpy

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from starbreaker_addon.runtime.importer.builders import BuildersMixin  # noqa: E402


def output_group(material: bpy.types.Material) -> str | None:
    for node in material.node_tree.nodes:
        if node.bl_idname == "ShaderNodeOutputMaterial" and node.inputs[0].links:
            source = node.inputs[0].links[0].from_node
            while source.bl_idname == "ShaderNodeGroup" and source.node_tree.name.endswith("Shadowless Wrapper"):
                source = source.inputs[0].links[0].from_node
            tree = getattr(source, "node_tree", None)
            return tree.name if tree is not None else source.bl_idname
    return None


def main() -> None:
    result = Path(sys.argv[sys.argv.index("--") + 1])
    rows = {}
    for material in bpy.data.materials:
        if material.get("starbreaker_shader_family") != "GlassPBR" or not material.users or material.node_tree is None:
            continue
        host = BuildersMixin._host_material_color_socket(material)
        rows[material.name] = {
            "source": str(material.get("starbreaker_material_source", "") or "hand_port"),
            "render_method": getattr(material, "surface_render_method", None),
            "backface_culling": material.use_backface_culling,
            "transparent_shadow": getattr(material, "use_transparent_shadow", None),
            "output": output_group(material),
            "host_color": None if host is None else f"{host.node.bl_idname}:{host.name}",
        }
    result.write_text(json.dumps(rows, indent=1, sort_keys=True), encoding="utf-8")
    print(f"glass materials: {len(rows)}")


main()
