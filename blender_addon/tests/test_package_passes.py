"""Which passes the add-on runs on a finished package (``runtime/package_passes.py``), without Blender (WOR-3924)."""

from __future__ import annotations

import json
import sys
import types
import unittest
from unittest import mock

import fake_nodes

fake_nodes.install()

from starbreaker_addon.runtime import material_handoff as handoff  # noqa: E402
from starbreaker_addon.runtime import package_passes  # noqa: E402

READY = "starbreaker_ready"
ALL = {step.name for step in handoff.PACKAGE_PASSES}
#: The exporter does these for good: the add-on has no code for them.
EXPORTER_ONLY = {"pom_foreign_hosts", "projected_decals", "raised_sheets", "holo_volumes"}
MODE_PASSES = ["game_match", "environment_probes", "fog_volumes", "area_lights"]


def ready(*passes: str) -> dict:
    return {"schema": 1, "material_version": handoff.MATERIAL_WRITER_VERSION, "materials": 1,
            "passes": {step.name: step.version for step in handoff.PACKAGE_PASSES if step.name in passes}}


class PackagePassTests(unittest.TestCase):
    def setUp(self) -> None:
        self.ran: list[str] = []
        self.fail_in: str | None = None
        self.assertEqual(set(package_passes._CALLS), ALL - EXPORTER_ONLY)

        def call(name: str):
            def run(*_arguments) -> None:
                self.ran.append(name)
                if name == self.fail_in:
                    raise RuntimeError("synthetic")
            return run

        self.join, self.lamps_open = mock.Mock(), False
        for name, value in (
            ("_CALLS", {name: call(name) for name in package_passes._CALLS}),
            ("merge_double_groups", self.join),
            ("apply_transparent_depth", mock.Mock()),
            ("sync_parallax", mock.Mock()),
            ("sync_projected_decals", mock.Mock()),
            ("lamps_are_open", lambda _scene, _root: self.lamps_open),
        ):
            patch = mock.patch.object(package_passes, name, value)
            patch.start()
            self.addCleanup(patch.stop)

    def complete(self, root: dict, mode: str = "REALISTIC", world: object = "world", **options) -> list[str]:
        self.ran.clear()
        scene = types.SimpleNamespace(starbreaker_lighting_mode=mode, world=world)
        context = types.SimpleNamespace(scene=scene, view_layer=types.SimpleNamespace(update=lambda: None))
        self.assertEqual(package_passes.complete_package(context, root, **options), set(self.ran))
        return self.ran

    def root(self, *passes: str) -> dict:
        return {READY: json.dumps(ready(*passes))}

    def test_a_finished_package_runs_nothing(self) -> None:
        root = self.root(*ALL)
        before = dict(root)
        self.assertEqual(self.complete(root), [])
        self.assertEqual(root, before)

    def test_an_old_export_runs_nothing(self) -> None:
        # WOR-3922: the user gets a message (``old_export.py``).
        self.assertEqual(self.complete({}), [])
        self.assertEqual(self.complete({}, appended=True), [])

    def test_only_the_missing_passes_run_and_those_that_need_them(self) -> None:
        root = self.root(*(ALL - {"fog_volumes"}))
        self.assertEqual(self.complete(root), ["fog_volumes"])
        self.assertEqual(json.loads(root[READY]), ready(*ALL))
        self.assertEqual(self.complete(self.root(*(ALL - {"shared_glow"}))), ["shared_glow", "game_match"])

    def test_a_step_that_only_the_exporter_can_do_stays_open(self) -> None:
        root = self.root(*(ALL - {"raised_sheets", "world"}))
        self.assertEqual(self.complete(root), [])
        self.assertEqual(handoff.open_exporter_steps(root), ["raised_sheets", "world"])

    def test_a_scene_of_the_other_lighting_mode_runs_the_mode_passes(self) -> None:
        # WOR-3858: appended into the scene, so no switch of the mode gave it its probe boxes.
        root = self.root(*ALL)
        for mode in ("GAME_MATCH", "REALISTIC"):
            with self.subTest(mode):
                self.assertEqual(self.complete(root, mode), MODE_PASSES)
                self.assertEqual(self.complete(root, mode), [])
        self.assertEqual(json.loads(root[READY]), ready(*ALL))

    def test_an_append_joins_the_groups_and_takes_the_world_only_when_the_scene_has_none(self) -> None:
        self.assertEqual(self.complete(self.root(*ALL), appended=True), [])
        self.assertEqual(self.join.call_count, 1)
        self.assertEqual(self.complete(self.root(*ALL), world=None, appended=True), ["world"])
        self.lamps_open = True
        self.assertEqual(self.complete(self.root(*ALL), appended=True), ["area_lights"])

    def test_a_pass_that_fails_runs_again_on_the_next_open(self) -> None:
        root = self.root(*(ALL - {"environment_probes", "transparent_depth"}))
        self.fail_in = "environment_probes"
        with self.assertRaisesRegex(RuntimeError, "synthetic"):
            self.complete(root)
        self.assertEqual(self.ran, ["environment_probes"])
        self.fail_in = None
        self.assertEqual(self.complete(root), ["environment_probes", "transparent_depth"])

    def test_the_passes_are_in_the_order_of_what_they_need(self) -> None:
        seen = {handoff.MATERIALS}
        for step in handoff.PACKAGE_PASSES:
            self.assertLessEqual(set(step.needs), seen, step.name)
            seen.add(step.name)

    def test_a_change_of_parts_runs_the_passes_that_follow_the_meshes(self) -> None:
        calls = mock.Mock()
        mesh, empty = types.SimpleNamespace(type="MESH"), types.SimpleNamespace(type="EMPTY")
        modules = {f"starbreaker_addon.runtime.{name}": getattr(calls, name.replace("importer.", ""))
                   for name in ("importer.glass_panes", "importer.nodraw_faces", "instance_glow", "validators")}
        with mock.patch.dict(sys.modules, modules):
            package_passes.after_a_change_of_parts(
                types.SimpleNamespace(view_layer=types.SimpleNamespace(update=lambda: None)), self.root(*ALL), [mesh, empty])
        # NoDraw first: the glass modifier goes after it (WOR-3667).
        self.assertEqual([call for call in calls.mock_calls if call.args == (mesh,) and not call.kwargs],
                         [mock.call.nodraw_faces.hide_nodraw_faces(mesh), mock.call.glass_panes.separate_glass_panes(mesh)])
        self.assertEqual(calls.instance_glow.sync_instance_glow.call_count, 2)
        self.assertEqual(self.ran, ["engine_glow", "shared_glow", "game_match", "area_lights", "skin_media"])


