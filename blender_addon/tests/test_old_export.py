"""Which package is an old export, and what the add-on says about it (WOR-3922), without Blender."""

from __future__ import annotations

import ast
import importlib
import json
import types
import unittest
from pathlib import Path

import test_package_ops as base

READY = "starbreaker_ready"
OLD = "This file is from an old export. Export Ship again to fix the materials."


class OldExportTests(unittest.TestCase):
    def setUp(self) -> None:
        base._load_package_ops()
        self.handoff = importlib.import_module("sb_pkg_test_runtime.material_handoff")
        self.old_export = importlib.import_module("sb_pkg_test_runtime.old_export")

    def root(self, ready=None, name="Ship"):
        root = base.FakeObject(f"StarBreaker {name}", starbreaker_package_root=True, starbreaker_package_name=name)
        if ready is not None:
            root[READY] = ready if isinstance(ready, str) else json.dumps(ready)
        return root

    def ready(self, version=None, without=(), **more):
        version = self.handoff.MATERIAL_WRITER_VERSION if version is None else version
        passes = {step.name: step.version for step in self.handoff.PACKAGE_PASSES if step.name not in without}
        return {"schema": 1, "material_version": version, "materials": 1, "passes": passes, **more}

    def test_a_file_with_no_version_or_an_older_one_is_old(self) -> None:
        no_version = self.ready()
        del no_version["material_version"]
        for name, ready in (("no mark", None), ("not readable", "{"), ("no version", no_version),
                            ("text", self.ready("1")), ("older", self.ready(self.handoff.MATERIAL_WRITER_VERSION - 1))):
            with self.subTest(name):
                root = self.root(ready)
                self.assertTrue(self.old_export.is_old_export(root))
                self.assertEqual(self.old_export.messages([root]), [OLD])
                self.assertEqual(self.old_export.refusal(root), OLD)

    def test_a_finished_file_says_nothing(self) -> None:
        for name, ready in (("current", self.ready()), ("newer", self.ready(self.handoff.MATERIAL_WRITER_VERSION + 1)),
                            ("saved in Game match", self.ready(lighting_mode="GAME_MATCH"))):
            with self.subTest(name):
                self.assertEqual(self.old_export.messages([self.root(ready)]), [])
                self.assertIsNone(self.old_export.refusal(self.root(ready)))
        self.assertIsNone(self.old_export.refusal(None))

    def test_a_step_that_the_exporter_left_open_is_not_an_old_export(self) -> None:
        root = self.root(self.ready(without=("world", "fog_volumes")))
        self.assertIsNone(self.old_export.refusal(root))
        (line,) = self.old_export.messages([root])
        self.assertIn("(fog_volumes, world)", line)
        self.assertIn("fault of the exporter", line)
        self.assertNotIn("old export", line)

    def test_a_part_that_the_exporter_lost_in_a_finished_step_is_a_fault_too(self) -> None:
        # WOR-4285: the add-on runs these steps itself, so their marks say nothing of what the file does not have.
        root = self.root(self.ready(unfinished=["fog_volumes"]))
        for _ in range(2):
            (line,) = self.old_export.messages([root])
            self.assertIn("(fog_volumes)", line)
            self.handoff.set_steps_finished(root, {"fog_volumes"}, False)
            self.handoff.set_steps_finished(root, {"fog_volumes"}, True)
            self.handoff.set_package_mode(root, "GAME_MATCH")

    def test_the_timer_of_the_message_ends_with_and_without_a_message(self) -> None:
        # WOR-4563: Blender prints an error for a timer that returns something else than None or a number.
        path = Path(__file__).resolve().parents[1] / "starbreaker_addon/old_export_ui.py"
        tree = ast.parse(path.read_text(encoding="utf-8"))
        tree.body = [node for node in tree.body if getattr(node, "name", "") == "_announce_later"]
        for lines in ([], [OLD]):
            with self.subTest(lines=lines):
                timers, said = [], []
                app = types.SimpleNamespace(background=False, timers=types.SimpleNamespace(
                    register=lambda callback, **_when: timers.append(callback)))
                space = {"bpy": types.SimpleNamespace(app=app), "forget": lambda: None,
                         "announce": lambda roots: said.append(roots) or lines}
                exec(compile(tree, str(path), "exec"), space)  # noqa: S102
                space["_announce_later"](lambda: ["ship"])
                self.assertEqual([timer() for timer in timers], [None])
                self.assertEqual(said, [["ship"]])

    def test_the_version_stays_when_the_add_on_writes_its_marks(self) -> None:
        root = self.root(self.ready(without=("world",)))
        self.handoff.set_steps_finished(root, {"world"}, True)
        self.handoff.set_package_mode(root, "GAME_MATCH")
        self.assertEqual(self.old_export.messages([root]), [])

    def test_two_packages_of_which_one_is_old(self) -> None:
        self.assertEqual(self.old_export.messages([self.root(self.ready(), "New"), self.root(), self.root()]), [OLD])


if __name__ == "__main__":
    unittest.main()
