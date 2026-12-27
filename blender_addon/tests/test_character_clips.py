"""The game's poses and animations (WOR-2076), without Blender: `character/clips.py` and `clips_arguments`.

The catalogue and clip assets are synthetic (invented ids, names and values).
"""

from __future__ import annotations

import json
import math
import os
import sys
import tempfile
import time
import unittest
from pathlib import Path

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON_ROOT))

from starbreaker_addon.character import cli_command, clips  # noqa: E402
from starbreaker_addon.character.cli_result import USAGE_EXIT_CODE  # noqa: E402

CATALOGUE = {
    "version": 1,
    "gender": "male",
    "skeleton": "objects/test/skeleton.chr",
    "chrparams": "objects/test/skeleton.chrparams",
    "clips": [
        {"id": "animations/test/group_a/clip_one.caf", "name": "clip_one", "group": "group_a",
         "source": "animations/test/group_a.dba", "fps": 30, "frames": 61, "additive": False},
        {"id": "animations/test/group_a/clip_add.caf", "name": "clip_add", "group": "group_a",
         "source": "animations/test/group_a.dba", "fps": 30, "frames": 10, "additive": True},
        {"id": "animations/test/loose/clip_two.caf", "name": "clip_two", "group": "loose", "fps": 24, "frames": 1},
    ],
}


def _quat_about_z(angle: float) -> tuple:
    return (math.cos(angle / 2), 0.0, 0.0, math.sin(angle / 2))


def _matrix(quat: tuple, t: tuple) -> list[list[float]]:
    w, x, y, z = quat
    r = [
        [1 - 2 * (y * y + z * z), 2 * (x * y - w * z), 2 * (x * z + w * y)],
        [2 * (x * y + w * z), 1 - 2 * (x * x + z * z), 2 * (y * z - w * x)],
        [2 * (x * z - w * y), 2 * (y * z + w * x), 1 - 2 * (x * x + y * y)],
    ]
    return [r[0] + [t[0]], r[1] + [t[1]], r[2] + [t[2]], [0.0, 0.0, 0.0, 1.0]]


class CatalogueTests(unittest.TestCase):
    def test_parse_lists_playable_clips_without_additive(self) -> None:
        catalogue = clips.Catalogue.parse(json.dumps(CATALOGUE))
        self.assertEqual(catalogue.gender, "male")
        self.assertEqual([c.name for c in catalogue.playable()], ["clip_one", "clip_two"])
        clip = catalogue.clip("animations/test/group_a/clip_one.caf")
        self.assertEqual((clip.fps, clip.frames, clip.label), (30.0, 61, "group_a / clip_one"))
        self.assertTrue(catalogue.clip("animations/test/group_a/clip_add.caf").additive)
        self.assertFalse(catalogue.clip("animations/test/loose/clip_two.caf").additive)  # omitted: false

    def test_wrong_version_is_refused(self) -> None:
        with self.assertRaises(clips.ClipError):
            clips.Catalogue.parse(json.dumps(dict(CATALOGUE, version=3)))

    def test_catalogue_and_asset_path_accept_an_aim_clip_beside_a_caf(self) -> None:
        caf = CATALOGUE["clips"][0]
        aim_id = caf["id"].removesuffix(".caf") + ".aim"
        data = dict(CATALOGUE, version=2, clips=[caf, dict(caf, id=aim_id)])
        catalogue = clips.Catalogue.parse(json.dumps(data))
        self.assertIsNotNone(catalogue.clip(caf["id"]))
        self.assertIsNotNone(catalogue.clip(aim_id))
        self.assertEqual(clips.asset_relative(aim_id), f"Data/{aim_id}.clip.json")
        self.assertNotEqual(clips.asset_relative(aim_id), clips.asset_relative(caf["id"]))

    def test_load_catalogue_reads_again_when_the_file_changes(self) -> None:
        with tempfile.TemporaryDirectory() as root:
            with self.assertRaises(clips.ClipError):
                clips.load_catalogue(root, "male")
            path = clips.catalogue_path(root, "male")
            self.assertEqual(path.name, "character_clips_male.json")
            path.write_text(json.dumps(CATALOGUE), encoding="utf-8")
            first = clips.load_catalogue(root, "male")
            self.assertIs(clips.load_catalogue(root, "male"), first)
            changed = dict(CATALOGUE, clips=CATALOGUE["clips"][:1])
            path.write_text(json.dumps(changed), encoding="utf-8")
            later = time.time() + 5
            os.utime(path, (later, later))
            self.assertEqual(len(clips.load_catalogue(root, "male").clips), 1)

    def test_asset_path_keeps_the_case_of_the_id(self) -> None:
        self.assertEqual(clips.asset_relative("animations/Test/Clip_One.caf"), "Data/animations/Test/Clip_One.clip.json")
        self.assertEqual(clips.asset_path("/r", "animations/a/b.caf"), Path("/r/Data/animations/a/b.clip.json"))

    def test_gender_of_build_record(self) -> None:
        self.assertEqual(clips.gender_of({"gender": "Female", "source": {"kind": "chf"}}), "female")
        self.assertEqual(clips.gender_of({"gender": "Male"}), "male")
        self.assertEqual(clips.gender_of({}), "")
        self.assertEqual(clips.gender_of(None), "")


