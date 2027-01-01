"""``render_shots.py`` options of the ``render-shot`` tool (WOR-2073): ``--engine`` and ``--lighting-mode``.

The script runs in Blender; here its imports are stubbed, so only the bpy-free parts run:
the argument check and the lighting mode check on the package roots' area light reports.
"""

from __future__ import annotations

import importlib
import json
import sys
import types
import unittest
from pathlib import Path
from unittest import mock

SCRIPTS = Path(__file__).resolve().parents[1] / "scripts" / "shader_compare"


def _constants() -> types.ModuleType:
    module = types.ModuleType("starbreaker_addon.runtime.constants")
    module.LIGHTING_MODE_GAME_MATCH, module.LIGHTING_MODE_REALISTIC = "GAME_MATCH", "REALISTIC"
    module.PROP_AREA_LIGHT_REPORT = "starbreaker_area_light_report"
    module.PROP_PACKAGE_ROOT = "starbreaker_package_root"
    module.SCENE_LIGHTING_MODE_PROP = "starbreaker_lighting_mode"
    return module


def _render_rule() -> types.ModuleType:
    module = types.ModuleType("starbreaker_addon.runtime.render_rule")
    module.DEFAULT_SAMPLES = 64
    module.check_samples = int
    module.apply_render_rule = module.enable_gpu_devices = mock.MagicMock()
    return module


class RenderShotsArgsTests(unittest.TestCase):
    def setUp(self) -> None:
        stubs = {name: mock.MagicMock() for name in (
            "bpy", "numpy", "game_tonemap", "starbreaker_addon", "starbreaker_addon.runtime",
            "starbreaker_addon.runtime.auto_exposure", "starbreaker_addon.runtime.view_exposure")}
        stubs["starbreaker_addon.runtime.constants"] = _constants()
        stubs["starbreaker_addon.runtime.render_rule"] = _render_rule()
        patch = mock.patch.dict(sys.modules, stubs)
        patch.start()
        self.addCleanup(patch.stop)
        sys.modules.pop("render_shots", None)
        with mock.patch.object(sys, "path", [str(SCRIPTS), *sys.path]):
            self.rs = importlib.import_module("render_shots")
        self.addCleanup(sys.modules.pop, "render_shots", None)

    def parse(self, *args: str) -> dict:
        with mock.patch.object(sys, "argv", ["blender", "--", "out", "--camera", "c.json", *args]):
            return self.rs.parse_args()

    def test_defaults_are_cycles_and_no_mode_switch(self) -> None:
        opts = self.parse()
        self.assertEqual((opts["engine"], opts["lighting-mode"]), ("cycles", None))

    def test_the_shots_are_metered_with_the_numbers_of_their_game_pictures(self) -> None:
        # The kept game pictures are of 4.10, the Auto Exposure button follows 5.0 (WOR-5008).
        scene = mock.MagicMock()
        self.rs.exposure_state(scene, "auto")
        self.rs.settle_exposure_state.assert_called_once_with(scene, self.rs.COMPARE_4_10_PARAMS)

    def test_engine_and_lighting_mode_are_read(self) -> None:
        opts = self.parse("--engine", "workbench", "--lighting-mode", "REALISTIC")
        self.assertEqual((opts["engine"], opts["lighting-mode"]), ("workbench", "REALISTIC"))

    def test_unknown_engine_or_mode_stops(self) -> None:
        for args in (("--engine", "eevee"), ("--lighting-mode", "BRIGHT")):
            with self.subTest(args=args), self.assertRaises(SystemExit):
                self.parse(*args)

    def roots(self, *modes: str) -> None:
        objs = [{"starbreaker_package_root": True,
                 "starbreaker_area_light_report": json.dumps({"lighting_mode": mode})} for mode in modes]
        sys.modules["bpy"].data.objects = objs

    def test_the_mode_check_follows_the_wanted_mode(self) -> None:
        self.roots("REALISTIC")
        self.assertEqual(self.rs.lighting_mode("REALISTIC"), "REALISTIC")
        with self.assertRaises(SystemExit):
            self.rs.lighting_mode()  # the default stays Game match: a compare scene in Realistic stops

    def test_a_root_left_in_the_other_mode_stops(self) -> None:
        self.roots("REALISTIC", "GAME_MATCH")
        with self.assertRaises(SystemExit):
            self.rs.lighting_mode("REALISTIC")

    def lighting_stub(self, apply) -> types.ModuleType:
        module = types.ModuleType("starbreaker_addon.runtime.lighting_mode")
        module.apply_lighting_mode = apply
        sys.modules["starbreaker_addon.runtime.lighting_mode"] = module
        self.addCleanup(sys.modules.pop, "starbreaker_addon.runtime.lighting_mode", None)
        return module

    def scene(self) -> types.SimpleNamespace:
        # A plain attribute: the stub has no update callback, as when Blender swallows its error.
        scene = types.SimpleNamespace()
        sys.modules["bpy"].context.scene = scene
        return scene

    def test_a_failed_mode_switch_stops_the_run(self) -> None:
        """WOR-2073 review: Blender swallows an error in a property's update callback, so the switch
        must run the passes itself and let their error through."""
        self.scene()
        self.lighting_stub(mock.MagicMock(side_effect=RuntimeError("Cannot tell which export")))
        with self.assertRaises(RuntimeError):
            self.rs.switch_lighting_mode("GAME_MATCH")

    def test_the_mode_switch_sets_the_mode_then_runs_the_passes_once(self) -> None:
        scene = self.scene()
        seen = []
        self.lighting_stub(lambda context: seen.append(getattr(context.scene, "starbreaker_lighting_mode")))
        self.rs.switch_lighting_mode("REALISTIC")
        self.assertEqual(seen, ["REALISTIC"])
        self.assertIs(sys.modules["bpy"].context.scene, scene)


if __name__ == "__main__":
    unittest.main()
