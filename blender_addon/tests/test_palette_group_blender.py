"""The palette node group has a value node only for a finish (or a decal colour) that the package has.

Runs the add-on's real palette group builder in headless Blender (skipped when
``BLENDER_BIN`` does not name it). A palette of an older exporter has a null
gloss, or the DataCore byte: the group must not put a number in its place.

An output with no value node still gives a number to a material that links it:
the default of the interface socket (0.0, black). So each material that links
it must be in the report. The second test checks this for the mesh-decal host
clone, which is made after the report on its base material.
"""

from __future__ import annotations

import json
import os
import subprocess
import textwrap
import unittest
from pathlib import Path

ADDON_ROOT = Path(__file__).resolve().parents[1]
BLENDER = Path(os.environ.get("BLENDER_BIN", r"C:\Program Files\Blender Foundation\Blender 5.1\blender.exe"))

WHITE = [1.0, 1.0, 1.0]
PALETTE = {
    "id": "palette/test",
    "primary": WHITE,
    "secondary": WHITE,
    "tertiary": WHITE,
    "glass": WHITE,
    "finish": {
        "primary": {"specular": [0.25, 0.5, 0.75], "glossiness": 0.5},
        "secondary": {"specular": None, "glossiness": None},
        "tertiary": {"specular": [0.25, 0.5, 0.75], "glossiness": 171.0},
    },
    "decal": {"red": [0.75, 0.25, 0.5], "green": None, "blue": [0.125, 0.25, 1.0]},
}

SCRIPT = textwrap.dedent(
    """
    import bpy, json, sys, types
    sys.path.insert(0, {addon!r})
    from starbreaker_addon.manifest import PaletteRecord
    from starbreaker_addon.runtime.importer import PackageImporter
    bpy.ops.wm.read_factory_settings(use_empty=True)
    importer = object.__new__(PackageImporter)
    importer.package = types.SimpleNamespace(package_name="test", resolve_path=lambda path: None)
    importer.package_root = None
    group = importer._ensure_palette_group(PaletteRecord.from_value({palette!r}))
    output = next(node for node in group.nodes if node.bl_idname == "NodeGroupOutput")
    values = {{}}
    for socket in output.inputs:
        if socket.name.endswith(("SpecColor", "Glossiness")) or socket.name in ("Decal Red", "Decal Green", "Decal Blue"):
            value = socket.links[0].from_socket.default_value if socket.is_linked else None
            values[socket.name] = value if value is None or isinstance(value, float) else list(value)[:3]
    print("RESULT " + json.dumps(values))
    """
)

CLONE_SCRIPT = textwrap.dedent(
    """
    import bpy, json, sys, types
    sys.path.insert(0, {addon!r})
    from starbreaker_addon.manifest import PaletteRecord
    from starbreaker_addon.runtime.constants import PROP_PALETTE_FINISH_REPORT
    from starbreaker_addon.runtime.importer import PackageImporter
    bpy.ops.wm.read_factory_settings(use_empty=True)
    importer = object.__new__(PackageImporter)
    importer.package = types.SimpleNamespace(package_name="test", resolve_path=lambda path: None)
    importer.package_root = bpy.data.objects.new("root", None)
    decal_tree = bpy.data.node_groups.new("SB_MeshDecal_test", "ShaderNodeTree")
    for name, kind in (("Host Tint", "Color"), ("Host Specular Tint", "Color"), ("Host Roughness", "Float")):
        decal_tree.interface.new_socket(name=name, in_out="INPUT", socket_type="NodeSocket" + kind)
    decal = bpy.data.materials.new("decal")
    decal.use_nodes = True
    decal.node_tree.nodes.new("ShaderNodeGroup").node_tree = decal_tree
    result = {{}}
    for channel in ("primary", "secondary", "tertiary"):
        clone = importer._ensure_mesh_decal_host_variant(decal, channel, PaletteRecord.from_value({palette!r}))
        node = next(n for n in clone.node_tree.nodes if n.bl_idname == "ShaderNodeGroup" and n.node_tree == decal_tree)
        result[clone.name] = [name for name in ("Host Specular Tint", "Host Roughness") if node.inputs[name].is_linked]
    result["report"] = json.loads(importer.package_root.get(PROP_PALETTE_FINISH_REPORT) or "{{}}")
    print("RESULT " + json.dumps(result))
    """
)


def run_blender(script: str) -> tuple[str | None, str]:
    done = subprocess.run(
        [str(BLENDER), "-b", "--factory-startup", "--python-expr", script],
        capture_output=True,
        text=True,
        timeout=300,
    )
    line = next((row for row in done.stdout.splitlines() if row.startswith("RESULT ")), None)
    return line, done.stdout[-2000:] + done.stderr[-2000:]


@unittest.skipUnless(BLENDER.is_file(), "Blender is not installed")
class PaletteGroupBlenderTests(unittest.TestCase):
    def test_the_group_has_no_value_for_a_finish_that_the_package_lacks(self) -> None:
        script = SCRIPT.format(addon=str(ADDON_ROOT), palette=PALETTE)
        line, output = run_blender(script)
        self.assertIsNotNone(line, output)
        values = json.loads(line[len("RESULT "):])
        self.assertEqual(
            values,
            {
                "Primary SpecColor": [0.25, 0.5, 0.75],
                "Primary Glossiness": 0.5,
                "Secondary SpecColor": None,
                "Secondary Glossiness": None,
                "Tertiary SpecColor": [0.25, 0.5, 0.75],
                "Tertiary Glossiness": None,
                "Glass SpecColor": None,
                "Glass Glossiness": None,
                "Decal Red": [0.75, 0.25, 0.5],
                "Decal Green": None,
                "Decal Blue": [0.125, 0.25, 1.0],
            },
        )

    def test_a_mesh_decal_host_clone_that_reads_a_missing_finish_is_reported(self) -> None:
        line, output = run_blender(CLONE_SCRIPT.format(addon=str(ADDON_ROOT), palette=PALETTE))
        self.assertIsNotNone(line, output)
        result = json.loads(line[len("RESULT "):])
        # Each clone links the finish of its channel, with or without a value in the package.
        for channel in ("primary", "secondary", "tertiary"):
            self.assertEqual(result[f"decal__host_{channel}"], ["Host Specular Tint", "Host Roughness"])
        self.assertEqual(
            result["report"],
            {
                "decal__host_secondary": {"palette": "palette/test", "missing": ["secondary gloss", "secondary specular"]},
                "decal__host_tertiary": {"palette": "palette/test", "missing": ["tertiary gloss"]},
            },
        )


if __name__ == "__main__":
    unittest.main()
