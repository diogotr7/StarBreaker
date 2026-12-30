"""``scripts/ready_file_check.py`` passes two saves of one scene and catches each fault (WOR-3212).

Runs headless Blender (skipped when it is not installed; ``BLENDER_BIN`` names the program).
The scenes and the faults are in ``ready_file_check_blender_probe.py``.
"""

from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

TESTS = Path(__file__).resolve().parent
TOOL = TESTS.parent / "scripts" / "ready_file_check.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")

# Fault -> where the difference must be reported.
EXPECTED = {
    "swapped_slot": "objects/hull/slots/0/material",
    "cut_output": "links/Material Output [Surface]",
    "missing_image": "files/0",
    "face_slot": "faces_per_slot",
    "swapped_faces": "shape/face_slots",
    "group_value": "inputs/Socket_1/4",
    "group_link": "links/Emission [Color]",
    "colour_space": "colour_space",
    "alpha_mode": "alpha_mode",
    "slot_link": "objects/hull/slots/0/link",
    "unbuilt_slot": "nodes/",
    "ray_visibility": "objects/hull/settings/visible_diffuse",
    "lamp_shadow": "settings/use_shadow",
    "lamp_receivers": "light_linking/receiver",
    "game_match": "custom/starbreaker_game_match",
    "bounce_depth": "cycles/transparent_max_bounces",
    "driver": "objects/hull/drivers",
    "driver_space": "drivers/0/variables/1/targets/0/transform_space",
    "driver_fallback": "drivers/0/variables/0/targets/0/use_fallback_value",
    "driver_fallback_value": "drivers/0/variables/0/targets/0/fallback_value",
    "driver_context": "drivers/0/variables/0/targets/0/context_property",
    "driver_curve": "drivers/0/curve/modifiers",
    "driver_loop": "<Metal>/tree",
    "display_type": "objects/hull/settings/display_type",
    "hidden_object": "objects/hull/hidden_in",
    "hidden_render": "collections/SB Area room/settings/hide_render",
    "hidden_viewport": "collections/SB Area room/settings/hide_viewport",
    "excluded": "layers/ViewLayer/children/SB Area room/exclude",
    "moved_collection": "collections/Ship/children",
    "render_engine": "scenes/Scene/engine",
    "frame_rate": "scenes/Scene/frame_rate/fps",
    "frame_rate_base": "scenes/Scene/frame_rate/fps_base",
    "denoising_passes": "scenes/Scene/layer_cycles/ViewLayer/denoising_store_passes",
    "no_room": "objects/lamp/custom/starbreaker_area_light_room",
    "no_skybox": "scenes/Scene/world",
    "no_projected_decal": "objects/decal",
    "exposure": "view/exposure",
    "leftover": "unused/materials/Old paint",
    "flipped_face": "attributes/.corner_vert",
    "moved_uv": "attributes/UVMap",
    "lost_weights": "objects/hull/vertex_groups/Lift",
    "changed_weight": "objects/hull/vertex_groups/Edge",
    "renamed_group": "objects/hull/vertex_groups/Other",
    "wrong_palette": "nodes/STARBREAKER_PALETTE_<palette outside>",
    "modifier_setting": "objects/hull/modifiers/0/strength",
    "modifier_input": "objects/hull/modifiers/1/",
    # A paint swap (WOR-3618). The old glow copy differs only in a value two groups deep.
    "old_glow_copy": "<Glow Colour>/nodes/Emission/inputs/Color/4",
    "paint_hides": "objects/glow/settings/hide_render",
    "lamp_blockers": "light_linking/blocker",
    "paint_registry": "custom/starbreaker_paint_registry/1",
    "paint_row": "custom/starbreaker_paint_slots_1/1",
    "object_name": "objects/hull.001",
}


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class ReadyFileCheckBlenderTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        directory = tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR"))
        cls.addClassCleanup(directory.cleanup)
        cls.folder = Path(directory.name)
        run = subprocess.run(
            [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1",
             "--python", str(TESTS / "ready_file_check_blender_probe.py"), "--", str(cls.folder)],
            capture_output=True, text=True, timeout=300,
        )
        if run.returncode:
            raise AssertionError(run.stdout[-3000:] + run.stderr[-3000:])
        with ThreadPoolExecutor(5) as pool:
            cls.results = dict(zip(("again", *EXPECTED), pool.map(cls.check, ("again", *EXPECTED))))

    @classmethod
    def check(cls, name: str, *options: str) -> tuple[int, str, dict]:
        report = cls.folder / f"{name}.json"
        run = subprocess.run(
            [sys.executable, str(TOOL), str(cls.folder / "base.blend"), str(cls.folder / f"{name}.blend"),
             "--blender", BLENDER, "--report", str(report), *options],
            capture_output=True, text=True, timeout=300,
        )
        return run.returncode, run.stdout + run.stderr, json.loads(report.read_text()) if report.is_file() else {}

    def test_a_saved_snapshot_answers_like_the_file(self) -> None:
        saved = self.folder / "saved.json.gz"
        run = subprocess.run([sys.executable, str(TOOL), str(self.folder / "base.blend"), "--save", str(saved), "--blender", BLENDER],
                             capture_output=True, text=True, timeout=300)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
        for name in ("again", "group_value", "swapped_slot", "missing_image"):
            with self.subTest(file=name):
                report = self.folder / f"saved-{name}.json"
                code = subprocess.run([sys.executable, str(TOOL), str(saved), str(self.folder / f"{name}.blend"), "--blender", BLENDER,
                                       "--report", str(report)], capture_output=True, text=True, timeout=300).returncode
                self.assertEqual((code, json.loads(report.read_text())["differences"]), (self.results[name][0], self.results[name][2]["differences"]))

    def test_every_fault_of_the_probe_has_an_expectation(self) -> None:
        self.assertEqual(set((self.folder / "faults.txt").read_text().split()), set(EXPECTED))

    def test_two_saves_of_one_scene_are_the_same(self) -> None:
        code, output, _ = self.results["again"]
        self.assertEqual(code, 0, output)
        self.assertIn("SAME: 0 differences, 0 problems", output)

    def test_each_fault_is_caught_where_it_is(self) -> None:
        for name, where in EXPECTED.items():
            with self.subTest(fault=name):
                code, output, report = self.results[name]
                self.assertEqual(code, 1, output)
                self.assertTrue(any(where in row["where"] for row in report["differences"]), output)

    def test_a_broken_file_fails_against_itself(self) -> None:
        for name, problem in (("missing_image", "file is missing"), ("cut_output", "no linked output"),
                              ("unbuilt_slot", "not built yet")):
            with self.subTest(fault=name):
                self.assertTrue(any(problem in row for row in self.results[name][2]["problems"]["B"]))

    def test_a_required_feature_must_be_there(self) -> None:
        code, output, _ = self.check("again", "--require", "lamps,fog")
        self.assertEqual(code, 1, output)
        self.assertIn("required feature 'fog' is not in the file", output)
        self.assertNotIn("required feature 'lamps'", output)

    def test_a_scene_without_its_room_skybox_or_decal_is_not_a_pass(self) -> None:
        names = "rooms,skybox,projected_decals"
        code, output, _ = self.check("again", "--require", names)
        self.assertEqual(code, 0, output)
        for fault, feature in (("no_room", "rooms"), ("no_skybox", "skybox"), ("no_projected_decal", "projected_decals")):
            with self.subTest(fault=fault):
                _, output, report = self.check(fault, "--require", names)
                self.assertEqual(report["problems"], {"A": [], "B": [f"required feature {feature!r} is not in the file"]}, output)

    def test_an_unreadable_file_is_not_a_pass(self) -> None:
        (self.folder / "junk.blend").write_bytes(b"not a blend file")
        for name in ("junk", "absent"):
            code, output, _ = self.check(name)
            self.assertEqual(code, 2, output)


if __name__ == "__main__":
    unittest.main()
