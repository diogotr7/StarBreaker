"""Cycles' transparent bounce limit of a package scene (WOR-2059).

A ray that passes more transparent surfaces than ``transparent_max_bounces`` ends black.
Hair cards stack deeper than Cycles' default of 8 (a beard: up to ~80 card faces on one
view ray), so the sideburn and the moustache showed hard black strand shapes. The engine
draws cards with a discard and a depth test, so it has no such limit.
"""

from __future__ import annotations

import re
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

    def test_import_and_refresh_apply_it(self):
        # Both ways a package reaches a scene (import, and the material refresh that a
        # character import and a file load run) set the limit.
        source = (ADDON / "starbreaker_addon" / "runtime" / "package_ops.py").read_text(encoding="utf-8")
        # The refresh runs it as a closing pass (``test_package_handoff.py`` runs the pass table).
        for name, start in (("import_package", r"def import_package\("), ("refresh", "_PACKAGE_PASS_CALLS: ")):
            body = re.search(rf"^{start}.*?(?=^def )", source, re.S | re.M).group(0)
            self.assertIn("apply_transparent_depth(context", body, name)


if __name__ == "__main__":
    unittest.main()
