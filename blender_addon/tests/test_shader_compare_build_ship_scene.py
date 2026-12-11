"""The materials step of the shader-compare ship scene (``scripts/shader_compare/build_ship_scene.py``).

WOR-1337: ``--palette <id>`` overrode the palette of every object (the interior too) and
never applied the paint's own exterior material sidecar. ``--paint <id>`` keeps the
authored palettes and then applies the paint the way the add-on's paint switch does.

WOR-1369: the ship opens in its bind pose, which no game state shows (the Clipper: gear
down, wings flat). ``--pose <animation>[:<mode>]`` applies a pose before the ship is grounded.
"""

from __future__ import annotations

import math
import sys
import types
import unittest
from pathlib import Path
from unittest import mock

SCRIPTS = Path(__file__).resolve().parents[1] / "scripts" / "shader_compare"


def _import_build_ship_scene():
    """Import the script with stand-ins for the Blender-only modules it imports."""
    fakes = {name: types.ModuleType(name) for name in ("bpy", "mathutils", "build_hangar_rig")}
    fakes["mathutils"].Euler = fakes["mathutils"].Matrix = fakes["mathutils"].Vector = object
    fakes["build_hangar_rig"].RIG_COLLECTION = "rig"
    with mock.patch.dict(sys.modules, fakes), mock.patch.object(sys, "path", [str(SCRIPTS), *sys.path]):
        sys.modules.pop("build_ship_scene", None)
        import build_ship_scene
    return build_ship_scene


build_ship_scene = _import_build_ship_scene()


class FakePackageOps:
    def __init__(self) -> None:
        self.calls: list[tuple] = []

    def refresh_materials_for_package_root(self, context, root, palette_id):
        self.calls.append(("refresh", palette_id))
        return 10

    def apply_paint_to_package_root(self, context, root, palette_id):
        self.calls.append(("paint", palette_id))
        return 3


class ParseArgsTests(unittest.TestCase):
    def _parse(self, *args: str) -> dict:
        with mock.patch.object(sys, "argv", ["blender", "--", "rig.blend", "out.blend", *args]):
            return build_ship_scene.parse_args()

    def test_paint_is_read(self) -> None:
        self.assertEqual(self._parse("--paint", "drak_clipper_apis")["paint"], "drak_clipper_apis")
        self.assertIsNone(self._parse()["paint"])

    def test_palette_is_refused(self) -> None:
        # A palette override repaints the interior too; the compare must not offer it.
        with self.assertRaises(SystemExit):
            self._parse("--palette", "drak_clipper_apis")


class AttitudeTests(unittest.TestCase):
    """WOR-1385: a ship that lands pitched (the Hyun: DataCore ``landingRotationOffset``
    x = 73.2) cannot stand right when the build can only turn it about Z."""

    def _parse(self, *args: str) -> dict:
        with mock.patch.object(sys, "argv", ["blender", "--", "rig.blend", "out.blend", *args]):
            return build_ship_scene.parse_args()

    def test_pitch_and_roll_default_to_level(self) -> None:
        opts = self._parse()
        self.assertEqual((opts["pitch-deg"], opts["roll-deg"]), ("0", "0"))

    def test_pitch_and_roll_are_read(self) -> None:
        opts = self._parse("--pitch-deg", "73.2", "--roll-deg", "-2", "--yaw-deg", "90")
        self.assertEqual((opts["pitch-deg"], opts["roll-deg"], opts["yaw-deg"]), ("73.2", "-2", "90"))

    def test_attitude_is_the_engine_ang3_order_with_the_yaw_as_its_z(self) -> None:
        # Ang3 is R = Rz Ry Rx (Blender Euler XYZ); a yaw about world +Z after it adds to z.
        self.assertEqual(build_ship_scene.attitude_euler(73.2, 0.0, 90.0),
                         (math.radians(73.2), 0.0, math.radians(90.0)))


class OffsetTests(unittest.TestCase):
    """WOR-1663: the data spot of a delivered ship is the landing area's centre, the rig's
    origin. A game shot can show the ship turned and moved off it (Clipper shot 1: about
    8.4 degrees, 1.5 m), which a yaw about +Z alone cannot place."""

    def _parse(self, *args: str) -> dict:
        with mock.patch.object(sys, "argv", ["blender", "--", "rig.blend", "out.blend", *args]):
            return build_ship_scene.parse_args()

    def test_offset_defaults_to_the_landing_area_centre(self) -> None:
        self.assertEqual(self._parse()["offset-m"], (0.0, 0.0))

    def test_offset_is_read_as_floor_metres(self) -> None:
        self.assertEqual(self._parse("--offset-m", "-1.45,-0.03")["offset-m"], (-1.45, -0.03))

    def test_an_offset_that_is_not_two_numbers_is_refused(self) -> None:
        for bad in ("1", "1,2,3", "a,b", ""):
            with self.assertRaises(SystemExit):
                build_ship_scene.parse_offset(bad)


