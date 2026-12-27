"""Fog volume records (``runtime/fog_volume_utils.py``, manifest ``FogVolumeRecord``; WOR-1957).

Values here are synthetic (visibly arbitrary), not game data.
"""

from __future__ import annotations

import importlib
import sys
import types
import unittest
from pathlib import Path

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON_ROOT))

from starbreaker_addon.manifest import FogVolumeRecord, InteriorContainerRecord  # noqa: E402


def _load_utils():
    package = types.ModuleType("sb_fvu_runtime")
    package.__path__ = [str(ADDON_ROOT / "starbreaker_addon" / "runtime")]
    sys.modules["sb_fvu_runtime"] = package
    return importlib.import_module("sb_fvu_runtime.fog_volume_utils")


def _params(**overrides):
    params = {
        "active": True, "volumeType": 1, "size": {"x": 1.5, "y": 2.5, "z": 3.5},
        "color": {"r": 0.125, "g": 0.25, "b": 0.5}, "globalDensity": 0.375,
        "densityOffset": 7.0, "fallOffScale": 9.0, "softEdges": 0.5,
    }
    params.update(overrides)
    return params


def _record(params, **extra):
    return FogVolumeRecord.from_value({
        "name": "fog_synthetic", "entity_id": "e1", "position": [1, 2, 3], "rotation": [1, 0, 0, 0],
        "params": params, **extra})


class FogVolumeRecordTests(unittest.TestCase):
    def test_interior_reads_fog_volumes(self):
        interior = InteriorContainerRecord.from_value({"name": "i", "fog_volumes": [
            {"name": "a", "position": [1, 2, 3], "rotation": [1, 0, 0, 0], "scale": [2, 2, 2], "params": _params()}]})
        (record,) = interior.fog_volumes
        self.assertEqual(record.position, (1.0, 2.0, 3.0))
        self.assertEqual(record.scale, (2.0, 2.0, 2.0))
        self.assertEqual(record.params["globalDensity"], 0.375)

    def test_old_package_has_no_fog_volumes(self):
        self.assertEqual(InteriorContainerRecord.from_value({"name": "i"}).fog_volumes, [])

    def test_missing_scale_is_unit(self):
        self.assertEqual(_record(_params()).scale, (1.0, 1.0, 1.0))


