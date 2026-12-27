"""Switch the lighting mode of a file with finished Game match materials (WOR-3858). A unittest in Blender:

``blender -b --factory-startup --python-exit-code 1 --python lighting_switch_blender_probe.py -- <folder>``

The package is the synthetic ship of ``material_handoff_blender_probe.py`` with a room: two probes whose
boxes overlap, an Ambient light, a fog volume in the light of the probes and one outside it. The add-on
builds the materials one time (the old way); ``finish`` then puts them in the table as the exporter does.
"""
from __future__ import annotations

import json
import sys
import unittest
from pathlib import Path
from unittest import mock

import bpy
import numpy as np
from mathutils import Matrix

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS.parent), str(TESTS), str(TESTS.parent / "scripts")]
import environment_probe_blender_probe as room  # noqa: E402
import material_handoff_blender_probe as ship  # noqa: E402
import paint_table_from_addon as maker  # noqa: E402
import starbreaker_addon  # noqa: E402
from starbreaker_addon.manifest import PackageBundle  # noqa: E402
from starbreaker_addon.runtime import game_match_table, package_ops  # noqa: E402
from starbreaker_addon.runtime.importer import PackageImporter, environment_probes, fog_volumes  # noqa: E402

FOLDER = Path(sys.argv[sys.argv.index("--") + 1]).resolve()
SOURCE = FOLDER / "export/Packages/ship/scene.blend"
TABLE, REGISTRY = "starbreaker_game_match_materials", "starbreaker_game_match_registry"
PROBE_ID, FOG_ID, LIT = "starbreaker_env_probe_id", "starbreaker_fog_volume_id", "starbreaker_fog_volume_ambient"
GAME_MATCH, REALISTIC = "GAME_MATCH", "REALISTIC"
DONE = {"schema": 1, "materials": 1, "passes": ship.PASSES}
BUILDERS = ((environment_probes, "build_fill_material"), (fog_volumes, "_fog_material"),
            (environment_probes, "_bake_image"), (fog_volumes, "_bake_image"))


def fog(name: str, x: float) -> dict:
    size = dict.fromkeys("xyz", 1.0)
    return {"name": name, "entity_id": f"id-{name}", "position": [x, 0.0, 1.0], "rotation": [1.0, 0.0, 0.0, 0.0],
            "params": {"active": True, "volumeType": 1, "size": size, "color": dict.fromkeys("rgb", 0.5),
                       "globalDensity": 5.0, "softEdges": 0.5, "densityOffset": 0.0, "densityNoiseOffset": 1.0}}


def objects(root, prop: str) -> dict:
    return {obj[prop]: obj for obj in root.children_recursive if obj.get(prop)}


def look(root) -> dict:
    """The boxes and the fog of the package with their materials, and the visibility of the other objects."""
    rows = {}
    for prop in (PROBE_ID, FOG_ID):
        for key, obj in objects(root, prop).items():
            material = obj.material_slots[0].material
            rows[key] = (obj.name, maker.digest(material), [round(v, 5) for row in obj.matrix_world for v in row],
                         obj.get(LIT), len(obj.data.vertices))
    rows["others"] = {obj.name: (obj.visible_diffuse, obj.visible_glossy) for obj in root.children_recursive
                      if not obj.get(PROBE_ID)}
    rows["reports"] = [root.get(name) for name in ("starbreaker_env_probe_report", "starbreaker_fog_volume_report")]
    return rows


def switch(mode: str) -> None:
    bpy.context.scene.starbreaker_lighting_mode = mode
    bpy.context.view_layer.update()


def finish(root) -> None:
    """From the add-on's Game match state: the table of the exporter, then the Realistic mode of its file."""
    registry, table = {}, {"schema": game_match_table.TABLE_SCHEMA, "places": [], "environment_probes": [], "fog_volumes": []}
    for part, prop in (("environment_probes", PROBE_ID), ("fog_volumes", FOG_ID)):
        for key, obj in objects(root, prop).items():
            if part == "fog_volumes" and not obj.get(LIT):
                continue
            table[part].append([key, len(registry)])
            registry[str(len(registry))] = obj.material_slots[0].material
    anchor = next(obj for obj in root.children_recursive if obj.name.startswith("interior_"))
    table["places"].append([0, [v for row in list(anchor.matrix_world)[:3] for v in row]])
    root[REGISTRY], root[TABLE] = registry, json.dumps(table)
    switch(REALISTIC)
    # The exporter puts no mark on these materials, so a mark must not be needed.
    assert not any(ship.WRITER in material for material in registry.values())


