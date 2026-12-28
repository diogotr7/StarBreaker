"""The stored baseline of the shader census, on made-up census results."""

import contextlib
import io
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

import shader_census

KNOWN = "the 11 vertex shaders of a static mesh do not agree on the pixel inputs: in.var.TEXCOORD2.y"
OPACITY = "the reflectance opacity is not the normal opacity"


class BaselineTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory(dir=os.environ.get("PAPERCLIP_RUN_SCRATCH_DIR"))
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.p4k = self.root / "Data.p4k"
        self.p4k.write_bytes(b"old")
        self.baseline = self.root / "baseline.json"

    def census(self, *rows):
        """A census result with one `fail` line for each (family, material, reason, shader files)."""
        result = Path(tempfile.mkdtemp(dir=self.root))
        lines = [f"file {family} a.mtl\nfail {family} {material}\t{why}\t{spv}" for family, material, why, spv in rows]
        (result / "err-0.txt").write_text("\n".join(lines))
        return result

    def run_main(self, *args, result=None):
        """Exit code and output of the script; with no `result` the census must not run."""
        out = io.StringIO()
        run = patch.object(shader_census, "census", side_effect=None if result else AssertionError("census ran"),
                           return_value=result)
        with (run as census, patch.object(shader_census, "target_dir", return_value=self.root),
              patch.object(shader_census, "working_tree", return_value="tree"),
              patch.object(sys, "argv", ["shader_census.py", "--p4k", str(self.p4k), *args]),
              contextlib.redirect_stdout(out)):
            code = shader_census.main()
        self.families = census.call_args.args[2] if census.called else None
        return code, out.getvalue()

    def test_only_a_class_that_the_baseline_does_not_have_is_listed(self):
        old = self.census(("Illum", "a.mtl one", KNOWN, "11.spv"))
        self.assertEqual(self.run_main("--write-baseline", str(self.baseline), result=old)[0], 0)
        self.p4k.write_bytes(b"new archive")
        new = self.census(
            ("Illum", "a.mtl one", KNOWN.replace("11", "12"), "22.spv"),  # the same cause, one vertex shader more
            ("MeshDecal", "dir with space/b.mtl two", OPACITY, "33.spv"),
            ("newshader", "c.mtl three", "no binding table for the family newshader", ""),
        )
        code, out = self.run_main("--baseline", str(self.baseline), result=new)
        self.assertEqual(code, shader_census.NEW_REFUSALS)
        self.assertIn("2 new refusal classes", out)
        self.assertIn(f"NEW MeshDecal: {OPACITY}", out)
        self.assertIn("e.g. dir with space/b.mtl two", out)
        self.assertIn(str(new / "spirv" / "33.spv"), out)
        self.assertIn("NEW newshader: no binding table", out)
        self.assertNotIn("NEW Illum", out)
        self.assertIn("*", self.families)

    def test_the_same_reason_in_another_family_is_new(self):
        baseline = {"refused": [{"family": "Illum", "reason": OPACITY, "count": 1}]}
        classes = shader_census.refusals(self.census(("MeshDecal", "a.mtl one", OPACITY, "")))
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(shader_census.compare_baseline(baseline, classes), shader_census.NEW_REFUSALS)

    def test_the_spelling_of_a_shader_name_makes_no_class(self):
        rows = self.census(("sky", "a.mtl one", "no binding table for the family Sky", ""),
                           ("sky", "b.mtl two", "no binding table for the family SKY", ""))
        self.assertEqual(len(shader_census.refusals(rows)), 1)

    def test_no_new_class_gives_exit_code_0(self):
        rows = self.census(("Illum", "a.mtl one", KNOWN, ""))
        self.run_main("--write-baseline", str(self.baseline), result=rows)
        self.p4k.write_bytes(b"new archive")
        more = self.census(("Illum", "a.mtl one", KNOWN, ""), ("Illum", "a.mtl two", KNOWN, ""))
        code, out = self.run_main("--baseline", str(self.baseline), result=more)
        self.assertEqual(code, 0)
        self.assertIn("more materials: 1 -> 2 Illum", out)

    def test_an_archive_that_did_not_change_runs_no_census(self):
        self.baseline.write_text(json.dumps({"archive": shader_census.archive(self.p4k), "refused": []}))
        code, out = self.run_main("--baseline", str(self.baseline))
        self.assertEqual(code, 0)
        self.assertIn("did not change", out)

    def test_a_number_that_names_the_cause_stays_in_the_class(self):
        rows = self.census(("Vegetation", "a.mtl one", "lighting model 3 has no lighting type", ""),
                           ("Vegetation", "a.mtl two", "lighting model 5 has no lighting type", ""),
                           ("Vegetation", "a.mtl three", "terminator of block %17", ""),
                           ("Vegetation", "a.mtl four", "terminator of block %99", ""),
                           ("Vegetation", "a.mtl five", "seed 3: surface scalar 4 (albedo.x) is 1.5, scalar graph 2", ""),
                           ("Vegetation", "a.mtl six", "seed 9: surface scalar 4 (albedo.x) is 0.1, scalar graph 7", ""))
        self.assertEqual(len(shader_census.refusals(rows)), 4)


if __name__ == "__main__":
    unittest.main()
