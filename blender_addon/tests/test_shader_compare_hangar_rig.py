"""The wall profile of the shader-compare hangar rig (``scripts/shader_compare/build_hangar_rig.py``).

WOR-1355: each rig wall was one vertical quad at the depth of a single ray cast at
probe height. The New Babbage wall leans out over a dark band near the floor (an
overhang whose faces look down), so the shot-1 crop saw a bright vertical plane
where the game shows that dark underside. A wall is now one band per ray height,
with a step face between two bands at different depths.
"""

from __future__ import annotations

import sys
import types
import unittest
from pathlib import Path
from unittest import mock

SCRIPTS = Path(__file__).resolve().parents[1] / "scripts" / "shader_compare"


def _import_build_hangar_rig():
    fakes = {name: types.ModuleType(name) for name in ("bpy", "mathutils")}
    fakes["mathutils"].Matrix = fakes["mathutils"].Vector = object
    with mock.patch.dict(sys.modules, fakes), mock.patch.object(sys, "path", [str(SCRIPTS), *sys.path]):
        sys.modules.pop("build_hangar_rig", None)
        import build_hangar_rig
    return build_hangar_rig


rig = _import_build_hangar_rig()


def _normal(corners):
    a, b, c = corners[0], corners[1], corners[2]
    u = [b[i] - a[i] for i in range(3)]
    v = [c[i] - a[i] for i in range(3)]
    return (u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0])


class FloorSampleTests(unittest.TestCase):
    """WOR-2519: a floor hit on a face with zero UV area (a sliver at a seam) has no
    texture scale, so the rig samples the floor on a hit whose face has one."""

    def test_skips_a_face_with_zero_uv_area(self):
        areas = {"sliver": (2.0, 0.0), "tile": (2.0, 0.5)}
        with mock.patch.object(rig, "face_areas", side_effect=lambda h: areas[h]):
            self.assertEqual(rig.textured_hit(["sliver", "tile"]), "tile")

    def test_no_textured_face_stops(self):
        with mock.patch.object(rig, "face_areas", return_value=(2.0, 0.0)):
            with self.assertRaises(SystemExit):
                rig.textured_hit(["sliver"])


class BandHeightTests(unittest.TestCase):
    def test_bands_cover_floor_to_ceiling(self):
        bands = rig.band_heights(10.0, 4)
        self.assertEqual(bands, [(0.0, 2.5), (2.5, 5.0), (5.0, 7.5), (7.5, 10.0)])


class WallQuadTests(unittest.TestCase):
    def test_vertical_bands_face_into_the_hangar(self):
        # +X wall: the hangar is on the -X side.
        quads = rig.wall_quads("x", 1, (-5.0, 5.0), [(0.0, 2.0, 10.0), (2.0, 4.0, 10.0)])
        self.assertEqual([q[0] for q in quads], ["band", "band"])
        for _kind, _index, corners in quads:
            self.assertLess(_normal(corners)[0], 0.0)
            self.assertTrue(all(c[0] == 10.0 for c in corners))

    def test_overhang_step_faces_down(self):
        # The lower band is further out than the upper one: the upper band hangs over it.
        quads = rig.wall_quads("x", -1, (-5.0, 5.0), [(0.0, 2.0, -14.0), (2.0, 4.0, -10.0)])
        steps = [q for q in quads if q[0] == "step"]
        self.assertEqual(len(steps), 1)
        _kind, index, corners = steps[0]
        self.assertEqual(index, 1, "an overhang's underside belongs to the upper (nearer) band")
        self.assertTrue(all(c[2] == 2.0 for c in corners))
        self.assertLess(_normal(corners)[2], 0.0)

    def test_ledge_step_faces_up(self):
        quads = rig.wall_quads("y", 1, (-5.0, 5.0), [(0.0, 2.0, 8.0), (2.0, 4.0, 12.0)])
        _kind, index, corners = [q for q in quads if q[0] == "step"][0]
        self.assertEqual(index, 0, "a ledge's top belongs to the lower (nearer) band")
        self.assertGreater(_normal(corners)[2], 0.0)

    def test_no_step_between_bands_at_one_depth(self):
        quads = rig.wall_quads("y", -1, (-5.0, 5.0), [(0.0, 2.0, -8.0), (2.0, 4.0, -8.0)])
        self.assertEqual([q[0] for q in quads], ["band", "band"])

    def test_no_step_between_bands_on_one_face(self):
        # Two rays on one flat wall differ by float noise, not by a real step.
        quads = rig.wall_quads("x", -1, (-5.0, 5.0), [(0.0, 2.0, -96.17), (2.0, 4.0, -96.1705)])
        self.assertEqual([q[0] for q in quads], ["band", "band"])


class OpenClipTests(unittest.TestCase):
    """WOR-1489: the floor is cast with each animated entity at the end of its
    ``door_open`` clip (the lift up, as in every game shot). A clip's id is
    ``<owner key>__<clip>`` (docs/decomposed-export-contract.md)."""

    def test_door_open_clip_of_any_owner(self):
        self.assertTrue(rig.is_open_clip("ht_hangar_ship_elev_xl_a__door_open"))
        self.assertTrue(rig.is_open_clip("item_0123456789abcdef__door_open"))

    def test_other_clips_are_not_posed(self):
        for name in ("ht_hangar_ship_elev_xl_a__door_close", "elevator_door_double_a__door_opened",
                     "kiosk_personal_inventory_1_a__open", "door_open"):
            self.assertFalse(rig.is_open_clip(name), name)


class RetargetDriverTests(unittest.TestCase):
    """WOR-2042: a rig lamp shared its light data with the hangar lamp, whose camera-fade
    driver (WOR-1966) reads the hangar lamp's position. ``libraries.write`` followed that
    driver and wrote the hangar lamp, its area collections and the package root into the
    rig; a compare scene then held two package roots, and the rig lamp faded by the
    unshifted hangar position."""

    @staticmethod
    def _tree(*target_ids):
        def variable(target_id):
            return types.SimpleNamespace(targets=[types.SimpleNamespace(id=target_id)])

        driver = types.SimpleNamespace(variables=[variable(t) for t in target_ids])
        curves = [types.SimpleNamespace(driver=driver)]
        return types.SimpleNamespace(animation_data=types.SimpleNamespace(drivers=curves))

    def test_targets_of_the_source_lamp_move_to_the_copy(self):
        source, copy, camera = object(), object(), object()
        tree = self._tree(source, camera, source)
        self.assertEqual(rig.retarget_drivers(tree, source, copy), 2)
        targets = [v.targets[0].id for v in tree.animation_data.drivers[0].driver.variables]
        self.assertEqual(targets, [copy, camera, copy])

    def test_no_tree_or_no_drivers(self):
        self.assertEqual(rig.retarget_drivers(None, object(), object()), 0)
        self.assertEqual(rig.retarget_drivers(types.SimpleNamespace(animation_data=None), object(), object()), 0)


if __name__ == "__main__":
    unittest.main()