def make_file() -> dict:
    """Write ``SOURCE``. Gives the look of both modes as the add-on builds them with no table."""
    scene = ship.fixture(FOLDER / "export")
    room.write_cube(FOLDER / "export/Data/cube.exr", np.random.default_rng(1).random((6, 8, 8, 3)))
    probes = [room.probe_record("cube", diffuse_cube="Data/cube.exr", **extra) for extra in (room.FIRST, room.SECOND)]
    light = {"name": "glow", "light_type": "Ambient", "semantic_light_kind": "ambient_proxy", "position": [0.0, 0.0, 0.0],
             "rotation": [1.0, 0.0, 0.0, 0.0], "radius": 9.0, "active_state": "on",
             "states": {"on": {"intensity_raw": 1.0, "color": [2.0, 1.0, 0.5]}}}
    ship.write_json(scene, {**json.loads(scene.read_text(encoding="utf-8")), "interiors": [{
        "name": "cabin", "container_transform": room.container_rows(), "environment_probes": probes, "lights": [light],
        "placements": [], "fog_volumes": [fog("mist", 0.5), fog("dry", 90.0)]}]})
    bpy.ops.wm.read_homefile(app_template="")
    for obj in list(bpy.data.objects):
        bpy.data.objects.remove(obj, do_unlink=True)
    PackageImporter(bpy.context, PackageBundle.load(scene)).import_scene()
    root, _mesh = ship.package()
    root[ship.READY] = json.dumps(DONE)
    bpy.context.view_layer.update()
    built = {REALISTIC: look(root)}
    # Two boxes of one size: their faces are not in one plane (WOR-4181).
    halves = sorted(round(obj.matrix_world.to_scale().x, 5) for obj in objects(root, FOG_ID).values())
    assert halves == [0.5, 0.5001], halves
    switch(GAME_MATCH)
    built[GAME_MATCH] = look(root)
    assert len(objects(root, PROBE_ID)) == 2, built[GAME_MATCH]
    lit = {key: bool(obj.get(LIT)) for key, obj in objects(root, FOG_ID).items()}
    assert lit == {"0:id-mist": True, "0:id-dry": False}, lit
    finish(root)
    bpy.ops.wm.save_as_mainfile(filepath=str(SOURCE))
    return built


