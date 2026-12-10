"""The materials step of the shader-compare ship scene (``scripts/shader_compare/build_ship_scene.py``).

WOR-1337: ``--palette <id>`` overrode the palette of every object (the interior too) and
never applied the paint's own exterior material sidecar. ``--paint <id>`` keeps the
authored palettes and then applies the paint the way the add-on's paint switch does.
"""

from __future__ import annotations

import sys
import types
import unittest
from pathlib import Path
from unittest import mock

SCRIPTS = Path(__file__).resolve().parents[1] / "scripts" / "shader_compare"


def _import_build_ship_scene():
    """Import the script with stand-ins for the Blender-only modules it imports."""
    fakes = {name: types.ModuleType(name) for name in ("bpy", "mathutils", "build_hangar_rig")}
    fakes["mathutils"].Matrix = fakes["mathutils"].Vector = object
    fakes["build_hangar_rig"].RIG_COLLECTION = "rig"
    with mock.patch.dict(sys.modules, fakes), mock.patch.object(sys, "path", [str(SCRIPTS), *sys.path]):
        sys.modules.pop("build_ship_scene", None)
        import build_ship_scene
    return build_ship_scene


build_ship_scene = _import_build_ship_scene()


class FakePackageOps:
    def __init__(self) -> None:
        self.calls: list[tuple] = []

    def refresh_materials_for_package_root(self, context, root, palette_id):
        self.calls.append(("refresh", palette_id))
        return 10

    def apply_paint_to_package_root(self, context, root, palette_id):
        self.calls.append(("paint", palette_id))
        return 3


class ParseArgsTests(unittest.TestCase):
    def _parse(self, *args: str) -> dict:
        with mock.patch.object(sys, "argv", ["blender", "--", "rig.blend", "out.blend", *args]):
            return build_ship_scene.parse_args()

    def test_paint_is_read(self) -> None:
        self.assertEqual(self._parse("--paint", "drak_clipper_apis")["paint"], "drak_clipper_apis")
        self.assertIsNone(self._parse()["paint"])

    def test_palette_is_refused(self) -> None:
        # A palette override repaints the interior too; the compare must not offer it.
        with self.assertRaises(SystemExit):
            self._parse("--palette", "drak_clipper_apis")


class BuildMaterialsTests(unittest.TestCase):
    def test_no_paint_builds_the_authored_palettes_only(self) -> None:
        ops = FakePackageOps()
        applied = build_ship_scene.apply_materials(None, object(), ops, {}, None)
        self.assertEqual(ops.calls, [("refresh", None)])
        self.assertEqual(applied, 10)

    def test_paint_keeps_authored_palettes_then_applies_the_paint(self) -> None:
        ops = FakePackageOps()
        applied = build_ship_scene.apply_materials(None, object(), ops, {"p": object()}, "p")
        self.assertEqual(ops.calls, [("refresh", None), ("paint", "p")])
        self.assertEqual(applied, 13)

    def test_a_paint_the_package_does_not_have_is_refused(self) -> None:
        ops = FakePackageOps()
        with self.assertRaises(SystemExit):
            build_ship_scene.apply_materials(None, object(), ops, {"p": object()}, "q")
        self.assertEqual(ops.calls, [])


if __name__ == "__main__":
    unittest.main()
