"""A relief POM decal face takes the host of another object under it (WOR-2524, WOR-2528).

Runs ``relief_pom_host_foreign_blender_probe.py`` in headless Blender (skipped when Blender is
not installed; ``BLENDER_BIN`` names the program). The exporter binds each decal face to a
host in its own mesh only. At a ship's lens frame the frame is another object in a hole of
the wing panel, and the decal strip over it must take the frame's host, not the wing paint.
A snap Blender has its own ``/tmp``: set ``TMPDIR`` to a folder under your home.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

PROBE = Path(__file__).resolve().parent / "relief_pom_host_foreign_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class ReliefPomHostForeignBlenderTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        with tempfile.TemporaryDirectory() as directory:
            result = Path(directory) / "result.json"
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", str(result)],
                capture_output=True, text=True, timeout=600,
            )
            if not result.is_file():
                raise AssertionError(run.stdout[-3000:] + run.stderr[-3000:])
            cls.report = json.loads(result.read_text(encoding="utf-8"))

    def assertClose(self, got, want, msg="", delta=1e-4):
        self.assertEqual(len(got), len(want), msg)
        for g, w in zip(got, want):
            self.assertAlmostEqual(g, w, delta=delta, msg=f"{msg}: {got} != {want}")

    def assertFrameValues(self, corners):
        for corner, values in corners.items():
            self.assertClose(values["host_uv"], values["want_uv"], f"host uv {corner}")
            self.assertClose(values["host_uv2"], values["want_uv2"], f"host uv2 {corner}")
            self.assertClose(values["host_color"], values["want_color"], f"host colour {corner}", delta=1 / 255)
            self.assertClose(values["uv"], values["own_uv"], f"own uv {corner}")

    def test_the_face_takes_the_clone_of_the_other_objects_host(self) -> None:
        self.assertEqual(self.report["before"]["material"], "relief_decal__host_relief_paint_blue")
        self.assertEqual(self.report["pass"], 1)
        self.assertEqual(self.report["after"]["material"], "relief_decal__host_relief_matte_grey")

    def test_a_host_that_faces_away_from_the_decal_is_not_its_host(self) -> None:
        # WOR-2657: the ray down meets only a back face 19 mm below; the host is 30 um above.
        triangle, distance = self.report["under_own_host"]
        self.assertEqual(triangle, 0)
        self.assertAlmostEqual(distance, 3e-5, delta=1e-6)

    def test_a_mirrored_host_still_faces_the_decal(self) -> None:
        # WOR-2657 review: a host placed with scale -1 keeps the side the game draws.
        self.assertIsNotNone(self.report["under_mirrored_host"])
        triangle, distance = self.report["under_mirrored_host"]
        self.assertEqual(triangle, 0)
        self.assertAlmostEqual(distance, 3e-5, delta=1e-6)

    def test_a_host_with_its_back_at_the_same_place_is_found(self) -> None:
        # WOR-3163: the step past the back face must not go past the front that lies on it.
        for hit, front in self.report["over_two_sided_host"]:
            self.assertIsNotNone(hit)
            self.assertEqual(hit[0], front)
            self.assertAlmostEqual(hit[1], 2e-4, delta=1e-6)

    def test_a_decal_drawn_over_the_paint_above_it_takes_that_paint(self) -> None:
        # WOR-3163: stored 3 mm under the paint, drawn 2 mm over it. The host is the paint, not
        # the front of the damage mesh 19 cm below, and the face is cut where the two paints meet.
        faces = self.report["sunk_drawn_over"]
        self.assertEqual(
            [name for name, _low, _high in faces],
            ["relief_decal__host_relief_matte_grey", "relief_decal__host_relief_paint_blue"],
        )
        self.assertClose([x for _name, low, high in faces for x in (low, high)], [0.0, 0.5, 0.5, 1.0])

    def test_a_decal_drawn_over_two_surfaces_takes_the_top_one(self) -> None:
        # WOR-3636: an opaque copy of the lower surface would hide the top one.
        triangle, distance = self.report["between_two_hosts"]
        self.assertEqual(triangle, 1)
        self.assertAlmostEqual(distance, 2.4e-3, delta=1e-6)

    def test_a_narrow_part_that_crosses_the_decal_is_no_host(self) -> None:
        # WOR-3163: a switch label lies on its panel, not on the rim of the switch above it.
        self.assertEqual(self.report["narrow_bar"], "panel")
        self.assertEqual(self.report["wide_bar"], "bar")

    def test_a_far_part_does_not_replace_the_own_metal_just_above_the_decal(self) -> None:
        # WOR-3764: a bar of the Mule's rack starts 2.7 mm above the decal, the skirting is 40 mm below.
        self.assertEqual(
            self.report["own_metal_above"],
            {"far_part_below": False, "part_just_below": True, "own_metal_too_high": True},
        )

    def test_a_decal_drawn_under_the_surface_above_it_keeps_the_host_below(self) -> None:
        # The offset draws it only 1 mm up, still under the paint 3 mm above.
        self.assertEqual([name for name, *_x in self.report["sunk_drawn_under"]], ["relief_decal__host_relief_hidden_red"])

    def test_the_host_layers_hold_the_other_objects_values_in_its_space(self) -> None:
        self.assertFrameValues(self.report["after"]["corners"])

    def test_the_new_slot_has_no_exporter_host(self) -> None:
        self.assertEqual(self.report["after"]["slot"], 3)
        self.assertEqual(self.report["after"]["host_slots"], [-1, -1, 0, -1])

    def test_only_this_object_gets_its_own_mesh(self) -> None:
        self.assertTrue(self.report["after"]["own_mesh"])
        self.assertEqual(self.report["twin_material"], "relief_decal__host_relief_paint_blue")
        self.assertClose(self.report["twin_host_uv"], [0.9, 0.1])

    def test_a_second_pass_changes_nothing(self) -> None:
        self.assertTrue(self.report["second_same_mesh"])
        self.assertEqual(self.report["second_slots"], 4)
        self.assertEqual(self.report["second"]["material"], self.report["after"]["material"])
        self.assertEqual(self.report["second"]["corners"], self.report["after"]["corners"])

    def test_each_palette_change_keeps_the_slots_and_draws_the_current_clone(self) -> None:
        for number in (2, 3):
            state = self.report[f"p{number}"]
            with self.subTest(palette=number):
                self.assertEqual(self.report[f"p{number}_pass"], 1)
                self.assertEqual(state["slots"], 4)
                self.assertEqual(state["face_slot_material"], state["want"])
                self.assertEqual(state["added_slots"], [3])
                self.assertEqual(state["unused_added_clone_slots"], [])
                self.assertEqual(state["host_slots"], [-1, -1, 0, -1])
                self.assertFrameValues(state["corners"])

    def test_a_replaced_clone_is_handed_to_the_orphan_sweep(self) -> None:
        self.assertIn("relief_decal__host_relief_matte_grey", self.report["removed"])
        self.assertIn("relief_decal__host_relief_matte_grey_p2", self.report["removed"])

    def test_a_stamp_over_a_light_or_a_marking_keeps_the_overlay(self) -> None:
        # WOR-3529: an opaque clone would hide what lies between the decal and its host. The
        # whole stamp keeps the decal's own material, also its face beside the light.
        for case in (
            "between", "touching", "above_the_stored_face", "bound_by_the_exporter", "glow_decal", "painted_marking",
            "beside_the_host_of_the_face",  # its own mesh has the light, but the face takes the panel
            "soft_rim_on_light", "soft_rim_on_glow_decal", "faint_relief_on_paint",
            "strong_part_of_a_faint_stamp",  # its wide faint part must not thin out the share
            "faint_relief",  # the clone draws the host over the light, however faint the relief is
        ):
            with self.subTest(case):
                self.assertEqual(self.report["light"][case], [["relief_decal"] * 2] * 2)

    def test_a_light_on_another_object_counts_far_from_the_origin(self) -> None:
        # The tail lamps of the C2 lost a corner.
        self.assertEqual(
            self.report["light"]["far_host_of_another_object"], [[["relief_decal__host_over_light", "relief_decal"]] * 2] * 4
        )

    def test_a_relief_without_a_clone_is_clear_over_a_light(self) -> None:
        # WOR-3689: the multiply overlay made the lamps of the Gladiator black. The face beside the light
        # keeps its look: the overlay of its stamp, or its own clone. A second pass changes nothing.
        light = self.report["light"]
        self.assertEqual(light["host_of_another_object"], [["relief_decal__host_over_light", "relief_decal"]] * 2)
        released = ["relief_decal__host_over_light", "relief_decal__host_relief_matte_grey"]
        self.assertEqual(light["released_over_its_own_light"], [released] * 2)
        self.assertNotIn("relief_decal__host_over_light", sum(light["released_over_no_light"], []))

    def test_a_large_face_is_cut_at_a_small_light_and_only_that_part_is_clear(self) -> None:
        small = self.report["small_lamp"]
        for areas, faces in small["passes"]:
            self.assertEqual(faces, 4)
            self.assertAlmostEqual(areas["relief_decal__host_over_light"], small["lamp_area"], places=4)
            self.assertAlmostEqual(sum(areas.values()), 4.0, places=4)

    def test_a_relief_over_a_light_that_blends_is_clear(self) -> None:
        # WOR-3725: a glow card is no host, so the pass looks for it apart from the hosts.
        for case in ("blended_under", "blended_over", "lifted_under"):
            with self.subTest(case):
                self.assertEqual(self.report["light"][case], [["relief_decal__host_over_light", "relief_decal"]] * 2)

    def test_a_stamp_that_hides_no_light_takes_the_clone(self) -> None:
        for case in ("above_the_drawn_face", "lifted_over", "lifted_level", "blended_over_the_drawn_face", "blended_under_the_host", "under_the_host", "at_the_rim", "off", "dirt", "clear_relief", "soft_rim_on_paint", "marking_in_its_plane"):
            with self.subTest(case):
                self.assertEqual(self.report["light"][case], [["relief_decal__host_relief_matte_grey"] * 2] * 2)

    def test_a_light_that_is_the_host_in_its_own_mesh_is_not_hidden(self) -> None:
        # The exporter cut the face at the border of the light, and the clone glows too.
        faces = ["relief_decal__host_relief_light_own_host", "relief_decal__host_relief_matte_grey"]
        self.assertEqual(self.report["light"]["host_of_its_own_object"], [faces] * 2)

    def test_the_part_of_a_sheet_over_a_deep_hole_keeps_the_overlay(self) -> None:
        # WOR-3766: a copy of the thruster 19 mm down in a hole of the Shiv's hull was a pale
        # plate in the plane of the hull. The rest of the sheet keeps the relief in its paint.
        expected = ["relief_decal", "relief_decal__host_relief_paint_blue"]
        for case in ("deep", "face_without_area"):
            with self.subTest(case):
                self.assertEqual(self.report["hole"][case], [expected] * 2)

    def test_a_sheet_over_a_part_level_with_the_paint_takes_its_clone(self) -> None:
        # WOR-2594: a frame in a hole, level with the paint, is cut and copied.
        # WOR-3766: so is a deep part of the ship itself (the damage mesh under the Galaxy's hull).
        clones = ["relief_decal__host_relief_matte_grey", "relief_decal__host_relief_paint_blue"]
        for case in ("level", "inside_the_largest_lift", "deep_part_of_the_ship"):
            with self.subTest(case):
                self.assertEqual(self.report["hole"][case], [clones] * 2)

    def test_a_hole_too_narrow_to_be_the_host_leaves_the_clone_of_the_paint(self) -> None:
        # After the cut at the part's border, the centre of the strip lies on the paint: the sheet
        # never takes the part's material (the fault of WOR-3766), with or without the hole rule.
        self.assertEqual(self.report["hole"]["narrow"], [["relief_decal__host_relief_paint_blue"]] * 2)

    def test_a_sheet_that_floats_over_one_closed_part_takes_its_clone(self) -> None:
        # WOR-3766: the hull of the Galaxy curves away to 14 mm under a latch sheet. It is closed
        # there: without the clone the slots of the latch were black.
        clone = ["relief_decal__host_relief_matte_grey"]
        self.assertEqual(self.report["hole"]["floats_over_one_part"], [clone] * 2)
        # A trim of its own object under one end does not turn the closed hull into a hole. (The
        # sheet is cut only at the border of the other object, so its end copies the hull too.)
        self.assertEqual(self.report["hole"]["floats_beside_a_trim"], [clone] * 2)

    def test_a_sheet_that_closes_no_hole_does_not_change(self) -> None:
        for case in ("clear_relief_over_it", "all_deep"):
            with self.subTest(case):
                for names in self.report["hole"][case]:
                    self.assertNotIn("relief_decal", names)


if __name__ == "__main__":
    unittest.main()
