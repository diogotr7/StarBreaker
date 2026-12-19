"""Compare tool on synthetic images (arbitrary test colours, not game values)."""
import json
import tempfile
import unittest
from pathlib import Path

import numpy as np
from PIL import Image

from scripts.shader_compare.compare import compare, linear_to_lab, srgb_to_linear

# Synthetic test colours (8-bit sRGB), deliberately arbitrary.
PAINT_A = (200, 40, 40)
PAINT_B = (30, 60, 180)
WALL = (128, 128, 128)


def scene(scale=1.0):
    """A 3-patch image; ``scale`` multiplies the LINEAR light (a dimmer lamp)."""
    img = np.zeros((60, 90, 3))
    for i, c in enumerate((PAINT_A, PAINT_B, WALL)):
        img[:, i * 30:(i + 1) * 30] = c
    lin = srgb_to_linear(img / 255.0) * scale
    srgb = np.where(lin <= 0.0031308, lin * 12.92, 1.055 * lin ** (1 / 2.4) - 0.055)
    return np.round(np.clip(srgb, 0, 1) * 255).astype(np.uint8)


PATCHES = {"patches": [{"name": "a", "game": [5, 5, 20, 50]},
                       {"name": "b", "game": [35, 5, 20, 50]},
                       {"name": "wall", "game": [65, 5, 20, 50]}],
           "ratios": [["a", "b"], ["a", "wall"]]}


class CompareTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.dir = Path(tmp.name)
        (self.dir / "patches.json").write_text(json.dumps(PATCHES))

    def write(self, name, arr):
        Image.fromarray(arr).save(self.dir / name)
        return self.dir / name

    def test_same_image_is_zero_difference(self):
        g = self.write("g.png", scene())
        b = self.write("b.png", scene())
        r = compare(g, b, self.dir / "out", patches=self.dir / "patches.json")
        self.assertEqual(r["pixels"]["max_abs_diff_8bit"], 0.0)
        self.assertEqual(r["pixels"]["mean_abs_diff_8bit"], 0.0)
        for p in r["patches"].values():
            self.assertEqual(p["delta_e76"], 0.0)
        for q in r["ratios"]:
            self.assertEqual(q["ratio_error_pct_rgbl"], [0.0] * 4)
        for f in ("side_by_side.png", "difference.png", "report.json", "report.md"):
            self.assertTrue((self.dir / "out" / f).exists(), f)

    def test_ratios_cancel_a_light_level_change(self):
        g = self.write("g.png", scene())
        b = self.write("b.png", scene(scale=0.5))
        r = compare(g, b, self.dir / "out", patches=self.dir / "patches.json")
        self.assertGreater(r["pixels"]["mean_abs_diff_8bit"], 20)
        self.assertGreater(r["patches"]["a"]["delta_e76"], 10)
        np.testing.assert_allclose(r["patches"]["a"]["blender_over_game"], [0.5] * 3, atol=0.02)
        for q in r["ratios"]:  # 8-bit rounding only
            self.assertLess(max(abs(v) for v in q["ratio_error_pct_rgbl"]), 3.0, q)

    def test_ratio_shows_a_wrong_paint(self):
        g = scene()
        b = scene()
        b[:, :30] = (200, 80, 40)  # paint A has a different green in 'Blender'
        r = compare(self.write("g.png", g), self.write("b.png", b), self.dir / "out",
                    patches=self.dir / "patches.json")
        a_b = r["ratios"][0]
        self.assertGreater(a_b["ratio_error_pct_rgbl"][1], 100)  # green
        self.assertAlmostEqual(a_b["ratio_error_pct_rgbl"][0], 0.0, places=6)  # red unchanged

    def test_ratio_over_a_black_patch_is_undefined(self):
        # A patch that renders black (a rig plane no light reaches) has no ratio:
        # report n/a, not a division by a tiny floor (WOR-1325 printed +73198 %).
        g = scene()
        b = scene()
        b[:, 60:] = 0
        r = compare(self.write("g.png", g), self.write("b.png", b), self.dir / "out",
                    patches=self.dir / "patches.json")
        a_wall = r["ratios"][1]
        self.assertEqual(a_wall["blender_ratio_rgbl"], [None] * 4)
        self.assertEqual(a_wall["ratio_error_pct_rgbl"], [None] * 4)
        md = (self.dir / "out" / "report.md").read_text()
        self.assertIn("| a / wall |", md)
        self.assertIn("n/a", md)

    def test_mask_leaves_out_pixels(self):
        g = scene()
        b = scene()
        b[20:40, 5:25] = (255, 255, 255)  # a 'rider' in the Blender image only
        mask = np.zeros(g.shape[:2], np.uint8)
        mask[20:40, 5:25] = 255
        gp, bp = self.write("g.png", g), self.write("b.png", b)
        unmasked = compare(gp, bp, self.dir / "o1", patches=self.dir / "patches.json")
        self.assertGreater(unmasked["pixels"]["max_abs_diff_8bit"], 0)
        masked = compare(gp, bp, self.dir / "o2", patches=self.dir / "patches.json",
                         mask_blender=self.write("m.png", mask))
        self.assertEqual(masked["pixels"]["max_abs_diff_8bit"], 0.0)
        self.assertEqual(masked["patches"]["a"]["delta_e76"], 0.0)
        self.assertEqual(masked["pixels"]["kept_pixels"], 60 * 90 - 400)

    def test_exclude_bright_drops_clipped_highlights(self):
        g = scene()
        b = scene()
        b[0:10, 0:10] = 255
        r = compare(self.write("g.png", g), self.write("b.png", b), self.dir / "out", exclude_bright=0.98)
        self.assertEqual(r["pixels"]["max_abs_diff_8bit"], 0.0)

    def test_patches_mode_uses_separate_rectangles_and_sizes(self):
        g = scene()
        b = np.zeros((40, 50, 3), np.uint8)
        b[:, :25] = PAINT_A
        b[:, 25:] = WALL
        spec = {"patches": [{"name": "a", "game": [5, 5, 20, 50], "blender": [2, 2, 20, 30]},
                            {"name": "wall", "game": [65, 5, 20, 50], "blender": [28, 2, 20, 30]}],
                "ratios": [["a", "wall"]]}
        (self.dir / "p2.json").write_text(json.dumps(spec))
        r = compare(self.write("g.png", g), self.write("b.png", b), self.dir / "out", mode="patches",
                    patches=self.dir / "p2.json")
        self.assertNotIn("pixels", r)
        self.assertEqual(r["patches"]["a"]["delta_e76"], 0.0)
        self.assertEqual(r["ratios"][0]["ratio_error_pct_rgbl"], [0.0] * 4)

    def test_side_mode_writes_only_the_side_by_side(self):
        r = compare(self.write("g.png", scene()), self.write("b.png", scene()[:30]), self.dir / "out", mode="side")
        self.assertEqual(set(r), {"mode", "game", "blender"})
        with Image.open(self.dir / "out" / "side_by_side.png") as im:
            self.assertEqual(im.size, (180, 60))

    def test_aligned_mode_refuses_different_sizes(self):
        with self.assertRaises(SystemExit):
            compare(self.write("g.png", scene()), self.write("b.png", scene()[:30]), self.dir / "out")

    def test_lab_white_and_black(self):
        np.testing.assert_allclose(linear_to_lab(np.array([1.0, 1.0, 1.0])), [100, 0, 0], atol=0.05)
        np.testing.assert_allclose(linear_to_lab(np.array([0.0, 0.0, 0.0])), [0, 0, 0], atol=1e-9)


if __name__ == "__main__":
    unittest.main()
