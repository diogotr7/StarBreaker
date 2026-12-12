"""The app's link file fills the empty program preferences (WOR-1674), without Blender."""

from __future__ import annotations

import json
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON_ROOT))

from starbreaker_addon.character import app_link  # noqa: E402


class AppLinkTests(unittest.TestCase):
    def setUp(self) -> None:
        self._dir = tempfile.TemporaryDirectory()
        self.addon = Path(self._dir.name)
        self.program = self.addon / "starbreaker-fake"
        self.program.write_text("synthetic")
        self.p4k = self.addon / "Data-fake.p4k"
        self.p4k.write_text("synthetic")

    def tearDown(self) -> None:
        self._dir.cleanup()

    def _write(self, data) -> None:
        (self.addon / app_link.LINK_FILE).write_text(json.dumps(data), encoding="utf-8")

    def test_empty_preferences_take_the_links_paths(self) -> None:
        self._write({"starbreaker_program": str(self.program), "data_p4k": str(self.p4k)})
        prefs = SimpleNamespace(starbreaker_program="", data_p4k="")
        filled = app_link.fill_preferences(prefs, str(self.addon))
        self.assertEqual(sorted(filled), ["data_p4k", "starbreaker_program"])
        self.assertEqual(prefs.starbreaker_program, str(self.program))
        self.assertEqual(prefs.data_p4k, str(self.p4k))

    def test_a_users_path_is_kept(self) -> None:
        self._write({"starbreaker_program": str(self.program)})
        prefs = SimpleNamespace(starbreaker_program="/own/starbreaker", data_p4k="")
        self.assertEqual(app_link.fill_preferences(prefs, str(self.addon)), [])
        self.assertEqual(prefs.starbreaker_program, "/own/starbreaker")

    def test_a_missing_file_or_bad_link_fills_nothing(self) -> None:
        prefs = SimpleNamespace(starbreaker_program="", data_p4k="")
        self.assertEqual(app_link.fill_preferences(prefs, str(self.addon)), [], "no link file")
        self._write({"starbreaker_program": str(self.addon / "gone")})
        self.assertEqual(app_link.fill_preferences(prefs, str(self.addon)), [], "the program is not there")
        self._write(["not", "an", "object"])
        self.assertEqual(app_link.read_link(str(self.addon)), {})
        (self.addon / app_link.LINK_FILE).write_text("{broken", encoding="utf-8")
        self.assertEqual(app_link.read_link(str(self.addon)), {})
        self.assertEqual(app_link.fill_preferences(None, str(self.addon)), [])


if __name__ == "__main__":
    unittest.main()
