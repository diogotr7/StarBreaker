"""The engine's auto exposure for a linear render (``starbreaker_addon/runtime/auto_exposure.py``)."""

from __future__ import annotations

import dataclasses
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

    def flat(self, log_lum: float) -> np.ndarray:
        return np.full((9, 16, 3), 2.0**log_lum)

    def centre(self, log_lum: float) -> float:
        return self.ae.bucket_log_lum(int(self.ae.log_lum_to_bucket(np.array([log_lum]))[0]))

    def test_default_params_are_the_engine_cvar_defaults_of_game_5_0(self) -> None:
        # r_ExposureCompensationEV0/4/8/12/16 = -4, -3, -1, -0.5, 0.5 (StarCitizen.exe 5.0.205,
        # WOR-5003). The frames of 5.0 hold the slopes and intercepts of those points.
        params = self.ae.ExposureParams()
        for ev, comp in ((0.0, -4.0), (4.0, -3.0), (8.0, -1.0), (12.0, -0.5), (16.0, 0.5)):
            self.assertAlmostEqual(self.ae.ev_compensation(ev, params), comp)
        self.assertEqual(params.slopes, (0.25, 0.5, 0.125, 0.25))
        self.assertEqual(params.intercepts, (-4.0, -5.0, -2.0, -3.5))
        self.assertEqual((params.discard_dark, params.discard_bright), (0.01, 0.01))
        self.assertEqual((params.dynamic_range, params.incident_blend), (10.0, 0.5))
        self.assertEqual((params.min_exposure, params.max_exposure), (1e-4, 20.0))

    def test_the_meter_reads_one_stop_above_the_picture(self) -> None:
        # Mode 3 limits the metered value to logLumAvg + 2 x IncidentBlendAmt (0.5).
        result = self.ae.auto_exposure(self.flat(-8.0), fov_deg=60.0)
        centre = self.centre(-8.0)
        self.assertAlmostEqual(result.log_lum_avg, centre)
        self.assertAlmostEqual(result.log_lum_metered, centre + 1.0)
        ev = centre + 1.0 + 3.0 + math.log2(1000.0)  # between 4 and 8
        self.assertAlmostEqual(result.ev, ev)
        self.assertAlmostEqual(result.exposure, 0.18 / 2.0 ** (centre + 1.0 - (0.5 * ev - 5.0)))

    def test_the_light_on_the_ground_is_half_of_the_meter(self) -> None:
        # Mode 3: clamp(mix(avg, incident, 0.5), avg - 1.5, avg + 1), incident = log2(0.18 x light).
        centre = self.centre(-2.0)
        for above, moved in ((0.0, 0.0), (1.0, 0.5), (-2.0, -1.0), (5.0, 1.0), (-9.0, -1.5)):
            light = 2.0 ** (centre + above) / 0.18
            result = self.ae.auto_exposure(self.flat(-2.0), fov_deg=60.0, light_on_ground=light)
            self.assertAlmostEqual(result.log_lum_avg, centre)
            self.assertAlmostEqual(result.log_lum_metered, centre + moved)

    def test_the_rule_gives_the_exposure_of_the_planet_frames_of_5_0(self) -> None:
        # The stored ExposureState: logLumAvg, logLumIncident, log2 of the luminance that it aims at (WOR-5018).
        frames = {
            "Daymar, ground": (-2.29915, -3.45077, -2.13655),
            "microTech, ground": (-1.72794, -3.77707, -2.02917),
            "Nyx I, ground": (0.79281, 1.05371, 0.95102),
            "Crusader, space": (-5.65238, -3.00777, -3.69156),
            "Hurston, space": (-7.27711, -3.21993, -4.62145),
        }
        for name, (avg, incident, target) in frames.items():
            with self.subTest(frame=name):
                metered = self.ae.metered_log_lum(avg, self.ae.ExposureParams(), 2.0**incident / 0.18)
                ev = metered + self.ae.LOG2_LUMINANCE_TO_EV + self.ae.LOG2_HDR_LUMINANCE_SCALE
                comp = self.ae.ev_compensation(ev, self.ae.ExposureParams())
                self.assertAlmostEqual(metered - comp, target, delta=0.0001)

    def test_the_4_10_compare_meter_does_not_take_the_light_on_the_ground(self) -> None:
        params = self.ae.COMPARE_4_10_PARAMS
        plain, lit = (self.ae.auto_exposure(self.flat(-2.0), 60.0, params, light) for light in (None, 9.0))
        self.assertEqual(plain, lit)

    def test_only_light_within_ten_stops_of_the_brightest_counts(self) -> None:
        # ExposureAdaptationCS drops the buckets below floor((max - range + 14) / 30 x 256).
        rgb = np.full((10, 10, 3), 2.0**-2)
        rgb[:5] = 2.0**-13
        result = self.ae.auto_exposure(rgb, fov_deg=60.0)
        self.assertAlmostEqual(result.log_lum_avg, self.centre(-2.0))
        rgb[:5] = 2.0**-11  # nine stops: counts
        self.assertLess(self.ae.auto_exposure(rgb, fov_deg=60.0).log_lum_avg, -6.0)

    def test_the_range_starts_at_the_brightest_light_after_the_discard(self) -> None:
        # One very bright pixel is under 1 % of the frame: it does not set the range.
        rgb = np.full((40, 40, 3), 2.0**-8)
        rgb[20, 20] = 2.0**10
        result = self.ae.auto_exposure(rgb, fov_deg=60.0)
        self.assertAlmostEqual(result.log_lum_avg, self.centre(-8.0))

    def test_exposure_has_the_engine_limits(self) -> None:
        dark = self.ae.auto_exposure(self.flat(-13.0), fov_deg=60.0)
        self.assertEqual(dark.exposure, 20.0)
        self.assertGreater(dark.unclamped_exposure, 20.0)

    def test_the_4_10_compare_params_keep_the_old_meter(self) -> None:
        # The kept game pictures are of 4.10: the compare tools meter as before WOR-5008.
        params = self.ae.COMPARE_4_10_PARAMS
        for ev, comp in ((0.0, -4.5), (4.0, -3.7), (8.0, -1.0), (12.0, 0.5), (16.0, 2.0)):
            self.assertAlmostEqual(self.ae.ev_compensation(ev, params), comp)
        rgb = np.full((10, 10, 3), 2.0**-2)
        rgb[:5] = 2.0**-13
        weights = self.ae.pixel_solid_angle(10, 10, 60.0)
        result = self.ae.auto_exposure(rgb, fov_deg=60.0, params=params)
        self.assertAlmostEqual(weights[:5].sum(), weights[5:].sum())
        self.assertAlmostEqual(result.log_lum_metered, 0.5 * (self.centre(-2.0) + self.centre(-13.0)))
        self.assertEqual(result.log_lum_avg, result.log_lum_metered)
        self.assertEqual(result.exposure, result.unclamped_exposure)
        self.assertGreater(self.ae.auto_exposure(self.flat(-13.0), 60.0, params).exposure, 20.0)

    def test_metering_is_a_solid_angle_weighted_log_mean(self) -> None:
        # Half the frame 4 stops brighter than the other half: the metered value is the
        # weighted mean of the two bucket centres, with the solid angle of each pixel.
        h, w = 8, 16
        rgb = np.empty((h, w, 3))
        rgb[:, : w // 2] = 2.0**-6
        rgb[:, w // 2 :] = 2.0**-2
        result = self.ae.auto_exposure(rgb, fov_deg=90.0, params=self.ae.NEUTRAL_PARAMS)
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
        comp = self.ae.auto_exposure(rgb, fov_deg=60.0, params=dataclasses.replace(self.ae.NEUTRAL_PARAMS, intercepts=(1.0,) * 4))
        self.assertAlmostEqual(comp.exposure / plain.exposure, 2.0)

    def test_discard_drops_the_darkest_and_brightest_weight(self) -> None:
        rgb = np.full((10, 10, 3), 2.0**-4)
        rgb[0, :] = 0.0  # a black row (bucket 0) drags the mean down unless discarded
        weights = self.ae.pixel_solid_angle(10, 10, 60.0)
        kept = self.ae.auto_exposure(rgb, fov_deg=60.0, params=self.ae.NEUTRAL_PARAMS)
        dropped = self.ae.auto_exposure(rgb, fov_deg=60.0, params=dataclasses.replace(
            self.ae.NEUTRAL_PARAMS, discard_dark=float(weights[0].sum() / weights.sum())))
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
        result = self.ae.auto_exposure(rgb, fov_deg=60.0, params=self.ae.ExposureParams(max_exposure=50.0))
        self.assertEqual(result.exposure, 50.0)
        self.assertGreater(result.unclamped_exposure, 50.0)


if __name__ == "__main__":
    unittest.main()
