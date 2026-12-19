"""The shot camera file of the shader-compare scene (``scripts/shader_compare/camera_spec.py``)."""

from __future__ import annotations

import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts" / "shader_compare"))

from camera_spec import load_camera, parse_camera  # noqa: E402

# Written by the camera solve's own ``Camera.save`` (``scripts/shader_compare/camera.py``,
# WOR-1321 at fa1264b78) for a synthetic camera: look_at([12, -30, 4] -> [0, 0, 2]), 62 deg.
SOLVE_OUTPUT = {
    "location": [12.0, -30.0, 4.0],
    "rotation_euler": [1.5089767524332576, 0.0, 0.3805063771123649],
    "fov_deg": 62.0,
    "width": 1920,
    "height": 1080,
    "extra": {},
    "vertical_fov_deg": 37.348871132003914,
    "convention": "blender camera, XYZ euler radians, horizontal fov, sensor_fit HORIZONTAL",
}


class CameraSpecTests(unittest.TestCase):
    def test_the_solve_output_loads_and_the_file_name_names_the_shot(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "shot_2.json"
            path.write_text(json.dumps(SOLVE_OUTPUT))
            cam = load_camera(path)
        self.assertEqual(cam.name, "shot_2")
        self.assertEqual(cam.location, (12.0, -30.0, 4.0))
        self.assertEqual(cam.rotation_euler, tuple(SOLVE_OUTPUT["rotation_euler"]))
        self.assertEqual((cam.fov_deg, cam.width, cam.height), (62.0, 1920, 1080))

    def test_bad_values_are_refused(self) -> None:
        for bad in ({"fov_deg": 180.0}, {"location": [1, 2]}, {"width": 0}):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                parse_camera("1", dict(SOLVE_OUTPUT, **bad))

    def test_a_missing_key_is_refused(self) -> None:
        raw = dict(SOLVE_OUTPUT)
        del raw["rotation_euler"]
        with self.assertRaises(ValueError):
            parse_camera("1", raw)

    def test_another_convention_is_refused(self) -> None:
        with self.assertRaises(ValueError):
            parse_camera("1", dict(SOLVE_OUTPUT, convention="vertical fov"))


if __name__ == "__main__":
    unittest.main()
