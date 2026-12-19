"""`character/source.py`: the package name of a request and the panel's source line."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "starbreaker_addon" / "character"))

import source  # noqa: E402


class PackageNameTests(unittest.TestCase):
    def test_default_file_of_a_gender(self) -> None:
        self.assertEqual(source.package_name(gender="female"), "default_female")

    def test_chf_stem_keeps_only_allowed_characters(self) -> None:
        self.assertEqual(source.package_name(chf="/home/u/Me.chf"), "Me")
        self.assertEqual(source.package_name(chf=r"C:\Users\u\My Pilot (2).chf"), "My_Pilot_2")
        self.assertEqual(source.package_name(chf="/x/Émile-1.chf"), "mile-1")

    def test_chf_stem_with_no_allowed_character(self) -> None:
        self.assertEqual(source.package_name(chf="/x/Ωμέγα.chf"), "character")


class SourceLineTests(unittest.TestCase):
    def test_user_file(self) -> None:
        build = {"gender": "Female", "source": {"kind": "chf", "file": r"C:\chars\Me.chf"}}
        self.assertEqual(source.source_line(build), "Source: Me.chf (female)")

    def test_game_default(self) -> None:
        build = {"gender": "Male", "source": {"kind": "default", "file": r"Data\Libs\x.chf"}}
        self.assertEqual(source.source_line(build), "Source: game default (male)")

    def test_no_record(self) -> None:
        self.assertEqual(source.source_line(None), "")
        self.assertEqual(source.source_line({"source": {}}), "")


if __name__ == "__main__":
    unittest.main()
