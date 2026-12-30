"""Switch the lighting mode of a file with finished Game match materials (WOR-3858). A unittest in Blender:

``blender -b --factory-startup --python-exit-code 1 --python lighting_switch_blender_probe.py -- <folder>``

The package is the synthetic ship of ``probe_package.py`` with a room: two probes whose boxes overlap, an Ambient
light, a fog volume in the light of the probes and one outside it. ``make_file`` writes the fog objects, the
materials and their table as the exporter does. The add-on makes no material.
"""
from __future__ import annotations

import json
import math
import re
import sys
import unittest
from itertools import product
from pathlib import Path
from unittest import mock

import bpy
from mathutils import Matrix, Vector

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS.parent), str(TESTS)]
import probe_package as ship  # noqa: E402
import starbreaker_addon  # noqa: E402
from starbreaker_addon import ui  # noqa: E402
from starbreaker_addon.manifest import PackageBundle  # noqa: E402
from starbreaker_addon.runtime import game_match_table, package_passes  # noqa: E402
from starbreaker_addon.runtime.importer.environment_probes import probe_frame  # noqa: E402
from starbreaker_addon.runtime.lamp_camera_fade import CAMERA_FADE_NODE  # noqa: E402
from starbreaker_addon.runtime.material_handoff import MODE_STEPS  # noqa: E402
from starbreaker_addon.runtime.container_scope import own_objects  # noqa: E402

FOLDER = Path(sys.argv[sys.argv.index("--") + 1]).resolve()
SOURCE = FOLDER / "export/Packages/ship/scene.blend"
TABLE, REGISTRY = "starbreaker_game_match_materials", "starbreaker_game_match_registry"
PROBE_ID, FOG_ID, LIT = "starbreaker_env_probe_id", "starbreaker_fog_volume_id", "starbreaker_fog_volume_ambient"
PROBE_REPORT, FOG_REPORT = "starbreaker_env_probe_report", "starbreaker_fog_volume_report"
GAME_MATCH, REALISTIC = "GAME_MATCH", "REALISTIC"
CONTAINER = Matrix.Translation((2.0, -1.0, 0.5)) @ Matrix.Rotation(math.radians(30), 4, "Z")
MIST, DRY = "0:id-mist", "0:id-dry"
#: Where the user puts the ship. A turn changes which meshes the world axes of a box reach (``beside``).
MOVES = {"moved": Matrix.Translation((30.0, -4.0, 2.0)), "turned": Matrix.Rotation(math.radians(15), 4, "Z"),
         "moved and turned": Matrix.Translation((-7.0, 90.0, 3.0)) @ Matrix.Rotation(2.0, 4, (1.0, 2.0, 3.0))}


def probe(name: str, position: list[float], size: list[float]) -> dict:
    return {"name": name, "entity_id": f"id-{name}", "position": position, "rotation": [1.0, 0.0, 0.0, 0.0],
            "box_size_m": size, "attenuation_falloff_max": 0.3, "affects_this_area_only": True, "active": True, "runtime": False, "active_state": "on",
            "intensity": 1.5, "color": [0.5, 1.0, 1.0], "specular_multiplier": 1.0, "sort_priority": 0,
            "specular_cube": "Data/cube.exr", "diffuse_cube": "Data/cube.exr", "cube_layout": "dds_faces_stacked_y"}


def fog(name: str, x: float) -> dict:
    size = dict.fromkeys("xyz", 1.0)
    return {"name": name, "entity_id": f"id-{name}", "position": [x, 0.0, 1.0], "rotation": [1.0, 0.0, 0.0, 0.0],
            "params": {"active": True, "volumeType": 1, "size": size, "color": dict.fromkeys("rgb", 0.5),
                       "globalDensity": 5.0, "softEdges": 0.5, "densityOffset": 0.0, "densityNoiseOffset": 1.0}}


def objects(root, prop: str) -> dict:
    return {obj[prop]: obj for obj in own_objects(root) if obj.get(prop)}


def shown(root, prop: str) -> dict:
    return {key: obj.material_slots[0].material.name for key, obj in objects(root, prop).items()}


def plain(text: str | None) -> str | None:
    """With no Blender number: a duplicate has the names of the first ship with one."""
    return re.sub(r"\.\d{3}\b", "", text) if text is not None else None


