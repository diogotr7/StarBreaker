"""`character/outfit_calls.py`: outfit calls that run at the same time (WOR-1918).

Synthetic blocks (class names `syn_*`): changes made while calls run, a stale
result that must not win, a replaced choice that cancels its call, a clear.
"""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from starbreaker_addon.character import outfit_calls as oc  # noqa: E402


def _row(port, current=None, types=()):
    return {"port": port, "label": port.title(), "types": list(types),
            "current": {"class": current, "name": current} if current else None}


def _block():
    return {
        "slots": [
            _row("body", "syn_undersuit", ["Char_Armor_Undersuit"]),
            _row("body/helmet", None, ["Char_Armor_Helmet"]),
            _row("body/arms", None, ["Char_Armor_Arms"]),
            _row("body/legs", None, ["Char_Armor_Legs"]),
        ],
        "ports": [_row("hand_r")],
    }


class BlockTests(unittest.TestCase):
    def test_a_slot_change_empties_the_slots_below_it(self):
        worn = oc.slot_after(oc.slot_after(_block(), "body/helmet", "syn_helmet"), "body", "syn_suit2")
        self.assertEqual(oc.wear_list(worn), ["syn_suit2"])
        self.assertEqual(oc.wear_list(oc.slot_after(_block(), "body/arms", "syn_arms")),
                         ["syn_undersuit", "syn_arms"])

    def test_a_set_fills_its_slots_and_keeps_a_piece_with_no_slot(self):
        block = oc.set_after(_block(), [("syn_arms", "Arms", "Char_Armor_Arms"),
                                        ("syn_core", "Core", "Char_Armor_Torso")])
        self.assertEqual(oc.wear_list(block), ["syn_undersuit", "syn_arms", "syn_core"])

    def test_a_port_change_is_in_the_attach_rows(self):
        block = oc.port_after(_block(), "hand_r", "syn_rifle", "Rifle")
        self.assertEqual(oc.changed(_block(), block), {("ports", "hand_r")})


class SceneCallsTests(unittest.TestCase):
    def setUp(self):
        self.calls = oc.SceneCalls()
        self.applied = _block()

    def pick(self, port, key):
        desired = oc.slot_after(self.calls.view(self.applied), port, key)
        return self.calls.change(self.applied, desired)

    def test_two_changes_start_while_a_call_runs(self):
        cancel, first = self.pick("body/helmet", "syn_helmet")
        self.assertEqual(cancel, [])
        cancel, second = self.pick("body/arms", "syn_arms")
        cancel3, third = self.pick("body/legs", "syn_legs")
        self.assertEqual(cancel + cancel3, [], "a change to another slot keeps the running calls")
        self.assertEqual([c.serial for c in self.calls.live()], [1, 2, 3])
        # Each new call asks for every desired choice, not only its own.
        self.assertEqual(oc.wear_list(third.request), ["syn_undersuit", "syn_helmet", "syn_arms", "syn_legs"])
        self.assertEqual(self.calls.pending(self.applied),
                         {("slots", "body/helmet"), ("slots", "body/arms"), ("slots", "body/legs")})

    def test_a_stale_result_does_not_win(self):
        _, first = self.pick("body/helmet", "syn_helmet")
        _, second = self.pick("body/arms", "syn_arms")
        use, cancel = self.calls.finished(second.serial, True, self.applied)
        self.assertTrue(use)
        self.assertEqual(cancel, [first.serial], "an older call stops when a newer result is in")
        self.applied = second.request
        use, _ = self.calls.finished(first.serial, True, self.applied)
        self.assertFalse(use, "the older result must not replace the newer one")
        self.assertIsNone(self.calls.desired)

    def test_an_older_result_that_comes_first_goes_in(self):
        _, first = self.pick("body/helmet", "syn_helmet")
        _, second = self.pick("body/arms", "syn_arms")
        use, cancel = self.calls.finished(first.serial, True, self.applied)
        self.assertTrue(use)
        self.assertEqual(cancel, [])
        self.applied = first.request
        self.assertEqual(self.calls.pending(self.applied), {("slots", "body/arms")})
        self.assertTrue(self.calls.finished(second.serial, True, self.applied)[0])
        self.assertIsNone(self.calls.desired)

    def test_a_new_choice_for_a_slot_cancels_the_calls_that_carry_the_old_one(self):
        _, first = self.pick("body/helmet", "syn_helmet")
        _, second = self.pick("body/arms", "syn_arms")  # carries syn_helmet too
        cancel, third = self.pick("body/helmet", "syn_helmet2")
        self.assertEqual(cancel, [first.serial, second.serial])
        self.assertEqual(oc.wear_list(third.request), ["syn_undersuit", "syn_helmet2", "syn_arms"])
        # A cancelled call that still ends with a result never goes in.
        self.assertFalse(self.calls.finished(second.serial, True, self.applied)[0])

    def test_a_clear_while_the_slot_exports_cancels_its_call(self):
        _, first = self.pick("body/helmet", "syn_helmet")
        cancel, call = self.pick("body/helmet", None)
        self.assertEqual(cancel, [first.serial])
        self.assertIsNone(call, "the scene has the desired outfit already")
        self.assertIsNone(self.calls.desired)
        self.assertEqual(self.calls.pending(self.applied), set())

    def test_a_change_back_while_a_call_runs_starts_no_second_call(self):
        _, first = self.pick("body/helmet", "syn_helmet")
        _, second = self.pick("body/helmet", "syn_helmet2")
        cancel, third = self.pick("body/helmet", "syn_helmet")
        self.assertEqual(cancel, [second.serial])
        self.assertIsNotNone(third, "the first call was cancelled: a new one asks again")

    def test_a_failed_last_call_shows_the_scene_again(self):
        _, first = self.pick("body/helmet", "syn_helmet")
        use, _ = self.calls.finished(first.serial, False, self.applied)
        self.assertFalse(use)
        self.assertIsNone(self.calls.desired)
        self.assertEqual(self.calls.view(self.applied), self.applied)


if __name__ == "__main__":
    unittest.main()