class AssetAndSamplingTests(unittest.TestCase):
    ASSET = {
        "version": 1, "id": "animations/test/group_a/clip_one.caf", "name": "clip_one",
        "fps": 30, "frames": 3, "duration": 2 / 30, "additive": False,
        "bones": [
            {"bone": "BoneA",
             "rotation": {"times": [0.0, 1 / 30, 2 / 30],
                          "values": [[1, 0, 0, 0], list(_quat_about_z(math.pi / 2)), [-1, 0, 0, 0]]},
             "translation": {"times": [0.0, 2 / 30], "values": [[0, 0, 0], [2, 4, -6]]}},
            {"bone": "BoneB", "translation": {"times": [0.0], "values": [[1, 2, 3]]}},
        ],
    }

    def test_parse_asset(self) -> None:
        asset = clips.parse_asset(json.dumps(self.ASSET))
        self.assertEqual((asset.name, asset.frames, asset.fps), ("clip_one", 3, 30.0))
        self.assertIsNone(asset.bones[1].rotation)
        bad = json.loads(json.dumps(self.ASSET))
        bad["bones"][0]["rotation"]["values"].pop()
        with self.assertRaises(clips.ClipError):
            clips.parse_asset(json.dumps(bad))

    def test_translation_is_linear_and_clamped(self) -> None:
        track = clips.parse_asset(json.dumps(self.ASSET)).bones[0].translation
        self.assertEqual(clips.sample_translation(track, 1 / 30), (1.0, 2.0, -3.0))
        self.assertEqual(clips.sample_translation(track, -1.0), (0.0, 0.0, 0.0))
        self.assertEqual(clips.sample_translation(track, 9.0), (2.0, 4.0, -6.0))

    def test_rotation_is_slerp_on_the_short_way(self) -> None:
        track = clips.parse_asset(json.dumps(self.ASSET)).bones[0].rotation
        mid = clips.sample_rotation(track, 0.5 / 30)
        for got, want in zip(mid, _quat_about_z(math.pi / 4)):
            self.assertAlmostEqual(got, want)
        # Key 3 is -identity: the short way from 90 degrees back to identity passes 45 degrees.
        late = clips.sample_rotation(track, 1.5 / 30)
        late = late if late[0] >= 0 else tuple(-c for c in late)
        for got, want in zip(late, _quat_about_z(math.pi / 4)):
            self.assertAlmostEqual(got, want)

    def test_continuous_flips_to_the_side_before(self) -> None:
        out = clips.continuous([(1.0, 0.0, 0.0, 0.0), (-1.0, 0.0, 0.0, 0.0), (0.0, 0.0, 0.0, 1.0)])
        self.assertEqual(out[1], (1.0, -0.0, -0.0, -0.0))
        self.assertEqual(out[2], (0.0, 0.0, 0.0, 1.0))