class MaterialMarkTests(unittest.TestCase):
    def material(self, mark: object, nodes: int = 1) -> fake_nodes.Material:
        material = fake_nodes.Material("ship:hull")
        for _ in range(nodes):
            material.node_tree.nodes.new("ShaderNodeMath")
        if mark is not None:
            material["starbreaker_material_writer"] = mark
        return material

    def test_only_a_material_of_the_exporter_with_nodes_is_finished(self) -> None:
        current = f"exporter:{handoff.MATERIAL_WRITER_VERSION}"
        self.assertTrue(handoff.is_finished_material(self.material(current)))
        self.assertFalse(handoff.is_finished_material(self.material(current, nodes=0)))
        for mark in (None, "", "add-on", "exporter:", "exporter:x", f"exporter:{handoff.MATERIAL_WRITER_VERSION - 1}"):
            with self.subTest(mark):
                self.assertFalse(handoff.is_finished_material(self.material(mark)))

    def test_a_raised_sheet_of_the_exporter_is_finished_and_a_glow_copy_of_it_is_not(self) -> None:
        sheet = self.material(None)
        sheet["starbreaker_raised_sheet_source"] = "ship:hull"
        self.assertTrue(handoff.is_finished_material(sheet))
        self.assertFalse(handoff.is_finished_material(handoff.copy_for_addon(sheet)))


if __name__ == "__main__":
    unittest.main()
