"""Where a ship can be with the Game match materials of its file (``runtime/game_match_table.py``), without Blender."""

from __future__ import annotations

import json
import types
import unittest

import fake_nodes
import numpy as np

fake_nodes.install()

from starbreaker_addon.runtime import game_match_table as table  # noqa: E402


def frame(angle: float, place: tuple[float, float, float], size: float = 1.0) -> np.ndarray:
    matrix = np.eye(4)
    matrix[:2, :2] = [[np.cos(angle), -np.sin(angle)], [np.sin(angle), np.cos(angle)]]
    matrix[:3, :3] *= size
    matrix[:3, 3] = place
    return matrix


ROOMS = [frame(0.5, (2.0, -1.0, 0.5)), frame(-1.0, (40.0, 3.0, 0.0))]


class WayHomeTests(unittest.TestCase):
    def way_home(self, rooms: list, **more):
        """As Blender has them: in single precision."""
        rooms = [None if room is None else types.SimpleNamespace(matrix_world=room.astype(np.float32)) for room in rooms]
        places = [[index, [float(value) for value in room[:3].ravel()]] for index, room in enumerate(ROOMS)]
        self.root = {"starbreaker_game_match_materials": json.dumps({"schema": 2, "places": places, **more}),
                     "starbreaker_game_match_registry": {}}
        return table.way_home(self.root, rooms.__getitem__)

    def test_the_way_goes_to_the_first_place_of_the_ship(self) -> None:
        for name, move in (("moved", frame(0.0, (30.0, -4.0, 2.0))), ("turned", frame(2.0, (0.0, 0.0, 0.0))),
                           ("far away", frame(1.0, (9000.0, -4000.0, 2.0))), ("larger", frame(1.0, (5.0, 0.0, 0.0), 3.0))):
            with self.subTest(name):
                home, problem = self.way_home([move @ room for room in ROOMS], moves_with_ship=True)
                self.assertIsNone(problem)
                np.testing.assert_allclose(home @ move, np.eye(4), atol=0.01)

    def test_a_ship_in_its_first_place_gets_no_rounding(self) -> None:
        for more in ({}, {"moves_with_ship": True}):
            home, problem = self.way_home(ROOMS, **more)
            self.assertIsNone(problem)
            np.testing.assert_array_equal(home, np.eye(4))

    def test_a_ship_whose_rooms_are_not_together_has_none(self) -> None:
        move = frame(1.0, (5.0, 0.0, 0.0))
        for name, rooms, more in (("one room moved", [ROOMS[0], move @ ROOMS[1]], {"moves_with_ship": True}),
                                  ("one room turned", [ROOMS[0], ROOMS[1] @ frame(0.01, (0.0, 0.0, 0.0))], {"moves_with_ship": True}),
                                  ("no room", [ROOMS[0], None], {"moves_with_ship": True}),
                                  ("a file with places in the world", [move @ room for room in ROOMS], {})):
            with self.subTest(name):
                home, problem = self.way_home(rooms, **more)
                self.assertEqual(problem, table.MOVED)
                np.testing.assert_array_equal(home, np.eye(4))
        self.assertEqual(table.way_home({}, None)[1], table.NO_TABLE)

    def test_a_deleted_list_of_materials_is_no_table(self) -> None:
        """The list is in a text, and the user can delete it: Blender then gives no value for the property."""
        self.way_home(ROOMS)
        self.root["starbreaker_game_match_registry"] = None
        self.assertEqual(table.way_home(self.root, None)[1], table.NO_TABLE)


if __name__ == "__main__":
    unittest.main()
