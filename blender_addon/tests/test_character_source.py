"""`character/source.py`: the package name of a request and the panel's source line."""

from __future__ import annotations

import os
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "starbreaker_addon" / "character"))

import source  # noqa: E402
from unittest import mock  # noqa: E402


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


class RequestTests(unittest.TestCase):
    """The request that makes a package again, from its folder and its build record (WOR-4574)."""

    def test_the_folder_name_gives_the_package_name(self) -> None:
        for folder, name in (("default female_LOD0_TEX0", "default_female"), ("My Pilot 2_LOD0_TEX12", "My_Pilot_2"),
                             ("LOD0_TEX0 fan_LOD0_TEX0", "LOD0_TEX0_fan")):
            self.assertEqual(source.request_name(folder), name)

    def test_the_options_of_a_build_record(self) -> None:
        default = {"source": {"kind": "default", "file": "x.chf"}, "gender": "Female", "texture_mip": 1}
        self.assertEqual(source.build_options(default),
                         {"chf": "", "gender": "female", "texture_mip": 1, "choices": "", "styles": []})
        own = {"source": {"kind": "chf", "file": "/x/Me.chf"}, "gender": "Male", "choices": {"set": "selected", "styles": ["hair_01"]}}
        self.assertEqual(source.build_options(own),
                         {"chf": "/x/Me.chf", "gender": "", "texture_mip": 0, "choices": "selected", "styles": ["hair_01"]})

    def test_a_character_file_must_be_a_regular_file_on_this_computer(self) -> None:
        with tempfile.NamedTemporaryFile(suffix=".chf") as file:
            self.assertTrue(source.is_local_file(file.name))
            # A relative path to a file that exists. Not `file`: on Windows it can be on another drive.
            self.assertFalse(source.is_local_file(os.path.relpath(__file__)))
            self.assertFalse(source.is_local_file(os.path.dirname(file.name)))
            self.assertFalse(source.is_local_file("/" + file.name))
        for path in ("", "/", "/dev/zero", file.name, "/x\0.chf"):
            self.assertFalse(source.is_local_file(path), path)
        with mock.patch("os.path.isfile", side_effect=AssertionError("not looked up")):
            for path in (r"\\nas\x.chf", "//nas/x.chf", r"/\nas\x.chf", r"\/nas/x.chf", r"\\?\UNC\nas\x.chf"):
                self.assertFalse(source.is_local_file(path), path)


if __name__ == "__main__":
    unittest.main()
