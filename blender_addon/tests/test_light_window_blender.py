"""The Cycles light window (WOR-1361), rendered in Blender.

Runs ``light_window_blender_probe.py`` (skipped when Blender is not installed;
``BLENDER_BIN`` names the program) on the add-on's window and, when
``SB_LIGHT_WINDOW_PROBE_BLEND`` names a ``scene.blend`` written by the Rust test
``scene_blend_lamp_writes_the_window_into_the_emission_strength``, on the
exporter's. ``--big-bulb`` renders a 10 m bulb, the add-on's and, with
``SB_LIGHT_WINDOW_BIG_BULB_PROBE_BLEND`` (Rust test
``scene_blend_big_bulb_lamp_for_the_cycles_probe``), the exporter's (WOR-1611).
Rule: ``docs/engine-light-ambient-exposure-rule.md`` section 2.
``light_clip_box_blender_probe.py`` renders the add-on's light clip box and Planar
window (WOR-1533; rule "Light clip box", section 1 "Planar lights").
``light_gobo_blender_probe.py`` renders the projector gobo looked up from the
light's centre (WOR-1570), the add-on's and, with ``SB_LIGHT_WINDOW_PROBE_BLEND``,
the exporter's.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

PROBE = Path(__file__).resolve().parent / "light_window_blender_probe.py"
CLIP_BOX_PROBE = Path(__file__).resolve().parent / "light_clip_box_blender_probe.py"
GOBO_PROBE = Path(__file__).resolve().parent / "light_gobo_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")
#: Blender 5.3.1 reads 1.000 / 0.250 / 0.000 for both trees (centre distance,
#: soft falloff off, WOR-1611). The fade band is steep, so there is room for noise.
TOLERANCE = 0.02


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class LightWindowBlenderTests(unittest.TestCase):
    def _run(self, *extra: str, probe: Path = PROBE) -> dict:
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as directory:
            result = Path(directory) / "result.json"
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(probe),
                 "--", str(result), *extra],
                capture_output=True, text=True, timeout=600,
            )
            self.assertTrue(result.is_file(), run.stdout[-3000:] + run.stderr[-3000:])
            return json.loads(result.read_text(encoding="utf-8"))

    def _check(self, report: dict) -> None:
        wrong = [row for row in report["rows"] if abs(row["got"] - row["want"]) > row.get("tolerance", TOLERANCE)]
        self.assertEqual(wrong, [], f"Blender {report['blender']}, {report.get('source', 'add-on')}")

    def test_addon_window_is_full_then_fades_then_cuts_off(self) -> None:
        self._check(self._run())

    def test_addon_big_bulb_follows_the_rule_outside_the_bulb(self) -> None:
        # Within 1% at d = 1.2 to 6 rb: the centre distance, soft falloff off (WOR-1611).
        # Ray Length with soft falloff on read 0.69 at 1.2 rb (WOR-1539).
        report = self._run("--big-bulb")
        self.assertFalse(report["soft_falloff"])
        self._check(report)

    @unittest.skipUnless(os.environ.get("SB_LIGHT_WINDOW_BIG_BULB_PROBE_BLEND"),
                         "set SB_LIGHT_WINDOW_BIG_BULB_PROBE_BLEND")
    def test_exporter_big_bulb_follows_the_rule_outside_the_bulb(self) -> None:
        report = self._run(os.environ["SB_LIGHT_WINDOW_BIG_BULB_PROBE_BLEND"], "--big-bulb")
        self.assertFalse(report["soft_falloff"])
        self._check(report)

    def test_addon_clip_box_and_planar_window(self) -> None:
        # Blender 5.3.1: box 1 / 0 / 0 / 0.250 / 0.064 (fade band, want 0.0625), Planar 1 / 0.250 / 0.
        self._check(self._run(probe=CLIP_BOX_PROBE))

    @unittest.skipUnless(os.environ.get("SB_LIGHT_WINDOW_PROBE_BLEND"), "set SB_LIGHT_WINDOW_PROBE_BLEND")
    def test_exporter_window_is_full_then_fades_then_cuts_off(self) -> None:
        self._check(self._run(os.environ["SB_LIGHT_WINDOW_PROBE_BLEND"]))

    def test_addon_gobo_is_looked_up_from_the_light_centre(self) -> None:
        # Blender 5.3.1: max error 0.0004; Cycles' own spot UV (bulb sample) is 0.51 off.
        self._check(self._run(probe=GOBO_PROBE))

    @unittest.skipUnless(os.environ.get("SB_LIGHT_WINDOW_PROBE_BLEND"), "set SB_LIGHT_WINDOW_PROBE_BLEND")
    def test_exporter_gobo_is_looked_up_from_the_light_centre(self) -> None:
        # Blender 5.3.1: max error 0.0008.
        self._check(self._run(os.environ["SB_LIGHT_WINDOW_PROBE_BLEND"], probe=GOBO_PROBE))


if __name__ == "__main__":
    unittest.main()
