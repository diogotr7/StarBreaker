"""Receiver sets stay within Cycles' light linking limit (WOR-1892); the render check is test_area_lights."""

import importlib.util
from pathlib import Path
from types import SimpleNamespace
import unittest

PATH = Path(__file__).resolve().parents[1] / "starbreaker_addon/runtime/light_link_budget.py"
SPEC = importlib.util.spec_from_file_location("light_link_budget_under_test", PATH)
budget = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(budget)
grant_receivers = budget.grant_receivers


class GrantReceiversTests(unittest.TestCase):
    def test_seventy_rooms_get_sets_until_the_default_set_and_63_more_fill_the_limit(self):
        scene = {"shared plane": frozenset()}
        planned = [(f"room {index}", [f"mesh {index}"]) for index in range(70)]
        self.assertEqual(grant_receivers(scene, 0, planned), [f"room {index}" for index in range(63)])

    def test_sets_of_other_packages_count(self):
        others = {f"other mesh {index}": frozenset({f"other set {index}"}) for index in range(62)}
        scene = {**others, "shared plane": frozenset()}
        planned = [("big room", ["mesh a", "mesh b"]), ("small room", ["mesh c"])]
        self.assertEqual(grant_receivers(scene, 62, planned), ["big room"])

    def test_receiver_collection_limit_holds_when_rooms_share_one_membership(self):
        # Two sets that hold the same objects are one light set but two collections.
        scene = {"mesh": frozenset({f"other set {index}" for index in range(63)})}
        self.assertEqual(grant_receivers(scene, 63, [("a", ["mesh"]), ("b", ["mesh"])]), ["a"])



class _Emitter:
    def __init__(self, receiver=None, blocker=None):
        self.light_linking = SimpleNamespace(receiver_collection=receiver, blocker_collection=blocker)


class IsOverLimitTests(unittest.TestCase):
    def test_the_sets_of_all_packages_count_and_each_kind_of_link_alone(self):
        def scene(**counts):
            lamps = []
            for kind, count in counts.items():
                for _ in range(count):
                    mesh = _Emitter()
                    lamps += [mesh, _Emitter(**{kind: type("Collection", (), {"all_objects": [mesh]})()})]
            return lamps

        for counts, is_over in (({}, False), ({"blocker": 63}, False), ({"blocker": 64}, True), ({"receiver": 64}, True),
                                ({"receiver": 63, "blocker": 63}, False)):
            with self.subTest(counts):
                self.assertEqual(budget.is_over_limit(scene(**counts)), is_over)


if __name__ == "__main__":
    unittest.main()
