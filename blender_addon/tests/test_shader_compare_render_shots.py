"""Render settings of the shader-compare shot renderer (``scripts/shader_compare/render_shots.py``).

WOR-1959: the scene kept Cycles' adaptive sampling (threshold 0.01). A pixel whose light
comes from a lamp the light tree picks rarely (the Hyun cockpit ceiling: one 3.9 W lamp
among 263) reads as converged before that lamp is sampled and stops: the ceiling was 0.4x
of its value and stayed speckled at 4096 spp. ``--samples N`` must be N samples per pixel.
"""

from __future__ import annotations

import sys
import types
import unittest
from pathlib import Path
from unittest import mock

SCRIPTS = Path(__file__).resolve().parents[1] / "scripts" / "shader_compare"


def _import_render_shots():
    """Import the script with stand-ins for the Blender-only modules it imports."""
    runtime = "starbreaker_addon.runtime"
    names = ("bpy", "camera_spec", "game_tonemap", "starbreaker_addon", runtime,
             f"{runtime}.auto_exposure", f"{runtime}.view_exposure", f"{runtime}.constants")
    fakes = {name: types.ModuleType(name) for name in names}
    fakes["camera_spec"].ShotCamera = object
    fakes["camera_spec"].load_camera = None
    fakes["game_tonemap"].display_map = None
    fakes[f"{runtime}.auto_exposure"].MIDDLE_GREY = fakes[f"{runtime}.auto_exposure"].auto_exposure = None
    fakes[f"{runtime}.view_exposure"].set_exposure_state = None
    fakes[f"{runtime}.view_exposure"].settle_exposure_state = None
    for name in ("LIGHTING_MODE_GAME_MATCH", "PROP_AREA_LIGHT_REPORT", "PROP_PACKAGE_ROOT"):
        setattr(fakes[f"{runtime}.constants"], name, name)
    with mock.patch.dict(sys.modules, fakes), mock.patch.object(sys, "path", [str(SCRIPTS), *sys.path]):
        sys.modules.pop("render_shots", None)
        import render_shots
    return render_shots


render_shots = _import_render_shots()


def _scene():
    ns = types.SimpleNamespace
    return ns(render=ns(engine="", use_persistent_data=False),
              cycles=ns(device="", samples=0, use_denoising=True, use_adaptive_sampling=True),
              view_settings=ns(view_transform="", look="", exposure=1.0))


class SetupTests(unittest.TestCase):
    def test_samples_are_a_count_not_a_ceiling(self) -> None:
        scene = _scene()
        render_shots.setup(scene, {"device": "cpu", "samples": "4096", "denoise": False})
        self.assertEqual(scene.cycles.samples, 4096)
        self.assertFalse(scene.cycles.use_adaptive_sampling)


if __name__ == "__main__":
    unittest.main()
