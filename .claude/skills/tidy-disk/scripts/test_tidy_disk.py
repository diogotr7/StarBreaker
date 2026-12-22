"""Run with uv run --no-project python .claude/skills/tidy-disk/scripts/test_tidy_disk.py."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest


class TidyDiskTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory(dir=os.environ.get("PAPERCLIP_RUN_SCRATCH_DIR"))
        self.addCleanup(scratch.cleanup)
        self.workspace = Path(scratch.name)
        self.repo = self.workspace / "StarBreaker"
        self.scripts = self.repo / ".claude/skills/tidy-disk/scripts"
        self.scripts.mkdir(parents=True)
        for script in ("survey.py", "survey.sh", "verify.sh"):
            shutil.copy2(Path(__file__).with_name(script), self.scripts / script)
        self.ledger = self.repo / "docs/optimisation-ledger.md"
        self.ledger.parent.mkdir()
        self.ledger.write_text(
            "## Pass 2026-08-03\n\n"
            "### Post-change medians\n\n"
            "- Oracle baselines unchanged: `ships_perf_bench/{alpha,beta}_new`.\n"
        )
        for label in ("alpha_new", "beta_new", "alpha_old"):
            (self.workspace / "ships_perf_bench" / label).mkdir(parents=True)
        (self.workspace / "ships/dcb_canvas").mkdir(parents=True)
        graph = self.repo / "graphify-out"
        graph.mkdir()
        for name in ("graph.json", "cost.json", "manifest.json"):
            (graph / name).touch()
        self.deps = self.repo / "target/release/deps"
        self.deps.mkdir(parents=True)
        self.first = self.deps / "starbreaker-1111111111111111"
        self.first.write_bytes(b"ladder")
        (self.deps / "starbreaker-2222222222222222").touch()

    def survey(self, *, expected_exit=0):
        result = subprocess.run(
            ["bash", self.scripts / "survey.sh"], capture_output=True, text=True
        )
        self.assertEqual(result.returncode, expected_exit, result.stderr)
        return result.stdout

    def verify(self, *args):
        return subprocess.run(
            ["bash", self.scripts / "verify.sh", *args], capture_output=True, text=True
        )

    def save_survey(self):
        saved = self.workspace / "before.json"
        saved.write_text(self.survey())
        return saved

    def test_unrecognised_baseline_protects_all_labels(self):
        self.ledger.write_text("## Pass 2026-08-03\n\n- Oracle baselines: see the previous report.\n")
        bench = json.loads(self.survey(expected_exit=1))["ships_perf_bench"]
        self.assertTrue(bench["ledger_current"].startswith("UNPARSED"))
        self.assertTrue(all(label["protected"] for label in bench["labels"]), bench)

    def test_latest_unrecognised_baseline_overrides_old_mention(self):
        with self.ledger.open("a") as ledger:
            ledger.write("\n## Pass 2026-08-04\n\n- Oracle baselines: `ships_perf_bench/gamma_new`.\n")
        bench = json.loads(self.survey(expected_exit=1))["ships_perf_bench"]
        self.assertTrue(all(label["protected"] for label in bench["labels"]), bench)

    def test_latest_pass_requires_an_unambiguous_current_declaration(self):
        earlier = self.ledger.read_text()
        for entry in (
            "Current byte-identity references: `ships_perf_bench/alpha_old`.\n",
            "- Historical oracle baselines: `ships_perf_bench/{alpha,beta}_new`.\n",
            "- No change to the benchmark procedure.\n",
            "- Oracle baselines: `ships_perf_bench/{alpha,beta}_new`.\n"
            "- Oracle baselines: `ships_perf_bench/{alpha}_old`.\n",
            "- Oracle baselines: `ships_perf_bench/{alpha,beta}_new`.\n"
            "Current byte-identity references: `ships_perf_bench/alpha_old`.\n",
        ):
            with self.subTest(entry=entry):
                self.ledger.write_text(earlier + "\n## Pass 2026-08-04\n\n" + entry)
                bench = json.loads(self.survey(expected_exit=1))["ships_perf_bench"]
                self.assertTrue(all(label["protected"] for label in bench["labels"]), bench)

    def test_invalid_ledger_encoding_protects_all_labels(self):
        self.ledger.write_bytes(b"\xff")
        bench = json.loads(self.survey(expected_exit=1))["ships_perf_bench"]
        self.assertTrue(all(label["protected"] for label in bench["labels"]), bench)

    def test_inactive_or_duplicate_declarations_fail_closed(self):
        saved = self.save_survey()
        earlier = self.ledger.read_text()
        declaration = "- Oracle baselines: `ships_perf_bench/{alpha,beta}_new`.\n"
        for entry in (
            "```markdown\n" + declaration + "```\n",
            "~~~markdown\n## Pass 2026-08-05\n" + declaration + "~~~\n",
            "<!--\n" + declaration + "-->\n",
            declaration + "- Oracle baselines: see the new benchmark report.\n",
            declaration + "* Oracle baselines unchanged: see the new benchmark report.\n",
            declaration + "- Oracle **baselines**: see the new benchmark report.\n",
            declaration + "- _Oracle_ `baselines`: see the new benchmark report.\n",
        ):
            with self.subTest(entry=entry):
                self.ledger.write_text(earlier + "\n## Pass 2026-08-04\n\n" + entry)
                bench = json.loads(self.survey(expected_exit=1))["ships_perf_bench"]
                result = self.verify(saved)
                self.assertTrue(all(label["protected"] for label in bench["labels"]), bench)
                self.assertNotEqual(result.returncode, 0, result.stdout)
                self.assertIn("could not parse current baselines", result.stderr)

    def test_setext_heading_after_valid_pass_fails_closed(self):
        saved = self.save_survey()
        earlier = self.ledger.read_text()
        for underline in ("---------------", "==============="):
            with self.subTest(underline=underline):
                self.ledger.write_text(
                    earlier + f"\nPass 2026-08-04\n{underline}\n\n"
                    "See the latest benchmark report.\n"
                )
                bench = json.loads(self.survey(expected_exit=1))["ships_perf_bench"]
                result = self.verify(saved)
                self.assertTrue(all(label["protected"] for label in bench["labels"]), bench)
                self.assertNotEqual(result.returncode, 0, result.stdout)
                self.assertIn("could not parse current baselines", result.stderr)

    def test_known_current_baselines(self):
        bench = json.loads(self.survey())["ships_perf_bench"]
        self.assertEqual(bench["ledger_current"], ["alpha_new", "beta_new"])
        self.assertEqual(
            {label["label"]: label["protected"] for label in bench["labels"]},
            {"alpha_new": True, "beta_new": True, "alpha_old": False},
        )

    def test_latest_valid_pass_replaces_earlier_baselines(self):
        with self.ledger.open("a") as ledger:
            ledger.write("\n## Pass 2026-08-04\n\n- Oracle baselines: `ships_perf_bench/{alpha}_old`.\n")
        bench = json.loads(self.survey())["ships_perf_bench"]
        self.assertEqual(bench["ledger_current"], ["alpha_old"])

    def test_missing_declared_baseline_protects_all_labels(self):
        saved = self.save_survey()
        self.ledger.write_text(self.ledger.read_text().replace("{alpha,beta}", "{alhpa,beta}"))
        bench = json.loads(self.survey(expected_exit=1))["ships_perf_bench"]
        self.assertTrue(all(label["protected"] for label in bench["labels"]), bench)
        result = self.verify(saved)
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("alhpa_new", result.stderr)

    def test_changed_baseline_set_invalidates_saved_survey(self):
        saved = self.save_survey()
        with self.ledger.open("a") as ledger:
            ledger.write("\n## Pass 2026-08-04\n\n- Oracle baselines: `ships_perf_bench/{alpha}_old`.\n")
        result = self.verify(saved)
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("baseline set changed", result.stderr)

        (self.workspace / "ships_perf_bench/alpha_new").rename(self.workspace / "moved")
        result = self.verify(saved)
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("baseline set changed", result.stderr)

    def test_symlinked_baseline_protects_all_labels(self):
        saved = self.save_survey()
        bench_root = self.workspace / "ships_perf_bench"
        baseline = bench_root / "alpha_new"
        baseline.rename(self.workspace / "original")
        baseline.symlink_to("alpha_old", target_is_directory=True)

        with self.subTest(check="survey"):
            bench = json.loads(self.survey(expected_exit=1))["ships_perf_bench"]
            protection = {label["label"]: label["protected"] for label in bench["labels"]}
            self.assertEqual(protection, {"alpha_new": True, "beta_new": True, "alpha_old": True})
            self.assertIn("alpha_new", bench["ledger_current"])

        with self.subTest(check="verify"):
            result = self.verify(saved)
            self.assertNotEqual(result.returncode, 0, result.stdout)
            self.assertIn("alpha_new", result.stderr)

    def test_linked_bench_root_blocks_survey_and_verification(self):
        saved = self.save_survey()
        bench_root = self.workspace / "ships_perf_bench"
        backing = self.repo / "target/tmp/bench_current"
        backing.parent.mkdir()
        bench_root.rename(backing)
        bench_root.symlink_to(backing, target_is_directory=True)

        with self.subTest(check="survey"):
            result = subprocess.run(
                ["bash", self.scripts / "survey.sh"], capture_output=True, text=True
            )
            self.assertNotEqual(result.returncode, 0, result.stdout)
            self.assertEqual(result.stdout, "")
            self.assertIn(str(bench_root), result.stderr)

        with self.subTest(check="verify"):
            result = self.verify(saved)
            self.assertNotEqual(result.returncode, 0, result.stdout)
            self.assertIn(str(bench_root), result.stderr)

    def test_linked_workspace_ancestor_blocks_both_wrappers(self):
        saved = self.save_survey()
        alias = self.workspace / "alias"
        alias.symlink_to(self.workspace.parent, target_is_directory=True)
        # The link is above the workspace containing the bench root.
        linked_scripts = alias / self.workspace.name / self.scripts.relative_to(self.workspace)
        for scripts in (linked_scripts, linked_scripts.relative_to(self.workspace)):
            for wrapper, args in (
                ("survey.sh", []),
                ("verify.sh", [saved.name]),
            ):
                with self.subTest(script=scripts / wrapper):
                    result = subprocess.run(
                        ["bash", scripts / wrapper, *args],
                        cwd=self.workspace,
                        capture_output=True,
                        text=True,
                    )
                    self.assertNotEqual(result.returncode, 0, result.stdout)
                    self.assertIn(
                        f"path component is not a direct directory: {alias}",
                        result.stderr,
                    )
                    self.assertNotIn("ALL CHECKS PASSED", result.stdout)

    def test_parent_traversal_through_link_blocks_both_wrappers(self):
        saved = self.save_survey()
        other = self.workspace / "other"
        shutil.copytree(self.repo, other / self.repo.name)
        (other / self.first.relative_to(self.workspace)).unlink()
        (other / "child").mkdir()
        alias = self.workspace / "alias"
        alias.symlink_to(other / "child", target_is_directory=True)
        linked_scripts = alias / ".." / self.scripts.relative_to(self.workspace)

        for scripts in (linked_scripts, linked_scripts.relative_to(self.workspace)):
            for wrapper, args in (("survey.sh", []), ("verify.sh", [saved.name])):
                with self.subTest(script=scripts / wrapper):
                    result = subprocess.run(
                        ["bash", scripts / wrapper, *args],
                        cwd=self.workspace,
                        capture_output=True,
                        text=True,
                    )
                    self.assertNotEqual(result.returncode, 0, result.stdout)
                    self.assertIn("parent traversal in invocation path", result.stderr)
                    self.assertNotIn("ALL CHECKS PASSED", result.stdout)

    def test_linked_ladder_path_blocks_survey_and_verification(self):
        saved = self.save_survey()
        for linked_dir in (self.deps, self.deps.parent, self.deps.parent.parent):
            with self.subTest(linked_dir=linked_dir):
                # For deps, the backing directory is itself a cleanup candidate.
                backing = self.repo / "target/tmp/bench_with_ladder"
                if linked_dir == self.deps:
                    backing.parent.mkdir()
                else:
                    backing = self.workspace / "backing"
                linked_dir.rename(backing)
                linked_dir.symlink_to(backing, target_is_directory=True)
                try:
                    result = subprocess.run(
                        ["bash", self.scripts / "survey.sh"], capture_output=True, text=True
                    )
                    self.assertEqual(result.stdout, "")
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn(str(linked_dir), result.stderr)
                    result = self.verify(saved)
                    self.assertNotEqual(result.returncode, 0, result.stdout)
                    self.assertIn(str(linked_dir), result.stderr)
                    self.assertNotIn("ALL CHECKS PASSED", result.stdout)
                finally:
                    linked_dir.unlink()
                    backing.rename(linked_dir)

    def test_both_wrappers_reject_linked_cleanup_and_protection_roots(self):
        saved = self.save_survey()
        bench = self.workspace / "ships_perf_bench"
        target = self.repo / "target"
        graph = self.repo / "graphify-out"
        ships = self.workspace / "ships"
        tmp = target / "tmp"
        (graph / "cache").mkdir()
        for path, destination in (
            (tmp, bench),
            (target / "debug", bench),
            (target / "perf", bench),
            (ships, tmp / "bench_ships"),
            (ships / "dcb_canvas", tmp / "bench_canvas"),
            (graph, tmp / "bench_graph"),
            (graph / "cache", tmp / "bench_cache"),
            (graph / "graph.json", tmp / "bench_graph_json" / "graph.json"),
            (graph / "cost.json", tmp / "bench_cost" / "cost.json"),
            (graph / "manifest.json", tmp / "bench_manifest" / "manifest.json"),
            (self.first, tmp / "bench_ladder" / self.first.name),
        ):
            with self.subTest(path=path):
                original = path.exists()
                if original:
                    destination.parent.mkdir(parents=True, exist_ok=True)
                    path.rename(destination)
                path.symlink_to(destination)
                try:
                    for wrapper, args in (("survey.sh", []), ("verify.sh", [saved])):
                        with self.subTest(wrapper=wrapper):
                            result = subprocess.run(
                                ["bash", self.scripts / wrapper, *args],
                                capture_output=True, text=True,
                            )
                            self.assertNotEqual(result.returncode, 0, result.stdout)
                            self.assertIn(str(path), result.stderr)
                            self.assertNotIn("ALL CHECKS PASSED", result.stdout)
                            if wrapper == "survey.sh":
                                self.assertEqual(result.stdout, "")
                finally:
                    path.unlink()
                    if original:
                        destination.rename(path)

    def test_candidate_entries_and_snapshot_retention_use_direct_directories(self):
        bench = self.workspace / "ships_perf_bench"
        (bench / "alpha_retired").symlink_to("alpha_new", target_is_directory=True)
        tmp = self.repo / "target/tmp"
        tmp.mkdir()
        (tmp / "bench_alias").symlink_to(bench / "alpha_new", target_is_directory=True)
        (tmp / "bench_direct").mkdir()
        graph = self.repo / "graphify-out"
        for day in range(1, 5):
            (graph / f"2026-01-0{day}").mkdir()
        (graph / "2026-01-05").touch()
        (graph / "2026-01-06").symlink_to("2026-01-01", target_is_directory=True)
        report = json.loads(self.survey())
        labels = {
            entry["label"]: entry["protected"] for entry in report["ships_perf_bench"]["labels"]
        }
        self.assertTrue(labels["alpha_retired"])
        self.assertFalse(labels["alpha_old"])
        self.assertEqual(
            [entry["path"] for entry in report["target_tmp"]["dirs"]],
            [str(tmp / "bench_direct")],
        )
        self.assertEqual(
            [(entry["snapshot"], entry["protected"]) for entry in report["graphify_snapshots"]],
            [(f"2026-01-0{day}", day != 1) for day in range(1, 5)],
        )

    def test_scratchpad_argument_reports_size_without_offering_a_candidate(self):
        bench = self.workspace / "ships_perf_bench"
        alias = self.workspace / "bench_alias"
        alias.symlink_to(bench, target_is_directory=True)
        for path in (bench / "alpha_new", alias):
            with self.subTest(path=path):
                report = json.loads(subprocess.check_output(
                    ["bash", self.scripts / "survey.sh", path], text=True
                ))
                self.assertTrue(report["session_scratchpad"].get("protected"))

    def test_nested_links_protect_overlapping_cleanup_paths(self):
        ships_data = self.workspace / "ships/Data/nested"
        ships_data.mkdir(parents=True)
        baseline = self.workspace / "ships_perf_bench/alpha_new"
        tmp = self.repo / "target/tmp"
        for directory in ("above/nested", "below", "unrelated"):
            (tmp / directory).mkdir(parents=True)
        (ships_data / "library").symlink_to(tmp / "above/nested")
        (baseline / "shared").symlink_to(tmp)
        self.assertEqual(json.loads(self.survey())["target_tmp"]["dirs"], [])
        (baseline / "shared").unlink()
        self.assertEqual(
            {Path(item["path"]).name for item in json.loads(self.survey())["target_tmp"]["dirs"]},
            {"below", "unrelated"},
        )

    def test_intermediate_link_blocks_cleanup_even_with_external_destination(self):
        candidate = self.repo / "target/tmp/bench_alias"
        candidate.mkdir(parents=True)
        library = self.workspace / "library"
        library.mkdir()
        (candidate / "alias").symlink_to(library)
        (self.workspace / "ships/shared").symlink_to(candidate / "alias")
        self.assertEqual(json.loads(self.survey())["target_tmp"]["dirs"], [])

    def test_link_protects_directory_traversed_before_parent_step(self):
        tmp = self.repo / "target/tmp"
        for name in ("traversed", "destination", "unrelated"):
            (tmp / name).mkdir(parents=True)
        link = self.workspace / "ships/shared"
        targets = (
            "../StarBreaker/target/tmp/traversed/../destination",
            str(tmp / "traversed/../destination"),
            "/" + str(tmp / "traversed/../destination"),
        )
        for target in targets:
            with self.subTest(target=target):
                link.symlink_to(target)
                try:
                    self.assertEqual(link.resolve(strict=True), tmp / "destination")
                    report = json.loads(self.survey())
                    candidates = [Path(entry["path"]).name for entry in report["target_tmp"]["dirs"]]
                    self.assertEqual(candidates, ["unrelated"])
                finally:
                    link.unlink()

    def test_double_slash_invocation_preserves_link_protection(self):
        tmp = self.repo / "target/tmp"
        protected = tmp / "protected"
        protected.mkdir(parents=True)
        (tmp / "unrelated").mkdir()
        (self.workspace / "ships/shared").symlink_to(protected)

        result = subprocess.run(
            ["bash", "/" + str(self.scripts / "survey.sh")], capture_output=True, text=True
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        candidates = [Path(entry["path"]).name for entry in report["target_tmp"]["dirs"]]
        self.assertEqual(candidates, ["unrelated"])

        saved = self.workspace / "before.json"
        saved.write_text(result.stdout)
        for script in (str(self.scripts / "verify.sh"), "/" + str(self.scripts / "verify.sh")):
            with self.subTest(script=script):
                result = subprocess.run(
                    ["bash", script, saved], capture_output=True, text=True
                )
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_links_block_bulk_sweeps_and_protect_retired_baselines(self):
        target = self.repo / "target"
        (target / "debug").mkdir()
        (target / "perf").mkdir()
        baseline = self.workspace / "ships_perf_bench/alpha_old"
        ships = self.workspace / "ships"
        for destination in (target / "debug", target / "perf", self.first, baseline):
            (ships / destination.name).symlink_to(destination)
        report = json.loads(self.survey())
        self.assertEqual(report["target"]["protected"], ["debug", "perf"])
        self.assertTrue(report["release_deps"]["sweep_blocked_by_protected_link"])
        self.assertTrue(all(label["protected"] for label in report["ships_perf_bench"]["labels"]))

    def test_fewer_files_fails_even_when_byte_count_is_unchanged(self):
        baseline = self.workspace / "ships_perf_bench/alpha_new"
        empty = baseline / "empty"
        empty.touch()
        saved = self.save_survey()
        empty.unlink()
        result = self.verify(saved)
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn(str(baseline), result.stderr)

    def test_damaged_protected_items_fail_verification(self):
        ships_data = self.workspace / "ships/Data"
        ships_data.mkdir()
        baseline = self.workspace / "ships_perf_bench/alpha_new"
        graph = self.repo / "graphify-out"
        (graph / "cache").mkdir()
        for path in (baseline / "asset", self.first, ships_data, graph / "cache", graph / "cost.json"):
            with self.subTest(path=path):
                if not path.is_dir():
                    path.write_bytes(b"original")
                saved = self.save_survey()
                if path.is_dir():
                    path.rmdir()
                elif path == baseline / "asset" or path == graph / "cost.json":
                    path.unlink()
                else:
                    path.write_bytes(b"")
                result = self.verify(saved)
                self.assertNotEqual(result.returncode, 0, result.stdout)
                self.assertNotIn("ALL CHECKS PASSED", result.stdout)
                if path in (ships_data, graph / "cache"):
                    path.mkdir()

    def test_unusable_ps_stops_survey(self):
        bin_dir = self.workspace / "bin"
        bin_dir.mkdir()
        ps = bin_dir / "ps"
        for command in (None, "exit 1", "exit 0"):
            with self.subTest(command=command):
                if command is not None:
                    ps.write_text(f"#!/bin/sh\n{command}\n")
                    ps.chmod(0o755)
                result = subprocess.run(
                    [sys.executable, self.scripts / "survey.py"], capture_output=True,
                    text=True, env={**os.environ, "PATH": str(bin_dir)},
                )
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("ps", result.stderr)
                self.assertEqual(result.stdout, "")

    def test_unreadable_protected_directory_stops_survey(self):
        path = self.workspace / "ships/Data/nested"
        path.mkdir(parents=True)
        path.chmod(0)
        self.addCleanup(path.chmod, 0o700)
        if os.access(path, os.R_OK):
            self.skipTest("runner can read a mode-000 directory")
        result = subprocess.run(
            ["bash", self.scripts / "survey.sh"], capture_output=True, text=True
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(str(path), result.stderr)
        self.assertEqual(result.stdout, "")

    def test_ladder_parent_permission_error_still_writes_json(self):
        release = self.deps.parent
        release.chmod(0)
        self.addCleanup(release.chmod, 0o700)
        if os.access(release, os.X_OK):
            self.skipTest("runner can traverse a mode-000 directory")
        report = json.loads(self.survey(expected_exit=1))
        self.assertIsNone(report["release_deps"]["ladder_count"])

    def test_already_absent_items_are_reported(self):
        saved = self.save_survey()
        path = str(self.workspace / "ships/Data")
        self.assertIsNone(json.loads(saved.read_text())["protected_inventory"][path])
        result = self.verify(saved)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn(f"absent at survey and verification: {path}", result.stdout)

    def test_empty_or_unreadable_ladder_stops_survey_with_json(self):
        for path in self.deps.iterdir():
            path.unlink()
        report = json.loads(self.survey(expected_exit=1))
        self.assertEqual(report["release_deps"]["ladder_count"], 0)
        self.deps.rmdir()
        report = json.loads(self.survey(expected_exit=1))
        self.assertIsNone(report["release_deps"]["ladder_count"])

    def test_unchanged_ladder_passes(self):
        result = self.verify(self.save_survey())
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_ladder_loss_fails(self):
        saved = self.save_survey()
        self.first.unlink()
        result = self.verify(saved)
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn(self.first.name, result.stderr)

    def test_ladder_loss_fails_even_if_count_recovers(self):
        saved = self.save_survey()
        self.first.unlink()
        (self.deps / "starbreaker-3333333333333333").touch()
        result = self.verify(saved)
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn(self.first.name, result.stderr)

    def test_missing_inventory_fails(self):
        result = self.verify()
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("survey", result.stderr)

    def test_count_only_inventory_fails(self):
        saved = self.save_survey()
        before = json.loads(saved.read_text())
        del before["release_deps"]["ladder_names"]
        saved.write_text(json.dumps(before))
        result = self.verify(saved)
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("invalid pre-cleanup survey", result.stderr)

    def test_pre_cleanup_survey_blocks_unresolved_baseline_set(self):
        valid_ledger = self.ledger.read_text()
        (self.repo / "target/tmp/bench_old").mkdir(parents=True)
        for declaration in (
            valid_ledger.replace("Oracle baselines unchanged", "Current references"),
            valid_ledger.replace("{alpha,beta}", "{missing,beta}"),
        ):
            with self.subTest(declaration=declaration):
                self.ledger.write_text(declaration)
                result = subprocess.run(
                    ["bash", self.scripts / "survey.sh"], capture_output=True, text=True
                )
                report = json.loads(result.stdout)
                self.assertEqual(report["release_deps"]["ladder_count"], 2)
                self.assertTrue(report["target_tmp"]["dirs"])
                self.assertTrue(all(label["protected"] for label in report["ships_perf_bench"]["labels"]))
                self.assertNotEqual(result.returncode, 0, result.stdout)
                self.assertIn("current oracle baselines", result.stderr)
                saved = self.workspace / "before.json"
                saved.write_text(result.stdout)
                self.ledger.write_text(valid_ledger)
                result = self.verify(saved)
                self.assertNotEqual(result.returncode, 0, result.stdout)
                self.assertIn("unresolved in pre-cleanup survey", result.stderr)

    def test_unrecognised_baselines_fail_verification(self):
        saved = self.save_survey()
        self.ledger.write_text("## Pass 2026-08-03\n\n- Oracle baselines: see the previous report.\n")
        result = self.verify(saved)
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("could not parse current baselines", result.stderr)


if __name__ == "__main__":
    unittest.main()