def lamp_look(lamp) -> dict:
    """The shadow and the camera fade: which lamp its distance follows, and if the fade reaches the light."""
    tree = lamp.data.node_tree
    drivers = tree.animation_data.drivers if tree.animation_data else ()
    follows = {variable.targets[0].id == lamp for curve in drivers for variable in curve.driver.variables if variable.name[0] == "l"}
    return {"shadow": lamp.data.use_shadow, "fade follows itself": follows,
            "fade links on": [not link.is_muted for link in tree.links if link.from_node.name == CAMERA_FADE_NODE]}


def look(root) -> dict:
    """The boxes and the fog of the package with their materials, and the visibility of the other objects."""
    rows = {}
    for prop in (PROBE_ID, FOG_ID):
        for key, obj in objects(root, prop).items():
            material = obj.material_slots[0].material
            rows[key] = (plain(obj.name), material.name, ship.digest(material), obj.get(LIT), len(obj.data.vertices))
    rows["others"] = {plain(obj.name): (obj.visible_diffuse, obj.visible_glossy) for obj in own_objects(root)
                      if not obj.get(PROBE_ID)}
    rows["lamps"] = {plain(obj.name): lamp_look(obj) for obj in own_objects(root) if obj.type == "LIGHT"}
    fogs = json.loads(plain(root[FOG_REPORT]))
    # Of the scene when the pass of this ship ran: another ship can still have the other mode then. So read the world.
    del fogs["world_hidden_from_volume_scatter"]
    rows["reports"] = [plain(root.get(PROBE_REPORT)), fogs]
    rows["world lights the fog"] = bpy.context.scene.world.cycles_visibility.scatter
    return rows


def places(root) -> dict:
    """The boxes and the fog as seen from the package root."""
    home = root.matrix_world.inverted()
    return {key: home @ obj.matrix_world for prop in (PROBE_ID, FOG_ID) for key, obj in objects(root, prop).items()}


def lit_objects(root) -> dict:
    """The objects that each probe box lights."""
    return {key: set(box.light_linking.receiver_collection.objects) for key, box in objects(root, PROBE_ID).items()}


def duplicate(root, linked: bool = False):
    """What Shift D does with the whole ship, or Alt D (``linked``: both ships share the lamp data). The root of the copy."""
    bpy.ops.object.select_all(action="DESELECT")
    for obj in [root, *root.children_recursive]:
        obj.select_set(True)
    bpy.context.view_layer.objects.active = root
    bpy.ops.object.duplicate(linked=linked)
    bpy.context.view_layer.update()
    return bpy.context.view_layer.objects.active


def link_duplicates_as_the_timer() -> list[str]:
    """Blender in the background runs no timer. The lines that the user gets."""
    assert bpy.app.timers.is_registered(ui._duplicates_timer)
    bpy.app.timers.unregister(ui._duplicates_timer)
    with mock.patch.object(ui.old_export_ui, "show_lines") as show:
        ui._duplicates_timer()
    bpy.context.view_layer.update()
    return [line for call in show.call_args_list for line in call.args[0]]


def switch(mode: str) -> None:
    bpy.context.scene.starbreaker_lighting_mode = mode
    bpy.context.view_layer.update()


def unmarked(name: str):
    """The exporter puts no mark on these materials, so a mark must not be needed."""
    material = ship.new_material(name, [0.5, 0.5, 0.5])
    del material[ship.WRITER]
    return material


def add_child(anchor, name: str, size: float):
    """A cube of ``size`` metres below the anchor."""
    half = 0.5 * size
    corners = [(x, y, z) for x in (-half, half) for y in (-half, half) for z in (-half, half)]
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata(corners, [], [(0, 1, 3, 2), (4, 6, 7, 5), (0, 4, 5, 1), (2, 3, 7, 6), (0, 2, 6, 4), (1, 5, 7, 3)])
    obj = bpy.data.objects.new(name, mesh)
    anchor.users_collection[0].objects.link(obj)
    obj.parent = anchor
    return obj


