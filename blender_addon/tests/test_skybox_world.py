"""Manifest and headless Cycles checks for packaged skyboxes."""

import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from starbreaker_addon.manifest import SceneManifest

BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")
PROBE = Path(__file__).with_name("skybox_world_blender_probe.py")
WORLD = {
    "kind": "skybox",
    "projection": "equirectangular",
    "environment": "Data/fixture.world.exr",
    "strength": 0.25,
}


class SkyboxManifestTests(unittest.TestCase):
    def test_world_is_optional_and_unknown_projections_are_ignored(self):
        self.assertIsNone(SceneManifest.from_value({}).world)
        self.assertIsNone(SceneManifest.from_value({"world": dict(WORLD, projection="other")}).world)
        self.assertIsNone(SceneManifest.from_value({"world": dict(WORLD, kind="other")}).world)

    def test_skybox_uses_export_root_asset_and_explicit_strength(self):
        world = SceneManifest.from_value({"world": WORLD}).world
        self.assertEqual(world.environment, "Data/fixture.world.exr")
        self.assertEqual(world.strength, 0.25)
        with self.assertRaisesRegex(ValueError, "finite"):
            SceneManifest.from_value({"world": dict(WORLD, strength=float("inf"))})


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class SkyboxBlenderTests(unittest.TestCase):
    def test_axis_radiance_and_a_second_set(self):
        with tempfile.TemporaryDirectory() as directory:
            result = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "-t", "2", "--python-exit-code", "1",
                 "--python", str(PROBE), "--", directory],
                capture_output=True, text=True, timeout=90,
            )
        self.assertEqual(result.returncode, 0, result.stdout[-4000:] + result.stderr[-4000:])
        self.assertIn("Skybox axes and second set verified", result.stdout)