class SwitchTests(unittest.TestCase):
    built: dict = {}

    @classmethod
    def setUpClass(cls) -> None:
        starbreaker_addon.register()
        cls.built = make_file()

    def setUp(self) -> None:
        self.maxDiff = None
        self.open(SOURCE)

    def open(self, path: Path) -> None:
        bpy.ops.wm.open_mainfile(filepath=str(path))
        self.root, _mesh = ship.package()

    def spies(self) -> list:
        """A record of each call of a builder. Blender prints and drops an error of the switch itself."""
        calls: list = []
        for module, name in BUILDERS:
            patch = mock.patch.object(module, name, side_effect=lambda *_a, _name=name, _call=getattr(module, name), **_k:
                                      (calls.append(_name), _call(*_a, **_k))[1])
            patch.start()
            self.addCleanup(patch.stop)
        return calls

    def test_both_ways_look_as_the_old_switch_and_build_nothing(self) -> None:
        calls = self.spies()
        materials = {m.name: maker.digest(m) for m in bpy.data.materials}
        images = sorted(image.name for image in bpy.data.images)
        for mode in (GAME_MATCH, REALISTIC, GAME_MATCH, REALISTIC):
            with self.subTest(mode=mode):
                switch(mode)
                self.assertEqual(look(self.root), self.built[mode])
                self.assertEqual({m.name: maker.digest(m) for m in bpy.data.materials}, materials)
        self.assertEqual(calls, [])
        self.assertEqual(sorted(image.name for image in bpy.data.images), images)

    def test_a_file_saved_in_game_match_keeps_the_materials_of_both_modes(self) -> None:
        calls = self.spies()
        switch(GAME_MATCH)
        bpy.data.orphans_purge(do_recursive=True)
        bpy.ops.wm.save_as_mainfile(filepath=str(FOLDER / "game_match.blend"))
        self.open(FOLDER / "game_match.blend")
        self.assertFalse(package_ops.package_root_needs_material_refresh(self.root))
        for mode in (REALISTIC, GAME_MATCH):
            switch(mode)
            self.assertEqual(look(self.root), self.built[mode])
        self.assertEqual(calls, [])

    def test_an_older_file_and_a_removed_material_are_built(self) -> None:
        def no_table() -> None:
            del self.root[TABLE], self.root[REGISTRY]

        def old_schema() -> None:
            self.root[TABLE] = json.dumps({**json.loads(self.root[TABLE]), "schema": 1})

        def removed() -> None:
            for material in list(self.root[REGISTRY].values()):
                bpy.data.materials.remove(material)

        for change in (no_table, old_schema, removed):
            with self.subTest(change=change.__name__):
                self.open(SOURCE)
                change()
                calls = self.spies()
                switch(GAME_MATCH)
                self.assertEqual(look(self.root), self.built[GAME_MATCH])
                self.assertEqual(calls.count("build_fill_material"), 2)
                self.assertIn("_fog_material", calls)

    def test_a_moved_ship_gets_the_materials_of_its_new_place(self) -> None:
        place = Matrix.Translation((30.0, -4.0, 2.0)) @ Matrix.Rotation(0.7, 4, "Z")
        looks = []
        for has_table in (True, False):
            self.open(SOURCE)
            self.root.matrix_world = place @ self.root.matrix_world
            if not has_table:
                del self.root[TABLE], self.root[REGISTRY]
            switch(GAME_MATCH)
            looks.append(look(self.root))
        self.assertEqual(*looks)
        self.assertNotEqual(looks[0]["0:id-mist"][1], self.built[GAME_MATCH]["0:id-mist"][1], "the fog has a place in the world")
        # Back at its place it has the stored materials again.
        self.open(SOURCE)
        home = self.root.matrix_world.copy()
        self.root.matrix_world = place @ home
        switch(GAME_MATCH)
        self.root.matrix_world = home
        calls = self.spies()
        switch(REALISTIC)
        switch(GAME_MATCH)
        self.assertEqual((calls, look(self.root)), ([], self.built[GAME_MATCH]))

    def test_a_package_appended_into_a_game_match_scene_gets_its_boxes_on_open(self) -> None:
        for source_mode, scene_mode in ((REALISTIC, GAME_MATCH), (GAME_MATCH, REALISTIC)):
            with self.subTest(scene=scene_mode):
                self.open(SOURCE)
                switch(source_mode)
                source, path = FOLDER / "part.blend", FOLDER / "appended.blend"
                bpy.ops.wm.save_as_mainfile(filepath=str(source))
                bpy.ops.wm.read_homefile(app_template="")
                bpy.context.scene.starbreaker_lighting_mode = scene_mode
                with bpy.data.libraries.load(str(source), link=False) as (src, dst):
                    dst.objects = src.objects
                for obj in dst.objects:
                    bpy.context.scene.collection.objects.link(obj)
                bpy.ops.wm.save_as_mainfile(filepath=str(path))
                self.open(path)
                calls = self.spies()
                self.assertTrue(package_ops.package_root_needs_material_refresh(self.root))
                package_ops.refresh_materials_for_package_root(bpy.context, self.root, only_unloaded=True, target_objects=[])
                bpy.context.view_layer.update()
                self.assertEqual((calls, look(self.root)), ([], self.built[scene_mode]))
                self.assertFalse(package_ops.package_root_needs_material_refresh(self.root))


if __name__ == "__main__":
    suite = unittest.defaultTestLoader.loadTestsFromModule(sys.modules[__name__])
    outcome = unittest.TextTestRunner(verbosity=2).run(suite)
    report = {"good": outcome.wasSuccessful(), "run": outcome.testsRun, "blender": bpy.app.version_string}
    (FOLDER / "result.json").write_text(json.dumps(report), encoding="utf-8")
