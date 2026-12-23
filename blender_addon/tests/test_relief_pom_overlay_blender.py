"""A relief-only POM decal in Cycles: the host renders through it, times its diffuse (WOR-1378).

Runs ``relief_pom_overlay_blender_probe.py`` in headless Blender (skipped when Blender is
not installed; ``BLENDER_BIN`` names the program). Where the decal covers the host, the
picture is the host's colour times the decal's diffuse; where it does not, the host's own.
The RGB of the mesh's vertex colour does not tint an Illum decal, its alpha is coverage; a
MeshDecal keeps both (WOR-3260).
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

PROBE = Path(__file__).resolve().parent / "relief_pom_overlay_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class ReliefPomOverlayBlenderTests(unittest.TestCase):
    def test_the_host_renders_through_the_decal_times_its_diffuse(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            result = Path(directory) / "result.json"
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", str(result)],
                capture_output=True, text=True, timeout=600,
            )
            self.assertTrue(result.is_file(), run.stdout[-3000:] + run.stderr[-3000:])
            report = json.loads(result.read_text(encoding="utf-8"))
        host, albedo = report["host"], report["albedo"]
        for name, expected in (
            ("covered", [h * a for h, a in zip(host, albedo)]),
            ("uncovered", host),
            ("bare", host),
            # Vertex colour (1, 0, 1), alpha 0.5: no purple, half the coverage.
            ("illum_coloured", [h * (0.5 + 0.5 * a) for h, a in zip(host, albedo)]),
            ("mesh_decal_coloured", [h * (0.5 + 0.5 * a * c) for h, a, c in zip(host, albedo, (1.0, 0.0, 1.0))]),
        ):
            for got, want in zip(report[name], expected):
                self.assertAlmostEqual(got, want, delta=0.01, msg=f"{name}: {report[name]} != {expected}")
        self.assertEqual(report["shared_group_reads"], 1)


if __name__ == "__main__":
    unittest.main()
