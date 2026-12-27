"""Which closing passes a load refresh runs, from ``starbreaker_ready`` on the package root (WOR-3217)."""

from __future__ import annotations

import json
import types
import unittest
from contextlib import nullcontext
from unittest import mock

import test_package_ops as base

READY = "starbreaker_ready"
MESH_PASSES = {
    "engine_glow", "shared_glow", "pom_foreign_hosts", "projected_decals", "raised_sheets",
    "game_match", "area_lights", "skin_media",
}
OTHER_PASSES = {"holo_volumes", "environment_probes", "fog_volumes", "world", "transparent_depth"}
ALL_PASSES = MESH_PASSES | OTHER_PASSES


class PackageHandoffTests(unittest.TestCase):
    def setUp(self) -> None:
        self.ops, _bpy = base._load_package_ops()
        self.ran: list[str] = []
        self.visited: list[tuple[str, str | None]] = []
        self.keep: list[bool] = []
        self.keep_sheets: list[bool] = []
        self.reports: list[object] = []
        self.fail_in: str | None = None
        test = self

        class Importer(__import__("sys").modules["sb_pkg_test_runtime.importer"].PackageImporter):
            def rebuild_object_materials(self, obj, palette_id):
                test.visited.append((obj.name, palette_id))
                test.keep.append(self.keep_finished_slots)
                test.keep_sheets.append(getattr(self, "keep_raised_sheets", False))
                return 1 if obj["dirty"] else 0

            def publish_translation_report(self, exporter_report=None):
                test.reports.append(exporter_report)

        def call(name):
            def run(*_args):
                test.ran.append(name)
                if name == test.fail_in:
                    raise RuntimeError("synthetic")
            return run

        self.assertEqual(set(self.ops._PACKAGE_PASS_CALLS), ALL_PASSES)
        for target, name, value in (
            (__import__("sys").modules["sb_pkg_test_runtime.importer"], "PackageImporter", Importer),
            (self.ops, "_PACKAGE_PASS_CALLS", {name: call(name) for name in ALL_PASSES}),
            (self.ops, "_suspend_heavy_viewports", nullcontext),
            (self.ops, "_temporary_object_mode", nullcontext),
            (self.ops, "_load_package_from_root", lambda _root: types.SimpleNamespace(
                load_material_sidecar=lambda _path: types.SimpleNamespace(
                    submaterials=[types.SimpleNamespace(index=0, submaterial_name="Mat_A")]))),
        ):
            patch = mock.patch.object(target, name, value)
            patch.start()
            self.addCleanup(patch.stop)

    def root(self, ready=None, dirty=(), clean=("clean",)):
        root = base.FakeObject("Root", starbreaker_package_root=True)
        if ready is not None:
            root[READY] = ready if isinstance(ready, str) else json.dumps(ready)
        for name in (*clean, *dirty):
            mesh = base.FakeObject(name, starbreaker_material_sidecar="mesh.materials.json", dirty=name in dirty)
            mesh.type, mesh.parent = "MESH", root
            mesh.data = base.FakeMeshData(base.FakeUVLayers(["UVMap"]))
            material = base.FakeMaterial("mesh_mtl_Mat_A_00")
            if name not in dirty:
                material.node_tree = base.FakeNodeTree(1.0)
            mesh.material_slots = [base.FakeSlot(material)]
            root.children.append(mesh)
        return root

    def load(self, root, palette_id=None, mode="REALISTIC", **kwargs):
        """As the load timer: the objects with an empty slot are the target."""
        targets = [obj for obj in root.children if obj["dirty"]]
        return self.ops.refresh_materials_for_package_root(
            types.SimpleNamespace(view_layer=base.FakeViewLayer(), scene=types.SimpleNamespace(starbreaker_lighting_mode=mode)),
            root, palette_id,
            only_unloaded=True, target_objects=targets, **kwargs)

    def versions(self, passes):
        return {step.name: step.version for step in self.ops.PACKAGE_PASSES if step.name in passes}

    def ready(self, *passes, materials=1):
        return {"schema": 1, "materials": materials, "passes": self.versions(passes)}

    def test_a_file_with_no_mark_works_as_before(self) -> None:
        root = self.root(dirty=("dirty",))
        self.assertTrue(self.ops.package_root_needs_material_refresh(root))
        self.assertFalse(self.ops.package_root_needs_material_refresh(self.root()))
        self.load(root)
        self.assertEqual(self.visited, [("dirty", None)])
        self.assertEqual(self.ran, [step.name for step in self.ops.PACKAGE_PASSES])
        self.assertNotIn(READY, root)
        self.assertEqual(self.reports, [None])

    def test_the_passes_run_in_the_order_of_the_dependencies(self) -> None:
        seen = {"materials"}
        for step in self.ops.PACKAGE_PASSES:
            self.assertLessEqual(set(step.needs), seen, step.name)
            seen.add(step.name)

    def test_every_slot_finished_runs_only_the_missing_passes(self) -> None:
        root = self.root(self.ready(*(ALL_PASSES - {"fog_volumes", "world"})))
        self.assertTrue(self.ops.package_root_needs_material_refresh(root))
        self.load(root)
        self.assertEqual((self.visited, self.ran), ([], ["fog_volumes", "world"]))
        self.assertEqual(self.reports, [], "the exporter's report stays")
        self.assertEqual(json.loads(root[READY]), self.ready(*ALL_PASSES))
        self.assertFalse(self.ops.package_root_needs_material_refresh(root))

    def test_a_package_in_a_scene_of_the_other_lighting_mode_has_open_steps(self) -> None:
        # WOR-3858: appended into the scene, so no switch of the mode gave it its probe boxes.
        handoff = __import__("sys").modules["sb_pkg_test_runtime.material_handoff"]
        root = self.root(self.ready(*ALL_PASSES))
        for mode in ("GAME_MATCH", "REALISTIC"):
            with self.subTest(mode=mode):
                self.ran.clear()
                self.assertTrue(handoff.has_unfinished_steps(root, mode))
                self.load(root, mode=mode)
                self.assertEqual(self.ran, ["game_match", "environment_probes", "fog_volumes", "area_lights"])
                self.assertFalse(handoff.has_unfinished_steps(root, mode))
        self.assertEqual(json.loads(root[READY]), self.ready(*ALL_PASSES))

    def test_a_pass_that_runs_runs_the_finished_ones_that_need_it(self) -> None:
        self.load(self.root(self.ready(*(ALL_PASSES - {"pom_foreign_hosts"}))))
        self.assertEqual(self.ran, ["pom_foreign_hosts", "projected_decals", "raised_sheets", "game_match", "area_lights"])

    def test_an_empty_slot_runs_the_finished_passes_that_need_the_materials(self) -> None:
        root = self.root(self.ready(*ALL_PASSES), dirty=("dirty",))
        self.load(root)
        self.assertEqual(self.visited, [("dirty", None)])
        self.assertEqual(self.keep, [True])
        self.assertEqual(set(self.ran), MESH_PASSES)
        self.assertEqual(json.loads(root[READY]), self.ready(*ALL_PASSES))

    def test_an_open_per_object_step_visits_each_object_and_keeps_its_palette(self) -> None:
        root = self.root(self.ready(*ALL_PASSES, materials=None), dirty=("dirty",))
        clean = next(obj for obj in root.children if obj.name == "clean")
        clean["starbreaker_palette_id"] = "palette/interior"
        self.load(root, "palette/paint")
        self.assertCountEqual(self.visited, [("clean", "palette/interior"), ("dirty", "palette/paint")])
        self.assertEqual(clean["starbreaker_palette_id"], "palette/interior")
        self.assertEqual(json.loads(root[READY]), self.ready(*ALL_PASSES))

    def test_the_exporter_s_fog_and_holograms_stay_when_the_materials_are_not_finished(self) -> None:
        root = self.root(self.ready("fog_volumes", "holo_volumes", materials=None), dirty=("dirty",))
        self.load(root)
        self.assertEqual(set(self.ran), ALL_PASSES - {"fog_volumes", "holo_volumes"})

    def test_the_exporter_s_hosts_over_other_objects_stay_in_the_first_load_only(self) -> None:
        """It bound them with the slots that it left to the add-on (WOR-3848)."""
        root = self.root(self.ready("pom_foreign_hosts", materials=None), dirty=("dirty",))
        self.load(root)
        self.assertEqual(set(self.ran), ALL_PASSES - {"pom_foreign_hosts"})
        self.assertEqual(json.loads(root[READY]), self.ready(*ALL_PASSES))

        self.ran.clear()  # a slot that is empty later: its object is built again
        self.load(root)
        self.assertIn("pom_foreign_hosts", self.ran)

    def test_an_outfit_change_with_the_meshes_of_the_exporter_keeps_only_the_hosts(self) -> None:
        """Their pass can find another host than the exporter (WOR-4064)."""
        root = self.root(self.ready(*ALL_PASSES), dirty=("dirty",))
        self.load(root, hosts_are_done=True)
        self.assertEqual(set(self.ran), MESH_PASSES - {"pom_foreign_hosts"})
        self.assertEqual(json.loads(root[READY]), self.ready(*ALL_PASSES))

        self.ran.clear()  # a stale material: the step takes the faces out of its clone
        root = self.root(self.ready(*ALL_PASSES), dirty=("dirty",))
        root.children[0].material_slots[0].material["starbreaker_material_writer"] = "exporter:0"
        self.load(root, hosts_are_done=True)
        self.assertIn("pom_foreign_hosts", self.ran)

    def test_the_exporter_s_projected_decals_stay_with_its_hosts(self) -> None:
        """It drew them on the materials that it finished (WOR-3849)."""
        root = self.root(self.ready("pom_foreign_hosts", "projected_decals", materials=None), dirty=("dirty",))
        self.load(root)
        self.assertEqual(set(self.ran), ALL_PASSES - {"pom_foreign_hosts", "projected_decals"})
        self.assertEqual(json.loads(root[READY]), self.ready(*ALL_PASSES))

        # The add-on binds the hosts: the decals draw on the meshes of that pass.
        self.ran.clear()
        self.load(self.root(self.ready("projected_decals", materials=None), dirty=("dirty",)))
        self.assertEqual(set(self.ran), ALL_PASSES)

    def test_the_exporter_s_raised_sheets_stay_with_its_decals(self) -> None:
        """It raised them on the decal meshes too, and no slot of a sheet is built (WOR-3850)."""
        exporter = ("pom_foreign_hosts", "projected_decals", "raised_sheets")
        root = self.root(self.ready(*exporter, materials=None), dirty=("dirty",))
        self.load(root)
        self.assertEqual(set(self.ran), ALL_PASSES - set(exporter))
        self.assertEqual(self.keep_sheets, [True, True])
        self.assertEqual(json.loads(root[READY]), self.ready(*ALL_PASSES))

        # The add-on draws the decals or binds the hosts: the sheets are raised again, and their slots are built.
        for left in (exporter[1:], (exporter[0], exporter[2])):
            with self.subTest(finished=left):
                self.ran.clear()
                self.keep_sheets.clear()
                self.load(self.root(self.ready(*left, materials=None), dirty=("dirty",)))
                self.assertIn("raised_sheets", self.ran)
                self.assertEqual(self.keep_sheets, [False, False])

    def test_a_raised_sheet_with_an_old_group_opens_the_passes(self) -> None:
        """The copy has no mark, and its material can be in no slot."""
        root = self.root(self.ready("pom_foreign_hosts", "projected_decals", "raised_sheets", materials=None))
        root.children[0].material_slots[0].material["starbreaker_raised_sheet_source"] = "hull"
        handoff = __import__("sys").modules["sb_pkg_test_runtime.material_handoff"]
        with mock.patch.object(handoff, "_has_old_group", lambda _tree: True):
            self.load(root)
        self.assertEqual(set(self.ran), ALL_PASSES)

    def test_the_exporter_s_lamps_stay_with_its_meshes(self) -> None:
        """It found the blockers of the lamps with all meshes near them (WOR-3851)."""
        mesh_passes = ("pom_foreign_hosts", "projected_decals")
        root = self.root(self.ready(*mesh_passes, "area_lights", materials=None), dirty=("dirty",))
        self.load(root)
        self.assertEqual(set(self.ran), ALL_PASSES - {*mesh_passes, "area_lights"})
        self.assertEqual(json.loads(root[READY]), self.ready(*ALL_PASSES))

        # The add-on makes the decal meshes, which the rays of a lamp can meet.
        for missing in mesh_passes:
            with self.subTest(missing=missing):
                self.ran.clear()
                finished = {*mesh_passes, "area_lights"} - {missing}
                self.load(self.root(self.ready(*finished, materials=None), dirty=("dirty",)))
                self.assertIn("area_lights", self.ran)

    def test_a_stale_material_opens_the_hosts_over_other_objects(self) -> None:
        root = self.root(self.ready("pom_foreign_hosts", "projected_decals", materials=None))
        root.children[0].material_slots[0].material["starbreaker_material_writer"] = "exporter:0"
        self.load(root)
        self.assertEqual(set(self.ran), ALL_PASSES)

    def test_a_stale_card_material_opens_the_hologram_pass_and_what_needs_it(self) -> None:
        root = self.root(self.ready(*ALL_PASSES))
        card = base.FakeObject("holo_Radar_Helper", starbreaker_holo_volume_id="Radar_Helper", dirty=False)
        card.type, card.parent = "MESH", root
        material = base.FakeMaterial("SB Holo Volume Radar_Helper", starbreaker_material_writer="exporter:1")
        material.node_tree = base.FakeNodeTree(1.0)
        card.material_slots = [base.FakeSlot(material)]
        root.children.append(card)
        handoff = __import__("sys").modules["sb_pkg_test_runtime.material_handoff"]
        with mock.patch.object(handoff, "_has_old_group", lambda _tree: False):  # it needs the real importer
            self.assertFalse(self.ops.package_root_needs_material_refresh(root))
        material["starbreaker_material_writer"] = "exporter:0"
        self.assertTrue(self.ops.package_root_needs_material_refresh(root))
        self.load(root)
        self.assertEqual(self.ran, ["holo_volumes", "game_match"])

    def test_a_pass_with_a_newer_version_runs_again(self) -> None:
        import sys
        handoff = sys.modules["sb_pkg_test_runtime.material_handoff"]
        steps = tuple(s._replace(version=2) if s.name == "world" else s for s in handoff.STEPS)
        with mock.patch.object(handoff, "STEPS", steps):
            root = self.root(self.ready(*ALL_PASSES))
            self.load(root)
            self.assertEqual(self.ran, ["world"])
            self.assertEqual(json.loads(root[READY])["passes"]["world"], 2)

    def test_a_stopped_load_leaves_its_steps_open(self) -> None:
        root = self.root(self.ready(*ALL_PASSES), dirty=("dirty",))
        steps = self.ops.iter_refresh_materials_for_package_root(
            types.SimpleNamespace(view_layer=base.FakeViewLayer()), root, only_unloaded=True,
            target_objects=[root.children[1]], should_stop=lambda: True)
        list(steps)
        self.assertEqual(set(self.ran), MESH_PASSES, "the closing passes still run")
        self.assertEqual(json.loads(root[READY]), {"schema": 1, "passes": self.versions(OTHER_PASSES)})

    def test_an_error_leaves_the_steps_open(self) -> None:
        self.fail_in = "projected_decals"
        root = self.root(self.ready())
        with self.assertRaises(RuntimeError):
            self.load(root)
        self.assertEqual(json.loads(root[READY])["passes"], {})
        self.assertTrue(self.ops.package_root_needs_material_refresh(root))

    def test_a_mark_that_cannot_be_read_is_a_package_with_no_finished_step(self) -> None:
        for mark in ("not json", "[]", json.dumps({"schema": 99, "materials": 1, "passes": {"world": 1}})):
            with self.subTest(mark=mark):
                self.ran.clear()
                self.load(self.root(mark))
                self.assertEqual(set(self.ran), ALL_PASSES)

    def test_a_manual_refresh_keeps_no_slot_and_runs_every_pass(self) -> None:
        root = self.root(self.ready(*ALL_PASSES))
        self.ops.refresh_materials_for_package_root(types.SimpleNamespace(view_layer=base.FakeViewLayer()), root)
        self.assertEqual((self.visited, self.keep, set(self.ran)), ([("clean", None)], [False], ALL_PASSES))
        self.assertEqual(json.loads(root[READY]), self.ready(*ALL_PASSES))

    def test_a_manual_refresh_of_some_objects_does_not_finish_the_per_object_step(self) -> None:
        root = self.root(self.ready(materials=None))
        self.ops.refresh_materials_for_package_root(
            types.SimpleNamespace(view_layer=base.FakeViewLayer()), root, target_objects=[root.children[0]])
        self.assertIsNone(json.loads(root[READY]).get("materials"))

    def test_the_report_adds_the_built_materials_to_the_exporter_s(self) -> None:
        import sys
        exporter = {"translated": 5, "fallbacks": [], "missing_data": {"a": 1}, "missing_data_examples": {}}
        root = self.root(self.ready(*ALL_PASSES), dirty=("dirty",))
        root["starbreaker_translation_report"] = json.dumps(exporter)
        self.load(root)
        self.assertEqual(self.reports, [exporter])
        merge = sys.modules["sb_pkg_test_runtime.material_handoff"].with_exporter_report
        built = {"translated": 2, "fallbacks": [{"reason": "x"}], "missing_data": {"a": 1, "b": 1}, "missing_data_examples": {}}
        self.assertEqual(merge(exporter, built), {
            "translated": 7, "fallbacks": [{"reason": "x"}], "missing_data": {"a": 2, "b": 1}, "missing_data_examples": {}})
        self.assertIs(merge(None, built), built)

    def test_a_paint_change_lists_the_hand_made_materials_of_the_new_paint(self) -> None:
        import sys
        swap = sys.modules["sb_pkg_test_runtime.material_handoff"].with_paint_counts
        sky, water, built = ({"material": name, "reason": "x"} for name in ("sky", "water", "built"))
        start = {"translated": 7, "fallbacks": [sky, built], "missing_data": {}, "missing_data_examples": {}}
        first = {"translated": 5, "fallbacks": [sky], "missing_data": {}}
        second = {"translated": 5, "fallbacks": [water], "missing_data": {}}
        after = swap(start, first, second)
        self.assertEqual(after, {**start, "fallbacks": [water, built]}, "the material that the load built stays")
        self.assertEqual(swap(after, second, first), start)
        old_file = {"translated": 5, "missing_data": {}}
        self.assertEqual(swap(start, old_file, old_file), start, "a file from before the list keeps it")


if __name__ == "__main__":
    unittest.main()
