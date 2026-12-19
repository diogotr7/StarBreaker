"""`character/outfit.py`: the slot and port rows of the outfit block (WOR-1511 layout prototype)."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "starbreaker_addon" / "character"))

import outfit  # noqa: E402

MOCK = (Path(__file__).with_name("fixtures") / "character_outfit_mock.json").read_text()


class OutfitTests(unittest.TestCase):
    def test_hotspots_on_one_bone_are_spread_around_it(self) -> None:
        steps = outfit.shared_anchor_steps(["syn_chest", "syn_head", "syn_chest", "syn_chest"])
        self.assertEqual(steps, [-1.0, 0.0, 0.0, 1.0])
        self.assertEqual(outfit.shared_anchor_steps(["syn_a", "syn_a"]), [-0.5, 0.5])

    def test_rows_come_from_the_block(self) -> None:
        data = outfit.Outfit.parse(MOCK)
        slots = data.rows(outfit.SLOTS)
        self.assertEqual(slots[0].label, "Helmet")
        self.assertEqual(slots[0].current, "Morozov-SH Helmet Thule")
        legs = data.row("Armor_Legs")
        self.assertEqual(legs.current, "")
        sidearm = data.row("wep_sidearm")
        self.assertFalse(sidearm.usable)
        self.assertEqual(sidearm.reason, "Needs a legs piece")

    def test_no_block_gives_no_rows(self) -> None:
        self.assertEqual(outfit.Outfit.parse("").rows(outfit.SLOTS), [])

    def test_broken_block_raises(self) -> None:
        # The add-on writes the block with json.dumps: bad data is a bug, not "no slots".
        for text in ("not json", "[]"):
            with self.assertRaises(ValueError):
                outfit.Outfit.parse(text)
        with self.assertRaises(KeyError):  # `exported` is required: no silent "exported"
            outfit.Outfit({"choices": {"p": [{"class": "a", "name": "A"}]}}).choices("p")
        with self.assertRaises((KeyError, TypeError, AttributeError)):
            outfit.Outfit({"slots": ["not a row"]}).rows(outfit.SLOTS)
        with self.assertRaises((KeyError, TypeError, AttributeError)):
            outfit.Outfit({"slots": ["not a row"], "choices": {"p": []}}).with_current("p", None)

    def test_choose_and_clear(self) -> None:
        data = outfit.Outfit.parse(MOCK)
        key = data.choices("Armor_Legs")[1].key
        worn = data.with_current("Armor_Legs", key)
        self.assertEqual(worn.row("Armor_Legs").current, "ORC-mkX Legs Woodland")
        self.assertEqual(data.row("Armor_Legs").current, "")  # the original is unchanged
        self.assertEqual(worn.with_current("Armor_Legs", None).row("Armor_Legs").current, "")
        with self.assertRaises(KeyError):
            data.with_current("Armor_Legs", "not_a_choice")

    def test_choices_mark_what_is_not_exported(self) -> None:
        choices = outfit.Outfit.parse(MOCK).choices("Armor_Legs")
        self.assertEqual([c.exported for c in choices], [True, False])

    def test_order_by_height_and_sides(self) -> None:
        rows = outfit.Outfit.parse(MOCK).rows(outfit.SLOTS)
        heights = {"Head": 1.6, "Spine3": 1.31, "Spine2": 1.24, "LeftArm": 1.46, "Spine": 1.09}
        ordered = outfit.order_by_height(rows, heights)
        self.assertEqual(
            [r.label for r in ordered], ["Helmet", "Arms", "Backpack", "Core", "Undersuit", "Legs"]
        )  # Legs has no known anchor here: it keeps its place at the end
        left, right = outfit.alternate_sides(ordered)
        self.assertEqual([r.label for r in left], ["Helmet", "Backpack", "Undersuit"])
        self.assertEqual([r.label for r in right], ["Arms", "Core", "Legs"])


if __name__ == "__main__":
    unittest.main()
