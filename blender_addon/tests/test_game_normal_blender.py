"""Hand-port Normal Map nodes read an exported game normal image correctly.

An exported normal image keeps the game texture's channels in file order. The
engine reads it as ``UnpackNormalMap(c) = ReconstructNormalZ(c.yx)`` (normal x
= green, y = red) in a tangent frame whose bitangent is minus Blender's, so on
a +Z plane with axis-aligned UVs (Blender tangent +X for U, bitangent +Y for
V) a texel ``(r, g, b)`` must give a normal along
``(2g - 1, -(2r - 1), 2b - 1)``.

Runs the add-on's real runtime groups and template patch in headless Blender
(skipped when Blender is not installed). Each group is probed at its Normal
Map node's output (a copy of the group gets an extra output for it); tiny
Cycles renders of the encoded normal are compared with renders of a plain
emission of the expected colour, so colour management cancels out.
"""

from __future__ import annotations

import json
import math
import os
import subprocess
import tempfile
import textwrap
import unittest
from pathlib import Path

ADDON_ROOT = Path(__file__).resolve().parents[1]
BLENDER = Path(os.environ.get("BLENDER_BIN", r"C:\Program Files\Blender Foundation\Blender 5.1\blender.exe"))


def _texel(red: float, green: float) -> tuple[float, float, float]:
    x, y = 2.0 * green - 1.0, 2.0 * red - 1.0
    return (red, green, math.sqrt(max(0.0, 1.0 - x * x - y * y)) * 0.5 + 0.5)


# Red and green differ, so an exchange of the channels or a sign error on
# either axis gives a different normal.
TEXELS = [_texel(0.8, 0.4), _texel(0.3, 0.65), _texel(0.5, 0.5)]


def expected_blender_normal(texel: tuple[float, float, float]) -> list[float]:
    red, green, blue = texel
    n = (2.0 * green - 1.0, -(2.0 * red - 1.0), 2.0 * blue - 1.0)
    length = math.sqrt(sum(c * c for c in n))
    return [c / length for c in n]


# (probe name, group builder expression, colour input, constant inputs)
PROBES = [
    ("principled", "importer._ensure_runtime_principled_group()", "Normal Color", {"Normal Strength": 1.0}),
    ("glass", "importer._ensure_runtime_glass_group()", "Normal Color", {"Normal Strength": 1.0}),
    (
        "hard_surface_macro",
        "importer._ensure_runtime_hard_surface_group()",
        "Macro Normal Color",
        {"Macro Normal Strength": 1.0},
    ),
    ("glass_template", "contract_group('GlassPBR')", "TexSlot2_NormalGloss", {}),
    ("template_patch", "throwaway_template()", "TexSlot3_NormalGloss", {}),
]

# Bundled template groups whose Normal Map nodes must read through the conversion.
TEMPLATE_FAMILIES = ["MeshDecal", "LayerBlend_V2", "GlassPBR", "HardSurface", "Illum"]

