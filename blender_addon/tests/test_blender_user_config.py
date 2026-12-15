"""`blender_user_config`: a test Blender gets its own user config folder (WOR-2049)."""

from __future__ import annotations

import os
import sys
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).parent))
import blender_user_config  # noqa: E402


class BlenderUserConfigTests(unittest.TestCase):
    def test_env_replaces_the_callers_config_folder(self) -> None:
        with mock.patch.dict(os.environ, {"BLENDER_USER_CONFIG": "real"}):
            env = blender_user_config.env(Path("own"))
        self.assertEqual(env["BLENDER_USER_CONFIG"], "own")

    def test_a_probe_with_no_config_folder_stops(self) -> None:
        with mock.patch.dict(os.environ, {}, clear=True):
            with self.assertRaises(SystemExit):
                blender_user_config.require_own()
        with mock.patch.dict(os.environ, {"BLENDER_USER_CONFIG": "own"}):
            blender_user_config.require_own()


if __name__ == "__main__":
    unittest.main()
