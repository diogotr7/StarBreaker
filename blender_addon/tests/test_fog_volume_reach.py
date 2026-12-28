"""Which probes reach a fog volume (``runtime/importer/fog_volumes.py``), without Blender."""

from __future__ import annotations

import json
import types
import unittest
from unittest import mock

import fake_nodes
import numpy as np

fake_nodes.install()

from starbreaker_addon.runtime.importer import fog_volumes  # noqa: E402

ID, REPORT = "starbreaker_fog_volume_id", "starbreaker_fog_volume_report"
STEP = 1e-4  # each volume is this much farther out than the one before it (WOR-4181)


class Thing(dict):
    """An object with custom properties."""

    type = "MESH"

    def __init__(self, name: str = "", half: float = 1.0, **properties) -> None:
        super().__init__(properties)
        self.name, self.children_recursive = name, []
        self.matrix_world = [[half * (row == column) for column in range(4)] for row in range(3)] + [[0.0, 0.0, 0.0, 1.0]]
        self.material_slots = [types.SimpleNamespace(material="plain")]


def record(name: str):
    params = {"active": True, "volumeType": 1, "globalDensity": 1.0, "size": dict.fromkeys("xyz", 2.0), "color": dict.fromkeys("rgb", 1.0)}
    return types.SimpleNamespace(name=name, params=params, raw={}, position=(0, 0, 0), rotation=(1, 0, 0, 0), scale=(1.0, 1.0, 1.0))


class FogReachTests(unittest.TestCase):
    def rows(self, start: float) -> list[dict]:
        """The report of two equal volumes, each 1 m from the centre to a face, with a probe box that starts at ``start``."""
        root = Thing("root")
        root.children_recursive = [Thing(f"fog_{n}", 1.0 + STEP * n, **{ID: f"0:{n}"}) for n in range(2)]
        view = fog_volumes.FogVolumesMixin()
        view.package_root = root
        view.context = types.SimpleNamespace(scene=None)
        interior = types.SimpleNamespace(name="cabin", fog_volumes=[record("0"), record("1")], environment_probes=[])
        view.package = types.SimpleNamespace(scene=types.SimpleNamespace(interiors=[interior]))
        probe = {"probe": types.SimpleNamespace(name="near"), "aabb": ((start, -1.0, -1.0), (start + 1.0, 1.0, 1.0))}
        view._fog_probes = lambda *_arguments: ([probe], {})
        view._ambient_lights = lambda *_arguments: []
        with mock.patch.multiple(fog_volumes, is_game_match=lambda _context: True, sync_world_scatter=lambda _scene: False,
                                 keep_realistic_fog=lambda _root: {}, way_home=lambda *_arguments: (np.eye(4), "why"), stored_materials=lambda *_arguments: {}):
            view.apply_fog_volumes()
        return json.loads(root[REPORT])["volumes"]

    def test_the_authored_size_counts_and_not_the_drawn_one(self) -> None:
        # The exporter makes a lit material by the authored box (`Volume::frame`), so a probe that touches only the
        # drawn box of the second volume has none, and that is no fault.
        self.assertEqual(["ambient_missing" in row for row in self.rows(1.0 + STEP / 2)], [False, False])
        self.assertEqual(["ambient_missing" in row for row in self.rows(1.0 - STEP / 2)], [True, True])


if __name__ == "__main__":
    unittest.main()