SCRIPT = textwrap.dedent(
    """
    import bpy, json, sys, traceback
    sys.path.insert(0, {addon!r})
    from starbreaker_addon.runtime.importer import PackageImporter
    from starbreaker_addon.material_contract import load_bundled_template_contract
    bpy.ops.wm.read_factory_settings(use_empty=True)
    importer = object.__new__(PackageImporter)
    importer.bundled_template_contract = None
    contract = load_bundled_template_contract()
    scene = bpy.context.scene
    scene.render.engine = "CYCLES"
    scene.cycles.samples = 1
    scene.render.resolution_x = scene.render.resolution_y = 4
    scene.view_settings.view_transform = "Standard"
    scene.render.image_settings.file_format = "OPEN_EXR"
    bpy.ops.mesh.primitive_plane_add(size=2)
    plane = bpy.context.object
    cam = bpy.data.objects.new("cam", bpy.data.cameras.new("cam"))
    scene.collection.objects.link(cam)
    cam.location = (0, 0, 3)
    scene.camera = cam

    def render():
        path = bpy.app.tempdir + "normal.exr"
        scene.render.filepath = path
        bpy.ops.render.render(write_still=True)
        img = bpy.data.images.load(path)
        value = list(img.pixels[0:3])
        bpy.data.images.remove(img)
        return value

    def material(build):
        mat = bpy.data.materials.new("m")
        mat.use_nodes = True
        nt = mat.node_tree
        nt.nodes.clear()
        e = nt.nodes.new("ShaderNodeEmission")
        o = nt.nodes.new("ShaderNodeOutputMaterial")
        nt.links.new(e.outputs[0], o.inputs[0])
        build(nt, e)
        plane.data.materials.clear()
        plane.data.materials.append(mat)
        return render()

    def plain(rgb):
        def build(nt, e):
            e.inputs["Color"].default_value = (*rgb, 1.0)
        return material(build)

    def contract_group(family):
        return importer._ensure_contract_group(contract.group_for_shader_family(family))

    def throwaway_template():
        # A template-shaped group: Group Input -> tangent Normal Map -> output,
        # plus an object-space Normal Map and one fed by an RGB node, which the
        # patch must leave alone. The patch runs twice.
        from starbreaker_addon.runtime.importer.game_normal import patch_template_normal_maps
        tree = bpy.data.node_groups.new("SB_Throwaway_v1", "ShaderNodeTree")
        tree.interface.new_socket(name="TexSlot3_NormalGloss", in_out="INPUT", socket_type="NodeSocketColor")
        tree.interface.new_socket(name="Normal", in_out="OUTPUT", socket_type="NodeSocketVector")
        gi = tree.nodes.new("NodeGroupInput")
        go = tree.nodes.new("NodeGroupOutput")
        nm = tree.nodes.new("ShaderNodeNormalMap")
        tree.links.new(gi.outputs["TexSlot3_NormalGloss"], nm.inputs["Color"])
        tree.links.new(nm.outputs["Normal"], go.inputs["Normal"])
        obj = tree.nodes.new("ShaderNodeNormalMap")
        obj.space = "OBJECT"
        tree.links.new(gi.outputs["TexSlot3_NormalGloss"], obj.inputs["Color"])
        rgb = tree.nodes.new("ShaderNodeRGB")
        other = tree.nodes.new("ShaderNodeNormalMap")
        tree.links.new(rgb.outputs[0], other.inputs["Color"])
        patch_template_normal_maps(tree)
        patch_template_normal_maps(tree)
        return tree

    def probe(tree, colour_input, constants, texel):
        copy = tree.copy()
        maps = [n for n in copy.nodes if n.bl_idname == "ShaderNodeNormalMap" and n.space == "TANGENT"
                and n.inputs["Color"].is_linked
                and n.inputs["Color"].links[0].from_node.bl_idname != "ShaderNodeRGB"]
        assert len(maps) == 1, [n.name for n in maps]
        normal_map = maps[0]
        if not normal_map.inputs["Strength"].is_linked:
            normal_map.inputs["Strength"].default_value = 1.0
        copy.interface.new_socket(name="SB Probe", in_out="OUTPUT", socket_type="NodeSocketVector")
        out = next(n for n in copy.nodes if n.bl_idname == "NodeGroupOutput")
        copy.links.new(normal_map.outputs["Normal"], out.inputs["SB Probe"])
        def build(nt, e):
            g = nt.nodes.new("ShaderNodeGroup")
            g.node_tree = copy
            g.inputs[colour_input].default_value = (*texel, 1.0)
            for name, value in constants.items():
                g.inputs[name].default_value = value
            enc = nt.nodes.new("ShaderNodeVectorMath")
            enc.operation = "MULTIPLY_ADD"
            enc.inputs[1].default_value = (0.5, 0.5, 0.5)
            enc.inputs[2].default_value = (0.5, 0.5, 0.5)
            nt.links.new(g.outputs["SB Probe"], enc.inputs[0])
            nt.links.new(enc.outputs[0], e.inputs["Color"])
        return material(build)

    result = {{"probes": {{}}, "templates": {{}}}}
    for name, expr, colour_input, constants in {probes!r}:
        try:
            tree = eval(expr)
            rows = []
            for texel, want in {cases!r}:
                rows.append([probe(tree, colour_input, constants, texel),
                             plain([c * 0.5 + 0.5 for c in want]), want])
            extra = {{}}
            if name == "template_patch":
                extra["combine_nodes"] = sum(1 for n in tree.nodes if n.bl_idname == "ShaderNodeCombineColor")
                extra["untouched"] = sorted(
                    n.inputs["Color"].links[0].from_node.bl_idname
                    for n in tree.nodes
                    if n.bl_idname == "ShaderNodeNormalMap" and (n.space != "TANGENT"
                        or n.inputs["Color"].links[0].from_node.bl_idname == "ShaderNodeRGB")
                )
            result["probes"][name] = {{"rows": rows, **extra}}
        except Exception:
            result["probes"][name] = traceback.format_exc()
    for family in {families!r}:
        try:
            tree = contract_group(family)
            feeds = []
            for n in tree.nodes:
                if n.bl_idname == "ShaderNodeNormalMap" and n.space == "TANGENT" and n.inputs["Color"].is_linked:
                    feeds.append(n.inputs["Color"].links[0].from_node.bl_idname)
            result["templates"][family] = feeds
        except Exception:
            result["templates"][family] = traceback.format_exc()
    print("SB_RESULT", json.dumps(result))
    """
)


