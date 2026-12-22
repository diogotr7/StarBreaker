"""Exercise the sweep entry point against disposable Cargo cache layouts."""

from argparse import Namespace
import fcntl
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import sweep_stale_debug


SWEEP = Path(__file__).with_name("sweep_stale_deps.sh").resolve()
OLD = "libdemo-0123456789abcdef.rlib"
NEW = "libdemo-fedcba9876543210.rlib"


class DebugSweepTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory(dir=os.environ.get("PAPERCLIP_RUN_SCRATCH_DIR"))
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.target = self.root / "target"
        self.manifest = self.root / "candidates.json"
        for directory in ("debug/deps", "debug/examples", "release/deps"):
            folder = self.target / directory
            folder.mkdir(parents=True)
            for name, stamp in ((OLD, 10), (NEW, 20)):
                artifact = folder / name
                artifact.write_text(name)
                os.utime(artifact, ns=(stamp, stamp))
        self.old = self.target / "debug/deps" / OLD

    def run_sweep(self, *args, pass_fds=(), debug=True):
        flags = ["--debug-only", "--manifest", str(self.manifest)] if debug else []
        return subprocess.run(
            [str(SWEEP), "--target-dir", str(self.target), *flags, *args],
            capture_output=True, text=True, pass_fds=pass_fds, timeout=15,
        )

    def test_preserves_release_and_keeps_newest_direct_regular_files(self):
        deps = self.old.parent
        release = self.target / "release/deps" / OLD
        link = deps / "libdemo-1111111111111111.rlib"
        link.symlink_to(release)
        nested = deps / "nested"
        nested.mkdir()
        (nested / OLD).touch()
        unhashed = deps / "libdemo-0123456789abcdef0.rlib"
        unhashed.touch()
        different_kind = deps / "libdemo-0123456789abcdef.rmeta"
        different_kind.touch()
        result = self.run_sweep()
        self.assertEqual(result.returncode, 0, result.stderr)
        for profile_dir in ("debug/deps", "debug/examples"):
            self.assertFalse((self.target / profile_dir / OLD).exists())
            self.assertTrue((self.target / profile_dir / NEW).exists())
        self.assertEqual(release.read_text(), OLD)
        self.assertTrue(link.is_symlink())
        self.assertTrue((nested / OLD).exists())
        self.assertTrue(unhashed.exists())
        self.assertTrue(different_kind.exists())
        record = json.loads(self.manifest.read_text())
        self.assertEqual({entry["path"] for entry in record["candidates"]},
                         {f"debug/deps/{OLD}", f"debug/examples/{OLD}"})
        for entry in record["candidates"]:
            retained = (self.target / entry["keep"]).stat()
            self.assertEqual(entry["keep_identity"], {
                "inode": retained.st_ino, "device": retained.st_dev,
                "mtime_ns": retained.st_mtime_ns, "size_bytes": retained.st_size,
            })

    def test_dry_run_and_legacy_scope(self):
        result = self.run_sweep("--dry-run")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(self.old.exists())
        self.assertTrue(self.manifest.exists())
        legacy = self.run_sweep("--dry-run", debug=False)
        self.assertEqual(legacy.returncode, 0, legacy.stderr)
        self.assertIn(f"release/deps/{OLD}", legacy.stdout)

    def test_missing_examples_sweeps_stale_deps(self):
        shutil.rmtree(self.target / "debug/examples")
        result = self.run_sweep()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(self.old.exists())
        self.assertTrue(self.old.with_name(NEW).exists())
        record = json.loads(self.manifest.read_text())
        self.assertEqual([entry["path"] for entry in record["candidates"]],
                         [f"debug/deps/{OLD}"])

    def test_missing_deps_stops_sweep(self):
        shutil.rmtree(self.old.parent)
        result = self.run_sweep()
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertTrue((self.target / "debug/examples" / OLD).exists())
        self.assertFalse(self.manifest.exists())

    def test_examples_appearing_during_inventory_prevents_deletion(self):
        examples = self.target / "debug/examples"
        shutil.rmtree(examples)
        args = Namespace(target=self.target, main_root=self.root, sb_cargo_lock_fd=None,
                         dry_run=False, manifest=self.manifest)
        inventory = sweep_stale_debug.inventory

        def create_examples(fd):
            examples.mkdir()
            return inventory(fd)

        with patch.object(sweep_stale_debug, "inventory", side_effect=create_examples):
            with self.assertRaisesRegex(ValueError, "path changed during sweep: examples"):
                sweep_stale_debug.sweep(args)
        self.assertTrue(self.old.exists())

    def test_empty_explicit_target_is_rejected(self):
        subprocess.run(["git", "init", "-q", str(self.root)], check=True)
        entry_point = self.root / SWEEP.name
        shutil.copy2(SWEEP, entry_point)
        shutil.copy2(sweep_stale_debug.__file__, self.root)
        for debug in (True, False):
            with self.subTest(debug=debug):
                flags = ["--debug-only", "--manifest", str(self.manifest)] if debug else []
                result = subprocess.run(
                    [str(entry_point), "--dry-run", "--target-dir", "", *flags],
                    capture_output=True, text=True, timeout=15,
                )
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertIn("--target-dir requires a non-empty directory", result.stderr)
                self.assertFalse(self.manifest.exists())

    def test_target_path_preserves_trailing_newline(self):
        requested = self.root / "target\n"
        for directory in ("deps", "examples"):
            folder = requested / "debug" / directory
            folder.mkdir(parents=True)
        result = self.run_sweep("--dry-run", "--target-dir", str(requested))
        self.assertEqual(result.returncode, 0, result.stderr)
        record = json.loads(self.manifest.read_text())
        self.assertEqual(record["target"], str(requested))
        self.assertEqual(record["candidates"], [])

    def test_escaped_directory_stops_sweep_before_first_delete(self):
        examples = self.target / "debug/examples"
        outside = self.root / "outside"
        examples.rename(outside)
        examples.symlink_to(outside, target_is_directory=True)
        self.assertNotEqual(self.run_sweep().returncode, 0)
        self.assertTrue(self.old.exists())
        self.assertTrue((outside / OLD).exists())
        self.assertFalse(self.manifest.exists())

    def test_existing_manifest_stops_sweep(self):
        self.manifest.write_text("previous inventory")
        self.assertNotEqual(self.run_sweep().returncode, 0)
        self.assertTrue(self.old.exists())
        self.assertEqual(self.manifest.read_text(), "previous inventory")

    def test_lock_contention_stops_inventory(self):
        for name in (".sb-cargo.lock", "debug/.cargo-lock",
                     "debug/.cargo-build-lock", "debug/.cargo-artifact-lock"):
            with self.subTest(name=name), (self.target / name).open("w") as lock:
                fcntl.flock(lock, fcntl.LOCK_EX)
                result = self.run_sweep()
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(Path(name).name, result.stderr)
                self.assertTrue(self.old.exists())
                self.assertFalse(self.manifest.exists())

    def test_inventory_error_in_second_directory_prevents_all_deletion(self):
        args = Namespace(target=self.target, main_root=self.root, sb_cargo_lock_fd=None,
                         dry_run=False, manifest=self.manifest)
        real_inventory = sweep_stale_debug.inventory

        def fail_in_examples(fd):
            if os.path.samestat(os.fstat(fd), (self.target / "debug/examples").stat()):
                raise OSError("inventory read failed")
            return real_inventory(fd)

        with patch.object(sweep_stale_debug, "inventory", side_effect=fail_in_examples):
            with self.assertRaisesRegex(OSError, "inventory read failed"):
                sweep_stale_debug.sweep(args)
        self.assertTrue(self.old.exists())
        self.assertFalse(self.manifest.exists())

    def test_missing_retained_file_prevents_all_deletion(self):
        args = Namespace(target=self.target, main_root=self.root, sb_cargo_lock_fd=None,
                         dry_run=False, manifest=self.manifest)
        examples = self.target / "debug/examples"
        save_manifest = sweep_stale_debug.save_manifest

        def remove_retained_file(*args):
            save_manifest(*args)
            (examples / NEW).unlink()

        with patch.object(sweep_stale_debug, "save_manifest", side_effect=remove_retained_file):
            with self.assertRaises(FileNotFoundError):
                sweep_stale_debug.sweep(args)
        self.assertTrue(self.manifest.exists())
        self.assertTrue(self.old.exists())
        self.assertTrue((examples / OLD).exists())

    def test_activity_is_rechecked_after_locking(self):
        args = Namespace(target=self.target, main_root=self.root, sb_cargo_lock_fd=None,
                         dry_run=False, manifest=self.manifest)
        lock_paths = (".sb-cargo.lock", "debug/.cargo-lock",
                      "debug/.cargo-build-lock", "debug/.cargo-artifact-lock")
        checks = iter(("before locking", "after locking"))

        def activity(target, main_root):
            if next(checks) == "after locking":
                for name in lock_paths:
                    with (target / name).open("r") as lock:
                        with self.assertRaises(BlockingIOError):
                            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                raise sweep_stale_debug.BusyTarget("new activity")

        with patch.object(sweep_stale_debug, "check_activity", side_effect=activity):
            with self.assertRaisesRegex(sweep_stale_debug.BusyTarget, "new activity"):
                sweep_stale_debug.sweep(args)
        self.assertTrue(self.old.exists())
        self.assertFalse(self.manifest.exists())

    def test_directory_moved_during_final_activity_check_prevents_deletion(self):
        args = Namespace(target=self.target, main_root=self.root, sb_cargo_lock_fd=None,
                         dry_run=False, manifest=self.manifest)
        examples = self.target / "debug/examples"
        outside = self.root / "outside"

        def activity(target, main_root):
            if self.manifest.exists():
                examples.rename(outside)
                examples.mkdir()

        with patch.object(sweep_stale_debug, "check_activity", side_effect=activity):
            with self.assertRaisesRegex(ValueError, "path changed during sweep: examples"):
                sweep_stale_debug.sweep(args)
        self.assertTrue(self.old.exists())
        self.assertTrue((outside / OLD).exists())

    def test_directory_move_between_unlinks_preserves_remaining_files(self):
        args = Namespace(target=self.target, main_root=self.root, sb_cargo_lock_fd=None,
                         dry_run=False, manifest=self.manifest)
        examples = self.target / "debug/examples"
        outside = self.root / "outside"
        unlink = os.unlink

        def move_after_unlink(name, *, dir_fd):
            unlink(name, dir_fd=dir_fd)
            examples.rename(outside)
            examples.mkdir()

        with patch.object(os, "unlink", side_effect=move_after_unlink):
            with self.assertRaisesRegex(ValueError, "path changed during sweep: examples"):
                sweep_stale_debug.sweep(args)
        self.assertFalse(self.old.exists())
        self.assertTrue((outside / OLD).exists())

    def test_inherited_lock_must_be_the_exclusively_locked_description(self):
        lock_path = self.target / ".sb-cargo.lock"
        with lock_path.open("w") as held, lock_path.open("r") as unlocked:
            fcntl.flock(held, fcntl.LOCK_EX)
            result = self.run_sweep("--sb-cargo-lock-fd", str(unlocked.fileno()),
                                    pass_fds=(unlocked.fileno(),))
            self.assertNotEqual(result.returncode, 0)
            self.assertTrue(self.old.exists())
            result = self.run_sweep("--sb-cargo-lock-fd", str(held.fileno()),
                                    pass_fds=(held.fileno(),))
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertFalse(self.old.exists())
            with self.assertRaises(BlockingIOError):
                fcntl.flock(unlocked, fcntl.LOCK_EX | fcntl.LOCK_NB)


if __name__ == "__main__":
    unittest.main()
