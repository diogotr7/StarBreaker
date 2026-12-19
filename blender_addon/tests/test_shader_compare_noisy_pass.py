"""Compare scores read the noisy pass, not the denoised picture (the owner's decision, WOR-1991).

The denoiser can remove light that arrives as a few bright samples (Hyun cockpit ceiling: noisy
1.36 of the game, denoised 0.20). ``render_shots.py`` saves ``<name>.noisy.exr``;
``exposure_fit.py --exr`` must score on it and stop on a report that has none.
"""

from __future__ import annotations

import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
from test_shader_compare_game_tonemap import np  # noqa: E402  (the real numpy, past the stubs)

ADDON = Path(__file__).resolve().parents[1]


@unittest.skipIf(np is None, "needs numpy")
class NoisyPassScoreTests(unittest.TestCase):
    def setUp(self) -> None:
        loaded = sys.modules.get("numpy")
        sys.modules["numpy"] = np
        paths = [str(ADDON / "scripts" / "shader_compare"), str(ADDON / "starbreaker_addon" / "runtime")]
        try:
            with mock.patch.object(sys, "path", [*paths, *sys.path]):
                for name in ("exposure_fit", "game_meter", "auto_exposure"):
                    sys.modules.pop(name, None)
                import exposure_fit
        finally:
            if loaded is not None:
                sys.modules["numpy"] = loaded
        self.fit = exposure_fit
        self.dir = Path(tempfile.mkdtemp())

    def shots(self, shot: dict) -> Path:
        report = self.dir / "render_report.json"
        report.write_text(json.dumps({"shots": [{"shot": "a", "metering": {"ev": 1.0, "log_lum_metered": -2.0},
                                                 **shot}]}))
        (self.dir / "a.json").write_text(json.dumps({"fov_deg": 60.0}))
        spec = self.dir / "shots.json"
        spec.write_text(json.dumps({"a": {"report": str(report), "camera": str(self.dir / "a.json"),
                                          "game": str(self.dir / "a.png")}}))
        return spec

    def run_exr_check(self, spec: Path) -> list[Path]:
        read = []

        def fake_read(path):
            read.append(path)
            return np.ones((4, 4))

        with mock.patch.object(self.fit, "implied_ev_compensation", return_value={"ev_compensation": 0.0}), \
                mock.patch.object(self.fit, "load_png", return_value=np.ones((4, 4, 3))), \
                mock.patch.object(self.fit, "display_linear", side_effect=lambda x: x), \
                mock.patch.object(self.fit, "read_exr_luminance", side_effect=fake_read), \
                mock.patch.object(self.fit, "fit", return_value={"slope": 0.0, "intercept": 0.0, "constant": 1.0}), \
                mock.patch.object(sys, "argv", ["exposure_fit.py", str(spec), "--exr"]), \
                mock.patch("builtins.print"):
            self.fit.main()
        return read

    def test_the_check_reads_the_noisy_pass(self) -> None:
        spec = self.shots({"exr": "a.exr", "noisy_exr": "a.noisy.exr"})
        self.assertEqual(self.run_exr_check(spec), [self.dir / "a.noisy.exr"])

    def test_a_report_without_the_noisy_pass_stops(self) -> None:
        spec = self.shots({"exr": "a.exr"})
        with self.assertRaises(SystemExit) as stop:
            self.run_exr_check(spec)
        self.assertIn("render them again", str(stop.exception.code))


if __name__ == "__main__":
    unittest.main()
