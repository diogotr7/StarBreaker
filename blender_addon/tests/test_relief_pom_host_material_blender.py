"""A relief POM decal face drawn as its host's material in Cycles (WOR-1388).

Runs ``relief_pom_host_material_blender_probe.py`` in headless Blender (skipped when Blender
is not installed; ``BLENDER_BIN`` names the program). With one sun straight above and a
diffuse-only host, a lit pixel is ``albedo * cos * K``; the bare host pixel gives ``K``.
Where the decal covers, the picture is the host's albedo (read at the host's UV) times the
decal's (read at the decal's own UV), lit through the decal's normal. Where the decal's own
alpha is 0, the host renders through.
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

PROBE = Path(__file__).resolve().parent / "relief_pom_host_material_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")


def _run_probe(args: tuple[str, ...]) -> dict:
    with tempfile.TemporaryDirectory() as directory:
        result = Path(directory) / "result.json"
        run = subprocess.run(
            [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", str(result), *args],
            capture_output=True, text=True, timeout=600,
        )
        if not result.is_file():
            raise AssertionError(run.stdout[-3000:] + run.stderr[-3000:])
        return json.loads(result.read_text(encoding="utf-8"))


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class ReliefPomHostMaterialBlenderTests(unittest.TestCase):
    PROBE_ARGS: tuple[str, ...] = ()

    @classmethod
    def setUpClass(cls) -> None:
        cls.report = _run_probe(cls.PROBE_ARGS)
        bare = cls.report["bare"]
        cls.light = sum(c / a for c, a in zip(bare["rgb"], bare["host_albedo"])) / 3.0

    def assertLit(self, name: str, albedo: list[float], cos: float) -> None:
        got = self.report[name]["rgb"]
        want = [a * cos * self.light for a in albedo]
        for g, w in zip(got, want):
            self.assertAlmostEqual(g, w, delta=0.02 * max(w, 0.05), msg=f"{name}: {got} != {want}")

    def test_the_bare_host_is_lit_evenly(self) -> None:
        self.assertGreater(self.light, 0.1)
        self.assertLit("bare", self.report["bare"]["host_albedo"], 1.0)

    def test_covered_face_is_host_times_decal_through_the_decal_normal(self) -> None:
        covered = self.report["covered"]
        albedo = [h * d for h, d in zip(covered["host_albedo"], self.report["decal_albedo"])]
        self.assertLit("covered", albedo, self.report["cos"])

    def test_uncovered_face_shows_the_host(self) -> None:
        self.assertLit("uncovered", self.report["uncovered"]["host_albedo"], 1.0)


class ReliefPomHostEdgeBlenderTests(ReliefPomHostMaterialBlenderTests):
    """WOR-3420: the host ends half way under the decal. The decal ends there too."""

    PROBE_ARGS = ("edge",)

    def test_nothing_is_drawn_past_the_edge_of_the_host(self) -> None:
        self.assertAlmostEqual(self.report["past_edge"]["alpha"], 0.0, places=3)


class ReliefPomOverlayEdgeBlenderTests(ReliefPomHostEdgeBlenderTests):
    PROBE_ARGS = ("edge-overlay",)

    def test_covered_face_is_host_times_decal_through_the_decal_normal(self) -> None:
        covered = self.report["covered"]  # the overlay does not draw the decal's normal
        self.assertLit("covered", [h * d for h, d in zip(covered["host_albedo"], self.report["decal_albedo"])], 1.0)


class ReliefPomHostGameTangentBlenderTests(ReliefPomHostMaterialBlenderTests):
    """The decal frame comes from ``starbreaker_decal_tangent``, not MikkTSpace (WOR-2618).

    The decal faces have zero UV area; the decal albedo is ``0.5 + 0.5 * tangent``."""

    PROBE_ARGS = ("tangent",)


class ReliefPomHostGameBitangentBlenderTests(ReliefPomHostMaterialBlenderTests):
    """As above, with the bitangent (``-w * cross(N, T)``, Blender's V) as the decal albedo."""

    PROBE_ARGS = ("bitangent",)


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class IllumReflectionBlenderTests(unittest.TestCase):
    """WOR-3529: an Illum decal multiplies the lit surface (``IllumDecalPS``), so its dark texels
    darken the host's reflection too. A MeshDecal leaves the reflection as it is (WOR-1400)."""

    PROBE_ARGS = ("Illum",)

    @classmethod
    def setUpClass(cls) -> None:
        cls.report = _run_probe(cls.PROBE_ARGS)

    def _want(self) -> list[float]:
        return self.report["decal_albedo"]

    def test_the_reflection_takes_the_decals_diffuse(self) -> None:
        bare, covered = self.report["bare"]["rgb"], self.report["covered"]["rgb"]
        self.assertGreater(min(bare), 0.01)
        for got, base, share in zip(covered, bare, self._want()):
            self.assertAlmostEqual(got / base, share, delta=0.03)


class MeshDecalReflectionBlenderTests(IllumReflectionBlenderTests):
    PROBE_ARGS = ("MeshDecal",)

    def _want(self) -> list[float]:
        return [1.0, 1.0, 1.0]


GROUP_PROBE = Path(__file__).resolve().parent / "relief_pom_host_group_blender_probe.py"


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class HostLayerGroupCopyBlenderTests(unittest.TestCase):
    """A ``(host layers)`` copy follows its source when ``graph_emit`` rebuilds it in place."""

    @classmethod
    def setUpClass(cls) -> None:
        with tempfile.TemporaryDirectory() as directory:
            result = Path(directory) / "result.json"
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(GROUP_PROBE), "--", str(result)],
                capture_output=True, text=True, timeout=600,
            )
            if not result.is_file():
                raise AssertionError(run.stdout[-3000:] + run.stderr[-3000:])
            cls.report = json.loads(result.read_text(encoding="utf-8"))

    def assertState(self, step: str, outer: float, inner: float) -> None:
        got = self.report[step]
        self.assertEqual((got["outer"], got["inner"]), (outer, inner), step)
        self.assertTrue(got["inner_is_copy"], step)
        self.assertEqual(got["uv_map"], "starbreaker_decal_host_uv", step)
        self.assertTrue(got["material_follows"], step)
        self.assertEqual(got["copies"], ["SB Inner (host layers)", "SB Outer (host layers)"], step)

    def test_first_copy_reads_the_host_layers(self) -> None:
        self.assertState("first", 10.0, 1.0)

    def test_a_current_copy_is_reused(self) -> None:
        self.assertState("unchanged", 10.0, 1.0)

    def test_copy_follows_a_rebuilt_source(self) -> None:
        self.assertState("outer_rebuilt", 20.0, 1.0)

    def test_copy_follows_a_rebuilt_nested_source(self) -> None:
        self.assertState("inner_rebuilt", 20.0, 2.0)


if __name__ == "__main__":
    unittest.main()
