"""The clip browser's folder tree (WOR-2275), without Blender: `character/clip_tree.py`.

The clips are synthetic (invented ids and names); their folders have the shapes of the game's
catalogue: one folder all clips share, a chain of folders with one subfolder each, folders with
clips and subfolders, and mixed-case ids.
"""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON_ROOT))

from starbreaker_addon.character import clip_tree  # noqa: E402
from starbreaker_addon.character.clips import Clip  # noqa: E402


def clip(path: str, frames: int = 30) -> Clip:
    name = path.rpartition("/")[2].rpartition(".")[0]
    return Clip(id=path, name=name, group="", fps=30.0, frames=frames)


CLIPS = [
    clip("anims/chars/human/body_v1/emotes/emote_wave_long_name_one.caf"),
    clip("anims/chars/human/body_v1/emotes/emote_bow.caf"),
    clip("anims/chars/human/body_v1/emotes/sit/emote_sit_relax.caf"),
    clip("anims/chars/human/body_v1/poses/pose_stand_a.caf", frames=1),
    clip("Anims/NPC/body/bartender/idle_wipe.caf"),
    clip("anims/npc/body/vendor/idle_wave.caf"),
]


class ClipTreeTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tree = clip_tree.ClipTree(CLIPS)

    def test_root_is_the_shared_folder_and_counts_every_clip(self) -> None:
        self.assertEqual(self.tree.root, "anims")
        self.assertEqual(self.tree.start(), "anims")
        self.assertEqual(self.tree.count("anims"), len(CLIPS))

    def test_a_chain_of_single_subfolders_is_one_row(self) -> None:
        rows = self.tree.rows("anims")
        self.assertEqual([(r.kind, r.label, r.count) for r in rows],
                         [(clip_tree.FOLDER, "chars/human/body_v1", 4), (clip_tree.FOLDER, "npc/body", 2)])

    def test_folders_come_before_clips_and_both_are_sorted(self) -> None:
        rows = self.tree.rows("anims/chars/human/body_v1/emotes")
        self.assertEqual([(r.kind, r.label) for r in rows], [
            (clip_tree.FOLDER, "sit"),
            (clip_tree.CLIP, "emote_bow"),
            (clip_tree.CLIP, "emote_wave_long_name_one"),
        ])
        self.assertEqual(rows[1].key, "anims/chars/human/body_v1/emotes/emote_bow.caf")
        self.assertEqual(rows[1].count, 30)

    def test_trim_leaves_out_the_name_start_every_clip_row_shares(self) -> None:
        tree = clip_tree.ClipTree([
            clip("a/pilot/pu_pilot01_m_ca_engage_one_face.caf"),
            clip("a/pilot/pu_pilot01_m_ca_greet.caf"),
            clip("a/pilot/pu_pilot01_m_chat.caf"),
            clip("a/pilot/sub/other.caf"),
        ])
        start, rows = clip_tree.trim(tree.rows("a/pilot"))
        self.assertEqual(start, "pu_pilot01_m_")
        self.assertEqual([r.label for r in rows], ["sub", "ca_engage_one_face", "ca_greet", "chat"])
        self.assertEqual(rows[1].key, "a/pilot/pu_pilot01_m_ca_engage_one_face.caf")
        # A search's rows too.
        self.assertEqual(clip_tree.trim(tree.search("a", "ca"))[0], "pu_pilot01_m_ca_")

    def test_trim_cuts_at_an_underscore_and_leaves_every_clip_a_name(self) -> None:
        def start(*names: str) -> str:
            return clip_tree.trim([clip_tree.Row(clip_tree.CLIP, n, n, 1) for n in names])[0]
        self.assertEqual(start("idle_wipe", "idle_wave"), "idle_")
        self.assertEqual(start("sit", "sit_down"), "")
        self.assertEqual(start("emote_bow"), "")
        self.assertEqual(start(), "")

    def test_folder_case_is_one_folder(self) -> None:
        rows = self.tree.rows("anims/npc/body")
        self.assertEqual([r.label for r in rows], ["bartender", "vendor"])

    def test_every_clip_is_in_exactly_one_folder(self) -> None:
        seen = []
        todo = [self.tree.start()]
        while todo:
            for row in self.tree.rows(todo.pop()):
                (todo if row.kind == clip_tree.FOLDER else seen).append(row.key)
        self.assertEqual(sorted(seen), sorted(c.id for c in CLIPS))

    def test_search_finds_clips_below_the_folder_by_every_word(self) -> None:
        self.assertEqual([r.label for r in self.tree.search("anims", "WAVE")], ["emote_wave_long_name_one", "idle_wave"])
        self.assertEqual([r.label for r in self.tree.search("anims", "npc wave")], ["idle_wave"])
        self.assertEqual([r.label for r in self.tree.search("anims/chars/human/body_v1", "wave")],
                         ["emote_wave_long_name_one"])
        self.assertEqual([r.label for r in self.tree.search("anims", "emotes sit")], ["emote_sit_relax"])
        self.assertEqual(self.tree.search("anims", "nothing"), [])

    def test_search_does_not_match_the_shown_folders_own_path(self) -> None:
        # Every clip below `.../emotes` has "emotes" in its full path; the search word must be below it.
        self.assertEqual([r.label for r in self.tree.search("anims/chars/human/body_v1/emotes", "emotes")], [])

    def test_trail_follows_the_shown_rows(self) -> None:
        self.assertEqual(self.tree.trail("anims/chars/human/body_v1/emotes/sit"), [
            ("anims", "anims"),
            ("anims/chars/human/body_v1", "chars/human/body_v1"),
            ("anims/chars/human/body_v1/emotes", "emotes"),
            ("anims/chars/human/body_v1/emotes/sit", "sit"),
        ])
        self.assertEqual(self.tree.up("anims/chars/human/body_v1/emotes"), "anims/chars/human/body_v1")
        self.assertEqual(self.tree.up("anims"), "anims")

    def test_kind_tells_a_one_frame_pose_from_an_animation(self) -> None:
        self.assertEqual(clip_tree.kind_of(CLIPS[3]), clip_tree.POSE)
        self.assertEqual(clip_tree.kind_of(CLIPS[0]), clip_tree.ANIMATION)

    def test_a_single_folder_catalogue_starts_in_it(self) -> None:
        tree = clip_tree.ClipTree([clip("a/b/one.caf"), clip("a/b/two.caf")])
        self.assertEqual(tree.start(), "a/b")
        self.assertEqual([r.label for r in tree.rows(tree.start())], ["one", "two"])
        self.assertEqual(clip_tree.ClipTree([]).rows(""), [])


class WrapTests(unittest.TestCase):
    def test_wrap_cuts_after_underscores_and_keeps_every_character(self) -> None:
        name = "pu_gsecrpilot01_m_ca_engage_arriving_face"
        lines = clip_tree.wrap(name, lambda text: len(text) <= 16)
        self.assertEqual("".join(lines), name)
        self.assertTrue(all(len(line) <= 16 for line in lines))
        self.assertEqual(lines[0], "pu_gsecrpilot01_")

    def test_a_part_longer_than_a_line_gets_its_own_line(self) -> None:
        self.assertEqual(clip_tree.wrap("ab_averyveryverylongpart_c", lambda text: len(text) <= 6),
                         ["ab_", "averyveryverylongpart_", "c"])

    def test_a_short_name_is_one_line(self) -> None:
        self.assertEqual(clip_tree.wrap("emote_bow", lambda text: True), ["emote_bow"])
        self.assertEqual(clip_tree.wrap("", lambda text: False), [""])


if __name__ == "__main__":
    unittest.main()