class FakeAnimationTools:
    def __init__(self, status: str = "ok") -> None:
        self.status = status
        self.calls: list[tuple] = []

    def apply_animation_mode(self, context, root_name, animation, mode):
        self.calls.append((root_name, animation, mode))
        return {"status": self.status, "updated_count": 4, "message": "m"}

    def apply_fragment_pose(self, context, root_name, fragment, frag_tag, mode):
        self.calls.append(("fragment", root_name, fragment, frag_tag, mode))
        return {"status": self.status, "updated_count": 4, "message": "m"}

    def apply_animation_layer(self, context, root_name, animation, mode):
        self.calls.append(("layer", root_name, animation, mode))
        return {"status": self.status, "updated_count": 4, "message": "m"}


class PoseTests(unittest.TestCase):
    def _parse(self, *args: str) -> dict:
        with mock.patch.object(sys, "argv", ["blender", "--", "rig.blend", "out.blend", *args]):
            return build_ship_scene.parse_args()

    def test_no_pose_keeps_the_bind_pose(self) -> None:
        self.assertIsNone(self._parse()["pose"])

    def test_pose_defaults_to_the_end_of_the_animation(self) -> None:
        self.assertEqual(build_ship_scene.parse_pose("landing_gear_deploy"), ("landing_gear_deploy", "snap_last"))
        self.assertEqual(build_ship_scene.parse_pose("Canopy:snap_first"), ("Canopy", "snap_first"))

    def test_a_mode_that_is_not_a_snap_is_refused(self) -> None:
        for bad in ("Canopy:action", "Canopy:none", "Canopy:", ":snap_last"):
            with self.assertRaises(SystemExit):
                build_ship_scene.parse_pose(bad)

    def test_pose_is_applied_with_the_animation_tools(self) -> None:
        tools = FakeAnimationTools()
        build_ship_scene.apply_pose(None, "root", ("landing_gear_deploy", "snap_last"), tools)
        self.assertEqual(tools.calls, [("root", "landing_gear_deploy", "snap_last")])

    def test_a_pose_the_package_cannot_apply_is_refused(self) -> None:
        with self.assertRaises(SystemExit):
            build_ship_scene.apply_pose(None, "root", ("nope", "snap_last"), FakeAnimationTools("error"))

    def test_a_fragment_pose_plays_every_scope_of_the_fragment(self) -> None:
        # WOR-1407: ``<fragment>/<frag tag>`` plays the option of each scope (the body
        # clip of each gear too), not one option of the fragment.
        self.assertEqual(build_ship_scene.parse_pose("Landing_Gear/Deploy"), ("Landing_Gear/Deploy", "snap_last"))
        tools = FakeAnimationTools()
        build_ship_scene.apply_pose(None, "root", ("Landing_Gear/Deploy", "snap_last"), tools)
        self.assertEqual(tools.calls, [("fragment", "root", "Landing_Gear", "Deploy", "snap_last")])

    def test_a_fragment_pose_the_package_cannot_apply_is_refused(self) -> None:
        with self.assertRaises(SystemExit):
            build_ship_scene.apply_pose(None, "root", ("Landing_Gear/Deploy", "snap_last"), FakeAnimationTools("error"))

    def test_no_layer_by_default(self) -> None:
        self.assertIsNone(self._parse()["layer"])

    def test_layer_is_read_as_a_snap(self) -> None:
        # WOR-1684: a clip the game plays on its own sequencer layer while landed
        # (the Hyun's cargo_deploy), given on top of the --pose.
        self.assertEqual(self._parse("--layer", "cargo_deploy")["layer"], ("cargo_deploy", "snap_last"))
        with self.assertRaises(SystemExit):
            self._parse("--layer", "cargo_deploy:action")

    def test_layer_is_snapped_on_top_of_the_pose(self) -> None:
        tools = FakeAnimationTools()
        build_ship_scene.apply_layer(None, "root", ("cargo_deploy", "snap_last"), tools)
        self.assertEqual(tools.calls, [("layer", "root", "cargo_deploy", "snap_last")])

    def test_a_layer_the_package_cannot_apply_is_refused(self) -> None:
        with self.assertRaises(SystemExit):
            build_ship_scene.apply_layer(None, "root", ("nope", "snap_last"), FakeAnimationTools("error"))


class BuildMaterialsTests(unittest.TestCase):
    def test_no_paint_builds_the_authored_palettes_only(self) -> None:
        ops = FakePackageOps()
        applied = build_ship_scene.apply_materials(None, object(), ops, {}, None)
        self.assertEqual(ops.calls, [("refresh", None)])
        self.assertEqual(applied, 10)

    def test_paint_keeps_authored_palettes_then_applies_the_paint(self) -> None:
        ops = FakePackageOps()
        applied = build_ship_scene.apply_materials(None, object(), ops, {"p": object()}, "p")
        self.assertEqual(ops.calls, [("refresh", None), ("paint", "p")])
        self.assertEqual(applied, 13)

    def test_a_paint_the_package_does_not_have_is_refused(self) -> None:
        ops = FakePackageOps()
        with self.assertRaises(SystemExit):
            build_ship_scene.apply_materials(None, object(), ops, {"p": object()}, "q")
        self.assertEqual(ops.calls, [])


if __name__ == "__main__":
    unittest.main()