class FogVolumeUtilsTests(unittest.TestCase):
    def setUp(self):
        self.fvu = _load_utils()

    def test_box_medium(self):
        row = self.fvu.fog_report_row(_record(_params()), "interior")
        self.assertIsNone(row["skip"])
        self.assertEqual(row["shape"], "box")
        self.assertEqual(row["size"], (1.5, 2.5, 3.5))
        self.assertEqual(row["color"], (0.125, 0.25, 0.5))
        self.assertEqual(row["density"], 0.375)
        self.assertAlmostEqual(row["medium"]["density"], 0.0375)

    def test_volume_type_zero_is_ellipsoid(self):
        self.assertEqual(self.fvu.fog_shape(_params(volumeType=0)), "ellipsoid")

    def test_engine_medium_from_record(self):
        # The host upload (InjectFogDensityCS FogVolumeInjectInfo, WOR-1957 capture):
        # globalDensity x 0.1, densityOffset x 0.001, invSoftEdgeLerp = 1 / softEdges.
        medium = self.fvu.fog_medium(_params(densityNoiseOffset=0.75))
        self.assertAlmostEqual(medium["density"], 0.0375)
        self.assertAlmostEqual(medium["offset"], 0.007)
        self.assertAlmostEqual(medium["inv_soft_edge"], 2.0)
        self.assertAlmostEqual(medium["noise_offset"], 0.75)

    def test_hard_edge_has_no_soft_edge_term(self):
        self.assertIsNone(self.fvu.fog_medium(_params(softEdges=0.0))["inv_soft_edge"])

    def test_noise_offset_is_clamped_like_the_engine(self):
        self.assertEqual(self.fvu.fog_medium(_params(densityNoiseOffset=3.0))["noise_offset"], 1.0)

    def test_soft_edge_profile_matches_engine(self):
        # Engine: box -> sphere map, 1 - |q|^2, x invSoftEdgeLerp, clamp, smoothstep.
        self.assertAlmostEqual(self.fvu.soft_edge_weight((0.0, 0.0, 0.0), "box", 1.0), 1.0)
        self.assertAlmostEqual(self.fvu.soft_edge_weight((1.0, 0.0, 0.0), "box", 1.0), 0.0)
        self.assertAlmostEqual(self.fvu.soft_edge_weight((1.0, 1.0, 1.0), "box", 1.0), 0.0)
        # The box map pulls a diagonal point in (the corner lands on the unit sphere); an
        # ellipsoid point does not move, so the box keeps more density off the axes.
        self.assertGreater(self.fvu.soft_edge_weight((0.5, 0.5, 0.0), "box", 1.0),
                           self.fvu.soft_edge_weight((0.5, 0.5, 0.0), "ellipsoid", 1.0))
        self.assertAlmostEqual(self.fvu.soft_edge_weight((0.5, 0.0, 0.0), "ellipsoid", 1.0), 0.84375)
        self.assertAlmostEqual(self.fvu.soft_edge_weight((0.9, 0.0, 0.0), "box", None), 1.0)

    def test_unmodelled_fields_are_reported(self):
        row = self.fvu.fog_report_row(_record(_params()), "interior")
        self.assertEqual(row["not_modelled"], {"fallOffScale": 9.0})

    def test_skip_reasons(self):
        cases = {
            "inactive": _params(active=False),
            "volume_type_unknown:5": _params(volumeType=5),
            "zero_size": _params(size={"x": 0.0, "y": 1.0, "z": 1.0}),
            "zero_density": _params(globalDensity=0.0),
            "density_missing": {k: v for k, v in _params().items() if k != "globalDensity"},
            "color_missing": {k: v for k, v in _params().items() if k != "color"},
            "params_missing": {},
        }
        for reason, params in cases.items():
            with self.subTest(reason):
                self.assertEqual(self.fvu.fog_skip_reason(_record(params)), reason)

    def test_fog_probe_weight_is_the_inject_falloff(self):
        # InjectInscatteringCS: w = smoothstep(sat(1.25 · sat(1 − |s|²))), zero outside the box,
        # whatever the probe's own attenuation_falloff_max (WOR-2466 capture).
        self.assertAlmostEqual(self.fvu.FOG_PROBE_FALLOFF_MAX, 0.8)
        self.assertAlmostEqual(float(self.fvu.fog_probe_weight((0.0, 0.0, 0.0))), 1.0)
        self.assertAlmostEqual(float(self.fvu.fog_probe_weight((0.5, 0.0, 0.0))), 0.98876953125)
        self.assertEqual(float(self.fvu.fog_probe_weight((1.01, 0.0, 0.0))), 0.0)

    def test_fog_ambient_modulator(self):
        # Light type 1 in InjectInscatteringCS: m = (sat(1 − |q|²) · sat(5 (1 − d/r))²)²,
        # A *= mix(1, C, m). No NdotL: the fog has no normal.
        gain = self.fvu.fog_ambient_light_gain
        self.assertEqual(list(gain((2.0, 0.5, 1.0), 4.0, 0.0)), [2.0, 0.5, 1.0])
        self.assertEqual(list(gain((2.0, 0.5, 1.0), 4.0, 4.0)), [1.0, 1.0, 1.0])
        self.assertEqual(list(gain((2.0, 0.5, 1.0), 4.0, 5.0)), [1.0, 1.0, 1.0])
        self.assertAlmostEqual(float(gain((2.0, 2.0, 2.0), 4.0, 2.0)[0]), 1.5625)
        self.assertAlmostEqual(float(gain((2.0, 2.0, 2.0), 4.0, 3.6)[0]), 1.00225625)

    def test_the_faces_of_each_volume_are_one_step_farther_out(self):
        # WOR-4181: 0.1 mm in metres, whatever the scale of the entity. The exporter's test has the same numbers.
        for number, scale, half in ((0, (1, 1, 1), (1, 1, 1)), (1, (1, 1, 1), (1, 1, 1)), (2, (2, 2, -2), (0.5, 0.5, 0.5))):
            with self.subTest(number):
                made = self.fvu.fog_half_apart(half, scale, number)
                for edge, axis in zip(made, scale):
                    self.assertAlmostEqual(edge * abs(axis), 1.0 + 1e-4 * number, places=12)

    def test_zero_entity_scale_is_skipped(self):
        self.assertEqual(self.fvu.fog_skip_reason(_record(_params(), scale=[1, 0, 1])), "zero_size")


if __name__ == "__main__":
    unittest.main()