class PoseSpaceTests(unittest.TestCase):
    def test_rest_equal_to_animated_is_identity(self) -> None:
        # Rest local of a child: 90 degrees about Z with a translation, under a turned and moved parent.
        rest_q, rest_t = _quat_about_z(math.pi / 2), (0.0, 0.5, 0.2)
        parent = _matrix(_quat_about_z(0.3), (1.0, 2.0, 3.0))
        child = clips._mat_mul(parent, _matrix(rest_q, rest_t))
        rest = clips.rest_local(child, parent)
        for got, want in zip(rest.rotation, rest_q):
            self.assertAlmostEqual(got, want)
        for got, want in zip(rest.translation, rest_t):
            self.assertAlmostEqual(got, want)
        rot = clips.pose_rotation(rest, rest_q)
        loc = clips.pose_location(rest, rest_t)
        for got, want in zip(rot, (1.0, 0.0, 0.0, 0.0)):
            self.assertAlmostEqual(got, want)
        for got in loc:
            self.assertAlmostEqual(got, 0.0)

    def test_hand_checked_offset(self) -> None:
        # Root bone, rest 90 degrees about Z at (1, 0, 0). Animated local at (1, 1, 0), 180 degrees about Z:
        # pose_loc = R^-1 (0, 1, 0) = (1, 0, 0) (a -90 degree turn of +Y); pose_rot = 90 degrees about Z.
        rest = clips.rest_local(_matrix(_quat_about_z(math.pi / 2), (1.0, 0.0, 0.0)), None)
        loc = clips.pose_location(rest, (1.0, 1.0, 0.0))
        for got, want in zip(loc, (1.0, 0.0, 0.0)):
            self.assertAlmostEqual(got, want)
        rot = clips.pose_rotation(rest, _quat_about_z(math.pi))
        for got, want in zip(rot, _quat_about_z(math.pi / 2)):
            self.assertAlmostEqual(got, want)


class ResultTests(unittest.TestCase):
    def test_ok_result(self) -> None:
        data = {"schema": clips.RESULT_SCHEMA, "version": clips.RESULT_VERSION, "ok": True, "errors": [],
                "files": {"written": ["character_clips_male.json"], "kept": []},
                "catalogue": "character_clips_male.json", "clips": {}}
        result = clips.parse_clips_result(json.dumps(data), 0)
        self.assertTrue(result.ok)
        self.assertEqual(result.data["catalogue"], "character_clips_male.json")

    def test_error_result_and_no_result(self) -> None:
        data = {"schema": clips.RESULT_SCHEMA, "version": clips.RESULT_VERSION, "ok": False,
                "errors": [{"code": "invalid_input", "message": "unknown clip id x"}]}
        result = clips.parse_clips_result(json.dumps(data), 1)
        self.assertFalse(result.ok)
        self.assertIn("unknown clip id x", result.message)
        self.assertFalse(clips.parse_clips_result("", 101).ok)
        self.assertIn("older", clips.parse_clips_result("", USAGE_EXIT_CODE).message)


class ClipsArgumentsTests(unittest.TestCase):
    def test_catalogue_only(self) -> None:
        args = cli_command.clips_arguments("sb", "/out", "female", data_p4k="/g/Data.p4k")
        self.assertEqual(args, ["sb", "character", "clips", "--root=/out", "--gender=female", "--p4k=/g/Data.p4k", "--json"])

    def test_with_clips(self) -> None:
        args = cli_command.clips_arguments("sb", "/out", "male", clips=["animations/a.caf", "animations/b.caf"])
        self.assertEqual(args, ["sb", "character", "clips", "--root=/out", "--gender=male",
                                "--clip=animations/a.caf", "--clip=animations/b.caf", "--json"])

    def test_refused(self) -> None:
        with self.assertRaises(cli_command.InvalidRequest):
            cli_command.clips_arguments("sb", "", "male")
        with self.assertRaises(cli_command.InvalidRequest):
            cli_command.clips_arguments("sb", "/out", "")


if __name__ == "__main__":
    unittest.main()