@unittest.skipUnless(BLENDER.exists(), "needs Blender 5.1 (BLENDER_BIN or the default install)")
class GameNormalBlenderTests(unittest.TestCase):
    result: dict

    @classmethod
    def setUpClass(cls) -> None:
        cases = [(texel, expected_blender_normal(texel)) for texel in TEXELS]
        with tempfile.TemporaryDirectory() as tmp:
            script = Path(tmp) / "game_normal.py"
            script.write_text(
                SCRIPT.format(addon=str(ADDON_ROOT), probes=PROBES, cases=cases, families=TEMPLATE_FAMILIES),
                encoding="utf-8",
            )
            run = subprocess.run(
                [str(BLENDER), "-b", "--factory-startup", "--python", str(script)],
                capture_output=True, text=True, timeout=300,
            )
        line = next((l for l in run.stdout.splitlines() if l.startswith("SB_RESULT")), None)
        if line is None:
            raise AssertionError(run.stdout[-2000:] + run.stderr[-2000:])
        cls.result = json.loads(line[len("SB_RESULT"):])

    def _assert_probe(self, name: str) -> dict:
        probe = self.result["probes"][name]
        self.assertIsInstance(probe, dict, msg=probe)
        for texel, (value, expected, raw) in zip(TEXELS, probe["rows"]):
            for channel in range(3):
                self.assertAlmostEqual(
                    value[channel], expected[channel], places=2, msg=f"{name} texel={texel} want={raw} got={value}"
                )
        return probe

    def test_principled_group_normal_color(self) -> None:
        self._assert_probe("principled")

    def test_glass_group_normal_color(self) -> None:
        self._assert_probe("glass")

    def test_hard_surface_macro_normal_color(self) -> None:
        self._assert_probe("hard_surface_macro")

    def test_glass_template_normal_gloss(self) -> None:
        self._assert_probe("glass_template")

    def test_template_patch_converts_once_and_only_direct_tangent_links(self) -> None:
        probe = self._assert_probe("template_patch")
        self.assertEqual(probe["combine_nodes"], 1)
        self.assertEqual(probe["untouched"], ["NodeGroupInput", "ShaderNodeRGB"])

    def test_bundled_templates_read_normals_through_the_conversion(self) -> None:
        for family in TEMPLATE_FAMILIES:
            feeds = self.result["templates"][family]
            self.assertIsInstance(feeds, list, msg=f"{family}: {feeds}")
            self.assertTrue(feeds, msg=f"{family} has no tangent Normal Map fed by a link")
            self.assertEqual(set(feeds), {"ShaderNodeCombineColor"}, msg=family)


if __name__ == "__main__":
    unittest.main()