def add_room(root, interior) -> None:
    anchor = ship.add_anchor(root, interior, 0)
    anchor.matrix_world = CONTAINER
    wall = add_child(anchor, "wall", 1.0)
    wall.matrix_local = probe_frame(interior.environment_probes[0])
    beside = add_child(anchor, "beside", 0.1)  # just outside the larger box, by the axes of the world
    beside.matrix_world = Matrix.Translation(CONTAINER @ probe_frame(interior.environment_probes[1]).translation + Vector((4.5, 0.0, 0.0)))
    lamp = bpy.data.objects.new("lamp", bpy.data.lights.new("lamp", "POINT"))
    lamp.data.use_nodes = True
    anchor.users_collection[0].objects.link(lamp)
    lamp.parent = anchor
    for record in interior.fog_volumes:
        obj = add_child(anchor, f"fog_{record.name}", 2.0)  # the unit shape
        obj.matrix_local = probe_frame(record) @ Matrix.Scale(0.5, 4)
        obj[FOG_ID] = f"0:{record.raw['entity_id']}"
        obj.data.materials.append(unmarked(f"fog_{record.name}"))
    bpy.context.view_layer.update()
    numbers = {"0:id-near": 0, "0:id-far": 1, MIST: 2}
    root[REGISTRY] = ship.registry_text("SB Game Match Materials", {str(number): unmarked(f"lit {key}") for key, number in numbers.items()})
    root[TABLE] = json.dumps({
        "schema": game_match_table.TABLE_SCHEMA, "moves_with_ship": True,
        "places": [[0, [value for row in list(anchor.matrix_world)[:3] for value in row]]],
        "environment_probes": [["0:id-near", 0], ["0:id-far", 1]], "fog_volumes": [[MIST, 2]]})


