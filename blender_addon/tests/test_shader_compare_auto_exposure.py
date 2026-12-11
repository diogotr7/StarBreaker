"""The engine's auto exposure for a linear render (``starbreaker_addon/runtime/auto_exposure.py``)."""

from __future__ import annotations

import math
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from test_shader_compare_game_tonemap import np  # noqa: E402  (the real numpy, past the stubs)

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "starbreaker_addon" / "runtime"))  # bpy-free module


@unittest.skipIf(np is None, "needs numpy")
class AutoExposureTests(unittest.TestCase):
    def setUp(self) -> None:
        loaded = sys.modules.get("numpy")
        sys.modules["numpy"] = np  # auto_exposure must bind the real numpy
        sys.modules.pop("auto_exposure", None)
        try:
            import auto_exposure
        finally:
            if loaded is not None:
                sys.modules["numpy"] = loaded
        self.ae = auto_exposure

    def test_bucket_centres_match_the_histogram_include(self) -> None:
        # Histogram.BucketIDToLogLum: LOG_MIN + (id + 0.5) / 256 * 30
        self.assertAlmostEqual(self.ae.bucket_log_lum(0), -14 + 0.5 * 30 / 256)
        self.assertAlmostEqual(self.ae.bucket_log_lum(255), -14 + 255.5 * 30 / 256)
        self.assertEqual(self.ae.log_lum_to_bucket(np.array([-40.0, 16.0, 0.0])).tolist(), [0, 255, 119])

    def test_uniform_grey_meters_to_middle_grey(self) -> None:
        # A flat field: the metered log luminance is its bucket centre, and with no EV
        # compensation the exposure brings that centre to 0.18.
        rgb = np.full((9, 16, 3), 0.02)
        result = self.ae.auto_exposure(rgb, fov_deg=60.0, params=self.ae.NEUTRAL_PARAMS)
        centre = self.ae.bucket_log_lum(int(self.ae.log_lum_to_bucket(np.array([math.log2(0.02)]))[0]))
        self.assertAlmostEqual(result.log_lum_metered, centre)
        self.assertAlmostEqual(result.exposure, 0.18 / 2.0**centre)
        self.assertAlmostEqual(result.ev, centre + 3 + math.log2(1000.0))

    def test_default_params_are_the_engine_cvar_defaults(self) -> None:
        # r_ExposureCompensationEV0/4/8/12/16 = -4.5, -3.7, -1, 0.5, 2 and
        # r_ExposureDiscardRatioDark/Bright = 0.01 (StarCitizen.exe, WOR-1525). The four
        # segments of CalculateEVCompensation join those points.
        params = self.ae.ExposureParams()
        for ev, comp in ((0.0, -4.5), (4.0, -3.7), (8.0, -1.0), (12.0, 0.5), (16.0, 2.0)):
            self.assertAlmostEqual(self.ae.ev_compensation(ev, params), comp)
        self.assertAlmostEqual(self.ae.ev_compensation(2.0, params), -4.1)
        self.assertAlmostEqual(self.ae.ev_compensation(6.0, params), -2.35)
        self.assertEqual((params.discard_dark, params.discard_bright), (0.01, 0.01))
        # A flat field at EV 6 is exposed 2.35 stops under middle grey.
        rgb = np.full((9, 16, 3), 2.0 ** (6.0 - 3.0 - math.log2(1000.0)))
        result = self.ae.auto_exposure(rgb, fov_deg=60.0)
        self.assertAlmostEqual(result.ev_compensation, self.ae.ev_compensation(result.ev, params))
        self.assertAlmostEqual(result.exposure, 0.18 / 2.0 ** (result.log_lum_metered - result.ev_compensation))

    def test_metering_is_a_solid_angle_weighted_log_mean(self) -> None:
        # Half the frame 4 stops brighter than the other half: the metered value is the
        # weighted mean of the two bucket centres, with the solid angle of each pixel.
        h, w = 8, 16
        rgb = np.empty((h, w, 3))
        rgb[:, : w // 2] = 2.0**-6
        rgb[:, w // 2 :] = 2.0**-2
        result = self.ae.auto_exposure(rgb, fov_deg=90.0)
        weights = self.ae.pixel_solid_angle(w, h, 90.0)
        left = self.ae.bucket_log_lum(int(self.ae.log_lum_to_bucket(np.array([-6.0]))[0]))
        right = self.ae.bucket_log_lum(int(self.ae.log_lum_to_bucket(np.array([-2.0]))[0]))
        expect = (left * weights[:, : w // 2].sum() + right * weights[:, w // 2 :].sum()) / weights.sum()
        self.assertAlmostEqual(result.log_lum_metered, expect)

    def test_pixel_solid_angle_falls_off_at_the_edges(self) -> None:
        weights = self.ae.pixel_solid_angle(64, 36, 90.0)
        self.assertGreater(weights[18, 32], weights[0, 0])
        # The frame of a 90° x 90° pinhole covers 2π/3 steradians.
        self.assertAlmostEqual(self.ae.pixel_solid_angle(256, 256, 90.0).sum(), 2.0 * math.pi / 3.0, places=3)

    def test_ev_compensation_is_piecewise_in_ev(self) -> None:
        params = self.ae.ExposureParams(slopes=(0.0, 0.5, 0.0, 0.0), intercepts=(0.0, -2.0, 1.0, 1.0))
        self.assertEqual(self.ae.ev_compensation(3.0, params), 0.0)
        self.assertEqual(self.ae.ev_compensation(6.0, params), 1.0)
        self.assertEqual(self.ae.ev_compensation(12.0, params), 1.0)
        # A positive compensation raises the exposure by that many stops.
        rgb = np.full((4, 4, 3), 2.0**-4)
        plain = self.ae.auto_exposure(rgb, fov_deg=60.0, params=self.ae.NEUTRAL_PARAMS)
        comp = self.ae.auto_exposure(rgb, fov_deg=60.0, params=self.ae.ExposureParams(intercepts=(1.0,) * 4, slopes=(0.0,) * 4))
        self.assertAlmostEqual(comp.exposure / plain.exposure, 2.0)

    def test_discard_drops_the_darkest_and_brightest_weight(self) -> None:
        rgb = np.full((10, 10, 3), 2.0**-4)
        rgb[0, :] = 0.0  # a black row (bucket 0) drags the mean down unless discarded
        weights = self.ae.pixel_solid_angle(10, 10, 60.0)
        kept = self.ae.auto_exposure(rgb, fov_deg=60.0, params=self.ae.NEUTRAL_PARAMS)
        dropped = self.ae.auto_exposure(rgb, fov_deg=60.0, params=self.ae.ExposureParams(
            slopes=(0.0,) * 4, intercepts=(0.0,) * 4, discard_bright=0.0,
            discard_dark=float(weights[0].sum() / weights.sum())))
        centre = self.ae.bucket_log_lum(int(self.ae.log_lum_to_bucket(np.array([-4.0]))[0]))
        self.assertLess(kept.log_lum_metered, centre - 0.5)
        # The report says how much of the frame sits in bucket 0, so a black backdrop shows.
        self.assertAlmostEqual(kept.bucket0_fraction, float(weights[0].sum() / weights.sum()))
        self.assertEqual(self.ae.auto_exposure(rgb[1:], fov_deg=60.0).bucket0_fraction, 0.0)
        self.assertAlmostEqual(dropped.log_lum_metered, centre, places=6)

    def test_adapted_luminance_is_middle_grey_over_the_unclamped_exposure(self) -> None:
        # HistogramDebug: log2(adaptedLuminance) + evCompensation is the metered log luminance;
        # RTT_CalculateLDRExposure: exposure = 0.18 / 2^(logLum - evComp). So the settled
        # adapted luminance is 0.18 / exposure, also with a compensation (WOR-1547).
        rgb = np.full((4, 4, 3), 0.01)
        for params in (None, self.ae.ExposureParams(intercepts=(1.5,) * 4, slopes=(0.0,) * 4, max_exposure=2.0)):
            result = self.ae.auto_exposure(rgb, fov_deg=60.0, params=params)
            self.assertAlmostEqual(result.adapted_luminance, 0.18 / result.unclamped_exposure)
            self.assertAlmostEqual(result.adapted_luminance, 2.0 ** (result.log_lum_metered - result.ev_compensation))

    def test_exposure_is_clamped(self) -> None:
        rgb = np.full((4, 4, 3), 1e-6)
        result = self.ae.auto_exposure(rgb, fov_deg=60.0, params=self.ae.ExposureParams(max_exposure=100.0))
        self.assertEqual(result.exposure, 100.0)
        self.assertGreater(result.unclamped_exposure, 100.0)


if __name__ == "__main__":
    unittest.main()
