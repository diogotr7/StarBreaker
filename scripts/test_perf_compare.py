"""Run perf_compare.py with small fake exporters, through the real perf_bench.sh and perf_oracle.sh."""

import contextlib
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import perf_compare

# A fake exporter: `entity export <ship> <dir> ...`. EXTRA is shell code that changes its files.
FAKE = """#!/bin/bash
[ "$1 $2" = "entity export" ] || exit 2
echo "$3 $(basename "$0")" >>"$(dirname "$0")/calls"
d="$4/Packages/ship"; mkdir -p "$d"; cd "$d" || exit 1
echo '{"exporter": {"source_sha256": "ID"}}' >.export_stamp.json
echo '{"exporter": "ID", "entries": 1}' >index.json
echo mesh >"a mesh.blend"; seq 1 9999 | zstd -q -LEVEL >scene.blend
t=$(date -u +%FT%TZ)
echo "[$t INFO  x] [timing] load_interiors: 0.25s"
echo "[$t INFO  x] [timing][blend] total: 1.50s rss_kib=1 peak_kib=2"
EXTRA
"""


class PerfCompareTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory(dir=os.environ.get("PAPERCLIP_RUN_SCRATCH_DIR"))
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.out = self.root / "out"

    def exporter(self, name, extra="", level="3"):
        path = self.root / name
        path.write_text(FAKE.replace("ID", f"sha-of-{name}").replace("LEVEL", level).replace("EXTRA", extra))
        path.chmod(0o755)
        return f"--exporter={name}={path}"

    def run_compare(self, *arguments):
        with contextlib.redirect_stdout(io.StringIO()) as text:
            code = perf_compare.main(["--out", str(self.out), *arguments])
        return code, text.getvalue()

    def calls(self):
        path = self.root / "calls"
        return path.read_text().splitlines() if path.exists() else []

    def test_runs_in_turn_and_equal_files_are_equal(self):
        code, text = self.run_compare(self.exporter("base"), self.exporter("joined"), "--runs", "2", "Ship_A", "Ship_B")
        self.assertEqual(code, 0, text)
        self.assertEqual(self.calls(), [f"{ship} {name}" for ship in ("Ship_A", "Ship_B") for name in ("base", "joined") * 2])
        self.assertIn("Ship_A joined-2: ", text)
        self.assertEqual(text.count("byte-identical"), 6)  # all but the first run of the base of each ship
        self.assertIn("| load_interiors | 0.25 s | 0.25 s |", (self.out / "table.md").read_text())
        self.assertFalse(list(self.out.glob("*/bench_*/")), "the exports are deleted")

    def test_a_changed_a_missing_and_an_extra_file_are_different(self):
        extra = 'echo other >"a mesh.blend"; rm index.json; echo new >new.png'
        code, text = self.run_compare(self.exporter("base"), self.exporter("joined", extra), "--runs", "1", "Ship_A")
        self.assertEqual(code, 1)
        self.assertIn("DIFFERENT: 1 missing, 1 extra, 1 different", text)
        kept = self.out / "Ship_A/differences"
        self.assertEqual((kept / "base/Packages/ship/a mesh.blend").read_text(), "mesh\n")
        self.assertEqual((kept / "joined-1/Packages/ship/a mesh.blend").read_text(), "other\n")

    def test_another_packing_is_same_content_and_not_byte_identical(self):
        code, text = self.run_compare(self.exporter("base"), self.exporter("joined", level="19"), "--runs", "1", "Ship_A")
        self.assertEqual(code, 0, text)
        self.assertIn("same content (1 repacked)", text)

    def test_other_bytes_in_a_packed_file_are_different(self):
        extra = "seq 2 10000 | zstd -q >scene.blend"
        code, text = self.run_compare(self.exporter("base"), self.exporter("joined", extra), "--runs", "1", "Ship_A")
        self.assertEqual(code, 1)
        self.assertIn("DIFFERENT: 1 different", text)

    def test_a_base_that_is_not_equal_to_itself_is_told(self):
        self.run_compare(self.exporter("base", "date +%N >noise"), self.exporter("joined"), "--runs", "2", "Ship_A")
        self.assertIn("The base is not equal to itself", (self.out / "table.md").read_text())

    def test_a_failed_export_is_told_and_only_that_one_is_made_again(self):
        base, joined = self.exporter("base"), self.exporter("joined", "exit 3")
        code, text = self.run_compare(base, joined, "--runs", "2", "Ship_A")
        self.assertEqual(code, 1)
        self.assertIn("FAILED Ship_A joined-1", text)
        before = len(self.calls())
        self.run_compare(base, joined, "--runs", "2", "Ship_A")
        self.assertEqual(self.calls()[before:], ["Ship_A joined"] * 2)
        with self.assertRaises(SystemExit):  # a new program is not mixed with the old results
            self.run_compare(base, self.exporter("joined"), "--runs", "2", "Ship_A")

    def test_a_dry_run_exports_nothing(self):
        code, text = self.run_compare(self.exporter("base"), self.exporter("joined"), "--dry-run", "Ship_A")
        self.assertEqual((code, self.calls(), self.out.exists()), (0, [], False))
        self.assertEqual([line.split()[2] for line in text.splitlines() if line.startswith("run")],
                         ["base-1", "joined-1", "base-2", "joined-2", "base-3", "joined-3"])

    def test_images_with_equal_pixels(self):
        for folder, data in (("a", b"1"), ("b", b"2")):
            (self.root / folder).mkdir()
            for name in ("same.exr", "other.exr"):
                (self.root / folder / name).write_bytes(perf_compare.EXR + data)
        a, b = self.root / "a", self.root / "b"
        self.assertEqual(perf_compare.compare(a, b), {"different": ["other.exr", "same.exr"]})
        answer = subprocess.CompletedProcess([], 0, "false\ntrue\n")
        with patch.object(perf_compare.subprocess, "run", return_value=answer):
            self.assertEqual(perf_compare.compare(a, b, "python"), {"different": ["other.exr"], "pixels": ["same.exr"]})

    def test_stage_lines(self):
        log = "\n".join([
            "[t INFO x] [timing] load_landing_gear + flatten_tree: 0.29s",
            "[t INFO x] [timing][blend] preload_interior_meshes: 0.12s (124 unique cgfs) rss_kib=1 peak_kib=2",
            '[t INFO x] [timing][blend] MeshDataEntry::new: "a b" 0.500s rss_kib=1 peak_kib=2',
            '[t INFO x] [timing][blend] MeshDataEntry::new: "c" 0.250s rss_kib=1 peak_kib=2',
            "[t INFO x] [timing][blend] interior_mesh_loader: clone=0.100s alpha=0.200s cut=0.300s rss_kib=1 peak_kib=2",
            "[t INFO x] [timing][ui] binding=a kind=b total=0.125s",
            "[t INFO x] [timing][ui] binding=c kind=b total=0.125s",
            "[t INFO x] [timing][socpak] animated_interior_children (3 children): 0.40s",
            "[t INFO x] [blend] relief over other objects: 5 cuts; 9 objects, 1.5 s; prepare=0.100s trees=0.200s cut_objects=7",
        ])
        self.assertEqual(perf_compare.stages(log), {
            "load_landing_gear + flatten_tree": 0.29, "blend/preload_interior_meshes": 0.12, "blend/MeshDataEntry::new": 0.75,
            "blend/interior_mesh_loader/clone": 0.1, "blend/interior_mesh_loader/alpha": 0.2, "blend/interior_mesh_loader/cut": 0.3,
            "ui/total": 0.25, "socpak/animated_interior_children": 0.4,
            "relief/total": 1.5, "relief/prepare": 0.1, "relief/trees": 0.2,
        })


if __name__ == "__main__":
    unittest.main()
