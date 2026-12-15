"""The remembered export folder file (`character/last_folder.py`, WOR-2044), without Blender."""

from __future__ import annotations

import sys
import tempfile
import unittest
from pathlib import Path

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON_ROOT))

from starbreaker_addon.character import last_folder  # noqa: E402


class LastFolderTests(unittest.TestCase):
    def test_write_then_read(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            config = str(Path(tmp) / "starbreaker")  # not made yet: write makes it
            last_folder.write(config, str(Path(tmp) / "a"))
            last_folder.write(config, tmp)
            self.assertEqual(last_folder.read(config), tmp)

    def test_a_folder_that_is_gone_reads_empty(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            last_folder.write(tmp, str(Path(tmp) / "deleted"))
            self.assertEqual(last_folder.read(tmp), "")

    def test_missing_or_bad_file_reads_empty(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            self.assertEqual(last_folder.read(tmp), "")
            for text in ("not json", "[1]", '{"export_root": 3}'):
                (Path(tmp) / last_folder.FILE).write_text(text)
                self.assertEqual(last_folder.read(tmp), "", text)


if __name__ == "__main__":
    unittest.main()
