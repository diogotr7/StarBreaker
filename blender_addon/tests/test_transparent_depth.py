"""Cycles' transparent bounce limit of a package scene (WOR-2059).

A ray that passes more transparent surfaces than ``transparent_max_bounces`` ends black.
Hair cards stack deeper than Cycles' default of 8 (a beard: up to ~80 card faces on one
view ray), so the sideburn and the moustache showed hard black strand shapes. The engine
draws cards with a discard and a depth test, so it has no such limit.
"""

from __future__ import annotations

import sys
import types
import unittest
from pathlib import Path

ADDON = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON / "starbreaker_addon" / "runtime"))  # bpy-free module

import transparent_depth  # noqa: E402


class TransparentDepthTests(unittest.TestCase):
    def test_default_scene_gets_cycles_maximum(self):
        cycles = types.SimpleNamespace(transparent_max_bounces=8)  # Cycles' default
        self.assertTrue(transparent_depth.apply(cycles))
        self.assertEqual(cycles.transparent_max_bounces, 1024)

    def test_scene_at_maximum_is_left_alone(self):
        cycles = types.SimpleNamespace(transparent_max_bounces=1024)
        self.assertFalse(transparent_depth.apply(cycles))
        self.assertEqual(cycles.transparent_max_bounces, 1024)

    def test_an_opened_and_an_appended_package_apply_it(self):
        # ``test_package_passes.py`` runs the passes; an append does it also when the pass is finished.
        source = (ADDON / "starbreaker_addon" / "runtime" / "package_passes.py").read_text(encoding="utf-8")
        self.assertIn('"transparent_depth": lambda context, root, package: apply_transparent_depth(context)', source)
        self.assertRegex(source, r"if appended:\n(        .*\n)*?        apply_transparent_depth\(context\)")


if __name__ == "__main__":
    unittest.main()
