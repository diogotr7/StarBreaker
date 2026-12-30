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


def _items(node: ast.AST | None) -> list[ast.AST]:
    """The parts of ``a, b``, or the node itself."""
    return list(node.elts) if isinstance(node, (ast.Tuple, ast.List, ast.Set)) else [node] if node else []


def _makes_geometry(call: ast.Call) -> bool:
    """True for ``new(name, "GeometryNodeTree")`` with the type as plain text."""
    kinds = [*call.args[1:2], *(word.value for word in call.keywords if word.arg == "type")]
    return [getattr(kind, "value", None) for kind in kinds] == ["GeometryNodeTree"]


def makes(source: str) -> list[tuple[int, str]]:
    """The line and the kind of each place that makes a material, a shader group or a node.

    Another name does not hide the code: a text with a shader node type counts, unless the code only compares with it,
    and so does a variable for ``materials`` or ``node_groups``. A new node group counts unless its type is the plain
    text ``GeometryNodeTree``."""
    kinds = {"materials": "material", "material": "material", "nodes": "node", "node_groups": "shader group"}
    found = set()
    tree = ast.parse(source)
    allowed = {id(node.value) for node in ast.walk(tree) if isinstance(node, ast.Expr)}  # the doc texts
    for node in ast.walk(tree):
        if isinstance(node, ast.Compare):
            allowed |= {id(item) for side in (node.left, *node.comparators) for item in _items(side)}
        elif isinstance(node, ast.Call) and _chain(node.func)[-2:] == ["node_groups", "new"] and _makes_geometry(node):
            allowed.add(id(node.func))
    for node in ast.walk(tree):
        if isinstance(node, ast.Attribute) and node.attr == "new" and id(node) not in allowed:
            owner = (_chain(node.value) or [""])[-1]
            if owner in kinds:  # `material`: the operator
                found.add((node.lineno, kinds[owner]))
        elif isinstance(node, (ast.Assign, ast.AnnAssign, ast.NamedExpr)):
            for value in _items(node.value):
                if isinstance(value, ast.Attribute) and value.attr in ("materials", "node_groups"):
                    found.add((value.lineno, kinds[value.attr]))
        elif isinstance(node, ast.Constant) and isinstance(node.value, str) and id(node) not in allowed:
            if node.value.startswith("ShaderNode"):
                found.add((node.lineno, "shader group" if node.value == "ShaderNodeTree" else "node"))
    return sorted(found)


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
            ("ns = m.node_tree.nodes\nns.new('ShaderNodeBsdfPrincipled')", "node"),
            ("add = tree.nodes\nadd.new(type='ShaderNodeEmission')", "node"),
            ("mats = bpy.data.materials\nmats.new('x')", "material"),
            ("bpy.data.node_groups.new(n, kind)", "shader group"),
            ("bpy.data.node_groups.new(name=n, type=kind)", "shader group"),
            ("make = bpy.data.node_groups.new", "shader group"),
            ("groups = bpy.data.node_groups\ngroups.new(n, kind)", "shader group"),
        ):
            with self.subTest(source):
                self.assertEqual([found for _line, found in makes(source)], [kind])
        for source in (
            "copy = material.copy()\nbpy.data.lights.new(name, 'POINT')",
            "bpy.data.node_groups.new(name, 'GeometryNodeTree')",
            "bpy.data.node_groups.new(name=name, type='GeometryNodeTree')",
            "node.bl_idname == 'ShaderNodeGroup'",
            "node.bl_idname in ('ShaderNodeGroup', 'ShaderNodeTexImage')",
        ):
            with self.subTest(source):
                self.assertEqual(makes(source), [])


if __name__ == "__main__":
    unittest.main()