def make_file() -> dict:
    """Write ``SOURCE``. Gives the look of both modes."""
    scene = ship.export(FOLDER / "export")
    light = {"name": "glow", "light_type": "Ambient", "semantic_light_kind": "ambient_proxy", "position": [0.0, 0.0, 0.0],
             "rotation": [1.0, 0.0, 0.0, 0.0], "radius": 9.0, "active_state": "on",
             "states": {"on": {"intensity_raw": 1.0, "color": [2.0, 1.0, 0.5]}}}
    lamp = {**light, "name": "lamp", "light_type": "Omni", "semantic_light_kind": "point", "shadow_casting": False,
            "fade_min_distance_m": 0.0, "fade_min_fade_m": 5.0}
    ship.write_json(scene, {**json.loads(scene.read_text(encoding="utf-8")), "interiors": [{
        "name": "cabin", "container_transform": [list(column) for column in CONTAINER.transposed()],
        "environment_probes": [probe("near", [0.5, 0.0, 1.0], [3.0, 4.0, 3.0]), probe("far", [0.8, 0.0, 0.9], [6.0, 7.0, 6.0])],
        "lights": [light, lamp], "placements": [], "fog_volumes": [fog("mist", 0.5), fog("dry", 90.0)]}]})
    root, _mesh = ship.ship(scene)
    add_room(root, PackageBundle.load(scene).scene.interiors[0])
    switch(GAME_MATCH)
    built = {GAME_MATCH: look(root), "places": places(root)}
    assert shown(root, PROBE_ID) == {"0:id-near": "lit 0:id-near", "0:id-far": "lit 0:id-far"}, built
    assert shown(root, FOG_ID) == {MIST: f"lit {MIST}", DRY: "fog_dry"}, built
    assert json.loads(objects(root, FOG_ID)[MIST][LIT])["ambient_lights"] == ["glow"], built
    assert built[GAME_MATCH]["lamps"] == {"lamp": {"shadow": False, "fade follows itself": {True}, "fade links on": [True]}}, built
    assert built[GAME_MATCH]["others"]["wall"] == (False, False), built
    assert built[GAME_MATCH]["others"]["beside"] == (True, True), built
    switch(REALISTIC)
    built[REALISTIC] = look(root)
    assert shown(root, PROBE_ID) == {}, built
    assert shown(root, FOG_ID) == {MIST: "fog_mist", DRY: "fog_dry"}, built
    assert set(built[REALISTIC]["others"].values()) == {(True, True)}, built
    assert (built[GAME_MATCH]["world lights the fog"], built[REALISTIC]["world lights the fog"]) == (False, True), built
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

    def check_no_light_of_the_probes(self, reason: str) -> None:
        """Game match with no usable material: no box, the Realistic fog, and the reports say why."""
        self.assertEqual((shown(self.root, PROBE_ID), shown(self.root, FOG_ID)), ({}, {MIST: "fog_mist", DRY: "fog_dry"}))
        self.assertEqual(look(self.root)["others"], self.built[REALISTIC]["others"])
        self.assertEqual(json.loads(self.root[PROBE_REPORT])["skipped"], {"near": reason, "far": reason})
        fogs = {row["name"]: row.get("ambient_missing") for row in json.loads(self.root[FOG_REPORT])["volumes"]}
        self.assertEqual(fogs, {"mist": reason, "dry": None})

    def test_both_ways_change_no_material(self) -> None:
        materials = {m.name: ship.digest(m) for m in bpy.data.materials}
        for mode in (GAME_MATCH, REALISTIC, GAME_MATCH, REALISTIC):
            with self.subTest(mode=mode):
                switch(mode)
                self.assertEqual(look(self.root), self.built[mode])
                self.assertEqual({m.name: ship.digest(m) for m in bpy.data.materials}, materials)

    def test_a_file_saved_in_game_match_keeps_the_materials_of_both_modes(self) -> None:
        switch(GAME_MATCH)
        bpy.data.orphans_purge(do_recursive=True)
        bpy.ops.wm.save_as_mainfile(filepath=str(FOLDER / "game_match.blend"))
        self.open(FOLDER / "game_match.blend")
        self.assertEqual(package_passes.complete_package(bpy.context, self.root), set())
        for mode in (REALISTIC, GAME_MATCH):
            switch(mode)
            self.assertEqual(look(self.root), self.built[mode])

    def test_with_no_usable_material_the_rooms_stay_as_they_are(self) -> None:
        def no_table() -> None:
            del self.root[TABLE], self.root[REGISTRY]

        def no_text() -> None:
            bpy.data.texts.remove(self.root[REGISTRY])  # the user sees it in the Text Editor

        def old_schema() -> None:
            self.root[TABLE] = json.dumps({**json.loads(self.root[TABLE]), "schema": 1})

        def removed() -> None:
            for material in [m for number, m in self.root[REGISTRY].items() if number.isdecimal()]:
                bpy.data.materials.remove(material)

        for change, reason in ((no_table, game_match_table.NO_TABLE), (old_schema, game_match_table.NO_TABLE),
                               (no_text, game_match_table.NO_TABLE),
                               (removed, "material_not_in_file")):
            with self.subTest(change=change.__name__):
                self.open(SOURCE)
                change()
                materials = {m.name: ship.digest(m) for m in bpy.data.materials}
                switch(GAME_MATCH)
                self.check_no_light_of_the_probes(reason)
                self.assertEqual({m.name: ship.digest(m) for m in bpy.data.materials}, materials)

    def check_light_of_the_probes(self, root) -> None:
        self.assertEqual(look(root), self.built[GAME_MATCH])
        for key, place in places(root).items():
            for made, wanted in zip(place, self.built["places"][key]):
                self.assertLess((made - wanted).length, 1e-4, key)
        own = {obj for obj in own_objects(root) if obj.type == "MESH" and not obj.get(PROBE_ID)}
        self.assertEqual(lit_objects(root), {"0:id-near": own, "0:id-far": own})

    def test_a_ship_in_another_place_has_the_same_light(self) -> None:
        for name, move in MOVES.items():
            for mode_first in (True, False):
                with self.subTest(move=name, mode_first=mode_first):
                    self.open(SOURCE)
                    if mode_first:
                        switch(GAME_MATCH)
                    self.root.matrix_world = move @ self.root.matrix_world
                    bpy.context.view_layer.update()
                    if mode_first:
                        self.check_light_of_the_probes(self.root)  # with no pass
                        switch(REALISTIC)
                    switch(GAME_MATCH)
                    self.check_light_of_the_probes(self.root)

    def test_a_duplicate_has_the_same_light_at_its_own_place(self) -> None:
        for mode_first, linked in product((True, False), repeat=2):
            with self.subTest(mode_first=mode_first, linked=linked):
                self.open(SOURCE)
                if mode_first:
                    switch(GAME_MATCH)
                copy = duplicate(self.root, linked)
                self.assertNotEqual(copy, self.root)
                copy.matrix_world = MOVES["moved and turned"] @ copy.matrix_world
                bpy.context.view_layer.update()
                if mode_first:
                    self.assertEqual(link_duplicates_as_the_timer(), [])
                    self.assertFalse(package_passes.link_duplicates(bpy.context))
                else:
                    switch(GAME_MATCH)
                for root in (self.root, copy):
                    self.check_light_of_the_probes(root)

    def test_a_duplicate_keeps_its_own_realistic_fog(self) -> None:
        """Both ships point at one text, and the user gave the fog of the copy another material."""
        copy = duplicate(self.root)
        slot = objects(copy, FOG_ID)[MIST].material_slots[0]
        slot.link, slot.material = "OBJECT", unmarked("green mist")
        switch(GAME_MATCH)
        switch(REALISTIC)
        self.assertEqual([shown(root, FOG_ID)[MIST] for root in (self.root, copy)], ["fog_mist", "green mist"])

    def test_a_ship_parented_under_another_ship_keeps_its_own_light(self) -> None:
        # In the same place, so the boxes of each ship reach the meshes of the other one. The passes run by name.
        for copy_is_below in (True, False):
            with self.subTest(copy_is_below=copy_is_below):
                self.open(SOURCE)
                switch(GAME_MATCH)
                copy = duplicate(self.root)
                carrier, below = (self.root, copy) if copy_is_below else (copy, self.root)
                room = next(obj for obj in own_objects(carrier) if obj.type == "EMPTY" and obj.name.startswith("interior_"))
                place = below.matrix_world.copy()
                below.parent = room
                below.matrix_world = place
                bpy.context.view_layer.update()
                self.assertEqual(link_duplicates_as_the_timer(), [])
                for step in ("duplicate", "switch"):
                    with self.subTest(step=step):
                        self.assertFalse(package_passes.link_duplicates(bpy.context))
                        for root in (self.root, copy):
                            self.check_light_of_the_probes(root)
                    switch(REALISTIC)
                    for root in (self.root, copy):
                        self.assertEqual(look(root), self.built[REALISTIC])
                    switch(GAME_MATCH)

    def test_a_duplicate_that_fails_does_not_stop_the_others(self) -> None:
        switch(GAME_MATCH)
        copies = [duplicate(self.root), duplicate(self.root)]
        copies[0]["starbreaker_scene_path"] = str(FOLDER / "gone.json")
        lines = link_duplicates_as_the_timer()
        self.assertEqual([line.split(":")[0] for line in lines], [copies[0].name])
        for root in (self.root, copies[1]):
            self.check_light_of_the_probes(root)
        # It does not light the rooms of the first ship, and the next object that comes in gives no second message.
        self.assertEqual([box.light_linking.receiver_collection for box in objects(copies[0], PROBE_ID).values()], [None, None])
        self.assertFalse(package_passes.link_duplicates(bpy.context))

    def test_a_room_that_left_the_ship_takes_the_light_until_it_is_back(self) -> None:
        def no_key() -> None:
            table = json.loads(self.root[TABLE])
            del table["moves_with_ship"]
            self.root[TABLE] = json.dumps(table)
            self.root.matrix_world = MOVES["moved"] @ self.root.matrix_world

        def other_room() -> None:
            table = json.loads(self.root[TABLE])
            table["places"].append([0, [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]])
            self.root[TABLE] = json.dumps(table)

        for change in (no_key, other_room):
            with self.subTest(change=change.__name__):
                self.open(SOURCE)
                home, table = self.root.matrix_world.copy(), self.root[TABLE]
                change()
                switch(GAME_MATCH)
                self.check_no_light_of_the_probes(game_match_table.MOVED)
                self.root.matrix_world, self.root[TABLE] = home, table
                switch(REALISTIC)
                switch(GAME_MATCH)
                self.check_light_of_the_probes(self.root)

    def test_a_package_appended_into_a_scene_of_the_other_mode_gets_that_mode_on_open(self) -> None:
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
                self.assertEqual(package_passes.complete_package(bpy.context, self.root), set(MODE_STEPS))
                bpy.context.view_layer.update()
                self.assertEqual(look(self.root), self.built[scene_mode])
                self.assertEqual(package_passes.complete_package(bpy.context, self.root), set())


if __name__ == "__main__":
    suite = unittest.defaultTestLoader.loadTestsFromModule(sys.modules[__name__])
    outcome = unittest.TextTestRunner(verbosity=2).run(suite)
    report = {"good": outcome.wasSuccessful(), "run": outcome.testsRun, "blender": bpy.app.version_string}
    (FOLDER / "result.json").write_text(json.dumps(report), encoding="utf-8")
