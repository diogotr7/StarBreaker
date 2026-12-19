"""The game's SDR display mapping (``scripts/shader_compare/game_tonemap.py``)."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path


def _real_numpy():
    """The real numpy, or None. Other stub tests put a fake ``numpy`` in ``sys.modules``,
    so the tests use only the functions of this module (``numpy.testing`` would resolve
    numpy through the fake)."""
    loaded = sys.modules.get("numpy")
    if loaded is not None and hasattr(loaded, "ndarray"):
        return loaded
    sys.modules.pop("numpy", None)
    try:
        import numpy
    except ImportError:  # the stub suite runs on system Python, which may have no numpy
        return None
    finally:
        if loaded is not None:
            sys.modules["numpy"] = loaded
    return numpy


np = _real_numpy()

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts" / "shader_compare"))


@unittest.skipIf(np is None, "needs numpy")
class GameTonemapTests(unittest.TestCase):
    def setUp(self) -> None:
        loaded = sys.modules.get("numpy")
        sys.modules["numpy"] = np  # game_tonemap must bind the real numpy
        sys.modules.pop("game_tonemap", None)
        try:
            import game_tonemap
        finally:
            sys.modules["numpy"] = loaded if loaded is not None else np

        self.t = game_tonemap

    def test_grey_below_the_shoulder_is_linear(self) -> None:
        for value in (0.05, 0.2, 0.45):
            out = self.t.hue_preserving_shoulder(np.array([[value, value, value]]))
            self.assertTrue(np.allclose(out, [[value] * 3], rtol=1e-6))

    def test_the_shoulder_is_continuous_and_stays_below_white(self) -> None:
        grey = np.array([[0.4999999] * 3, [0.5] * 3, [2.0] * 3, [10.0] * 3])
        out = self.t.hue_preserving_shoulder(grey)[:, 0]
        self.assertAlmostEqual(out[0], out[1], places=5)
        self.assertTrue(np.all(np.diff(out) > 0))
        self.assertLess(out[-1], 1.0)
        self.assertAlmostEqual(out[2], 0.5 + 0.5 * (1 - np.exp(-3.0)), places=6)

    def test_a_dark_colour_keeps_its_hue(self) -> None:
        out = self.t.hue_preserving_shoulder(np.array([[0.4, 0.0, 0.0]]))[0]
        self.assertAlmostEqual(out[0], 0.4, places=6)
        self.assertLess(out[1], 0.01)  # the weak desaturation towards white

    def test_bright_colours_blend_towards_white(self) -> None:
        out = self.t.hue_preserving_shoulder(np.array([[50.0, 0.0, 0.0]]))[0]
        self.assertGreater(out[1] / out[0], 0.5)

    def test_srgb_encode_matches_the_two_pieces(self) -> None:
        out = self.t.to_srgb(np.array([0.0, 0.003, 0.18, 1.0]))
        self.assertTrue(np.allclose(out, [0.0, 0.003 * 12.92, 1.055 * 0.18 ** (1 / 2.4) - 0.055, 1.0], rtol=1e-6))

    def test_exposure_scales_before_the_curve(self) -> None:
        a = self.t.display_map(np.array([[0.1, 0.1, 0.1]]), exposure=2.0)
        b = self.t.display_map(np.array([[0.2, 0.2, 0.2]]), exposure=1.0)
        self.assertTrue(np.allclose(a, b))


if __name__ == "__main__":
    unittest.main()
