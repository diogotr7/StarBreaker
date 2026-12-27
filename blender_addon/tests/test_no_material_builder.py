"""The exporter makes every material; the add-on makes none (WOR-3924).

This test fails when someone puts code in the add-on that makes a material, a shader node group or a shader node. Only
the node tree of a light or of the world is allowed, in the files of ``SHADER_NODES``. A fault in a material is a fault
of the exporter (``crates/starbreaker-nodes``): repair it there and export again. ``material.copy()`` is allowed: a
glow or wear slider changes values in a copy of a finished material.

Modifiers are geometry nodes, which draw nothing: the files of ``GEOMETRY_NODES`` make them."""

from __future__ import annotations

import ast
import unittest
from pathlib import Path

ADDON = Path(__file__).resolve().parents[1] / "starbreaker_addon"
#: The nodes of a lamp or a world, and what the file is for.
SHADER_NODES = {
    "runtime/fill_light.py": "the fill light",
    "runtime/lamp_camera_fade.py": "the camera fade of a lamp",
    "runtime/skybox_world.py": "the world",
}
GEOMETRY_NODES = {
    "character/armour_scene.py",
    "runtime/importer/glass_panes.py",
    "runtime/importer/nodraw_faces.py",
    "runtime/importer/skin_medium.py",
}


def _chain(node: ast.AST) -> list[str]:
    """The names of ``a.b.c``, also behind a call or an index."""
    names: list[str] = []
    while True:
        if isinstance(node, ast.Attribute):
            names.append(node.attr)
            node = node.value
        elif isinstance(node, (ast.Call, ast.Subscript)):
            node = node.func if isinstance(node, ast.Call) else node.value
        else:
            return [*([node.id] if isinstance(node, ast.Name) else []), *reversed(names)]


def makes(source: str) -> list[tuple[int, str]]:
    """The line and the kind of each place that makes a material, a shader group or a node. A text with a shader
    node type or the tree type counts too, so another name for ``nodes`` or ``new`` does not hide the code."""
    found = []
    tree = ast.parse(source)
    docs = {id(node.value) for node in ast.walk(tree) if isinstance(node, ast.Expr)}
    for node in ast.walk(tree):
        if isinstance(node, ast.Attribute) and node.attr == "new":
            owner = (_chain(node.value) or [""])[-1]
            if owner in ("materials", "material", "nodes"):  # `material`: the operator
                found.append((node.lineno, "node" if owner == "nodes" else "material"))
        elif isinstance(node, ast.Constant) and isinstance(node.value, str) and id(node) not in docs:
            if node.value == "ShaderNodeTree":
                found.append((node.lineno, "shader group"))
    return found


class NoMaterialBuilderTests(unittest.TestCase):
    def test_the_add_on_makes_no_material(self) -> None:
        wrong, light_files, geometry_files = [], set(), set()
        for path in sorted(ADDON.rglob("*.py")):
            name = path.relative_to(ADDON).as_posix()
            for line, kind in makes(path.read_text(encoding="utf-8")):
                if kind == "node" and name in SHADER_NODES:
                    light_files.add(name)
                elif kind == "node" and name in GEOMETRY_NODES:
                    geometry_files.add(name)
                else:
                    wrong.append(f"{name}:{line} makes a {kind}")
        self.assertEqual(wrong, [], "The exporter makes every material: see the text at the top of this file")
        self.assertEqual((light_files, geometry_files), (set(SHADER_NODES), GEOMETRY_NODES), "a file that needs no exception")

    def test_a_geometry_file_has_no_shader_node_and_a_light_file_touches_no_material(self) -> None:
        for name in sorted(GEOMETRY_NODES):
            source = (ADDON / name).read_text(encoding="utf-8")
            groups = [node for node in ast.walk(ast.parse(source))
                      if isinstance(node, ast.Call) and _chain(node.func)[-2:] == ["node_groups", "new"]]
            self.assertTrue(groups, name)
            for call in groups:
                self.assertEqual(ast.literal_eval(call.args[1]), "GeometryNodeTree", name)
        for name in SHADER_NODES:
            source = (ADDON / name).read_text(encoding="utf-8")
            used = {node.attr for node in ast.walk(ast.parse(source)) if isinstance(node, ast.Attribute)}
            self.assertFalse(used & {"materials", "material_slots", "material"}, name)

    def test_the_check_finds_a_builder(self) -> None:
        for source, kind in (
            ("bpy.data.materials.new(name)", "material"),
            ("new = bpy.data.materials.new", "material"),
            ("bpy.ops.material.new()", "material"),
            ("bpy.data.node_groups.new(name, 'ShaderNodeTree')", "shader group"),
            ("material.node_tree.nodes.new('ShaderNodeBsdfPrincipled')", "node"),
            ("nodes.new(kind)", "node"),
        ):
            self.assertEqual([found for _line, found in makes(source)], [kind], source)
        self.assertEqual(makes("copy = material.copy()\nbpy.data.lights.new(name, 'POINT')"), [])


if __name__ == "__main__":
    unittest.main()
