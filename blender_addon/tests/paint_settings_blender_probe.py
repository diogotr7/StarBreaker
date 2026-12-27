"""Glow, wear, parallax and the lighting mode over a paint change, in Blender (WOR-3917, WOR-3918). A unittest of its own:

``blender -b --factory-startup --python-exit-code 1 --python paint_settings_blender_probe.py -- <folder>``

The ship is the one of ``paint_table_blender_probe.py`` with a paint table. Each material of each paint gets a
glow, a wear input and a record of a glow decal; ``variant`` has its own material file, as the Tyilui has. The
material builder fails in every test, unless the test is about a slot that the exporter could not finish.
"""
from __future__ import annotations

import json
import sys
import unittest
from pathlib import Path

import bpy

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS)]
import paint_table_blender_probe as paints  # noqa: E402
import material_handoff_blender_probe as ship  # noqa: E402
import starbreaker_addon  # noqa: E402
from starbreaker_addon.runtime import package_ops, paint_table  # noqa: E402
from starbreaker_addon.runtime.importer import PackageImporter  # noqa: E402
from starbreaker_addon.runtime.importer.emission_gate import GATE_LABEL  # noqa: E402
from starbreaker_addon.runtime.importer.relief_pom_host_material import _copy_node  # noqa: E402

FOLDER = paints.FOLDER
SECOND = paints.TABLE.with_name("second.blend")  # Blender cannot append from the file that is open
GLOW, WEAR = "starbreaker_shared_glow_strength", "starbreaker_wear_strength"
ENGINE, ENGINE_ON = "starbreaker_engine_glow_strength", "starbreaker_engine_glow_on"
PARALLAX = "starbreaker_translated_parallax"
MODE, TARGETS = "starbreaker_lighting_mode", "starbreaker_shared_glow_control"
OWN = 4.0  # 400 * 0.1 ** 2: the linear glow of the authored 0.1
SIDECARS = {"authored": "Data/ship.materials.json", "variant": "Data/paint.materials.json", "other": "Data/ship.materials.json"}


def glow_record(record: dict) -> dict:
    return {**record, "shader_family": "MeshDecal", "authored_attributes": [{"name": "Glow", "value": "0.1"}],
            "texture_slots": [{"slot": "TexSlot1", "export_path": "Data/textures/glows/strip.png"}]}


def finish_materials(root) -> None:
    """The inputs that the sliders set, in the materials of each paint."""
    tree = bpy.data.node_groups.new("Probe Settings", "ShaderNodeTree")
    for name in ("Emission Strength", "Instance Wear"):
        tree.interface.new_socket(name=name, in_out="INPUT", socket_type="NodeSocketFloat")
    for material in root[paints.REGISTRY].values():
        node = material.node_tree.nodes.new("ShaderNodeGroup")
        node.node_tree, node.name = tree, "probe settings"
        node.inputs["Emission Strength"].default_value = OWN
        material.node_tree.nodes.new("ShaderNodeMath").label = GATE_LABEL
        material["starbreaker_translated_wear"] = 0.0
        material["starbreaker_submaterial_json"] = json.dumps(glow_record(json.loads(material["starbreaker_submaterial_json"])))
        material["starbreaker_material_writer"] = "exporter:1"


def make_file() -> None:
    """``TABLE`` of the other probe, with these materials and glow decals in both material files."""
    paints.make_table_file()
    for name in ("ship", "paint"):
        path = FOLDER / f"export/Data/{name}.materials.json"
        data = json.loads(path.read_text(encoding="utf-8"))
        data["submaterials"] = [glow_record(record) for record in data["submaterials"]]
        ship.write_json(path, data)
    root, _mesh = ship.package()
    finish_materials(root)
    bpy.ops.wm.save_as_mainfile(filepath=str(paints.TABLE))
    bpy.ops.wm.save_as_mainfile(filepath=str(SECOND), copy=True)


def inputs(material) -> tuple[float, float]:
    node = material.node_tree.nodes["probe settings"]
    return tuple(round(node.inputs[name].default_value, 3) for name in ("Emission Strength", "Instance Wear"))


def shown(mesh) -> list:
    return [inputs(slot.material) for slot in mesh.material_slots]


def copies() -> list[str]:
    return [m.name for m in bpy.data.materials if "_glow" in m.name]


def lit(strength: float) -> float:
    return round(400.0 * (0.1 + strength) ** 2, 3)


class Case(paints.Case):
    def setUp(self) -> None:
        super().setUp()
        self.no_builder()
        self.table = {number: m for number, m in self.root[paints.REGISTRY].items()}

    def slide(self, name: str, value, root=None) -> None:
        """Move a slider of the panel with the ship selected. The panel first shows the values of that ship."""
        from starbreaker_addon import ui

        root = root or self.root
        bpy.context.view_layer.objects.active = root
        if name != MODE:
            ui._CONTROL_PROP_SYNCING = True
            setattr(bpy.context.scene, name, type(value)(0))
            ui._CONTROL_PROP_SYNCING = False
        setattr(bpy.context.scene, name, value)

    def in_row(self, paint: str, mesh=None) -> list:
        mesh = mesh or self.mesh
        root = self.root if mesh == self.mesh else package_ops.find_package_root(mesh)
        return [root[paints.REGISTRY][str(n)] for n in mesh[paints.ROW + str(list(paints.COLOURS).index(paint))]]


class GlowTests(Case):
    def test_the_slider_reaches_the_new_paint_and_no_old_copy_stays(self) -> None:
        self.slide(GLOW, 2.0)
        self.assertEqual(shown(self.mesh), [(lit(2.0), 0.0)] * 2)
        for paint in ("variant", "other", "authored", "variant", "authored"):
            with self.subTest(paint=paint):
                self.swap(paint)
                self.assertEqual(shown(self.mesh), [(lit(2.0), 0.0)] * 2)
                self.assertEqual(self.colours(), [paints.COLOURS[paint]] * 2)
                self.assertEqual(sorted(copies()), sorted({s.material.name for s in self.mesh.material_slots}))
        self.slide(GLOW, 0.0)
        self.assertEqual([slot.material for slot in self.mesh.material_slots], self.in_row("authored"))
        self.assertEqual((copies(), shown(self.mesh)), ([], [(OWN, 0.0)] * 2))

    def test_the_slider_works_after_a_paint_change(self) -> None:
        self.assertTrue(package_ops.shared_glow_control_enabled(self.root))  # the panel makes the list
        for paint in ("variant", "authored"):
            with self.subTest(paint=paint):
                self.swap(paint)
                self.slide(GLOW, 3.0)
                self.assertEqual(shown(self.mesh), [(lit(3.0), 0.0)] * 2)
                self.slide(GLOW, 0.0)
                self.assertEqual([slot.material for slot in self.mesh.material_slots], self.in_row(paint))
                self.assertTrue(package_ops.shared_glow_control_enabled(self.root))
                targets = json.loads(self.root[TARGETS])["targets"]
                self.assertEqual({t["material_sidecar"] for t in targets}, {SIDECARS[paint]})

    def test_a_swap_changes_no_material_of_the_table(self) -> None:
        before = {n: paints.maker.digest(m) for n, m in self.table.items()}
        self.slide(GLOW, 2.0)
        self.swap("variant")
        self.slide(GLOW, 0.0)
        self.assertEqual({n: paints.maker.digest(m) for n, m in self.root[paints.REGISTRY].items()}, before)

    def test_a_failed_swap_keeps_the_glow(self) -> None:
        self.slide(GLOW, 2.0)
        before = paints.state(self.root)
        real = paint_table._sync_face_modifiers
        calls: list = []

        def fail(objects):
            calls.append(1)
            if len(calls) == 1:
                raise RuntimeError("synthetic")
            return real(objects)

        with paints.mock.patch.object(paint_table, "_sync_face_modifiers", fail):
            with self.assertRaisesRegex(RuntimeError, "synthetic"):
                self.swap("variant")
        self.assertEqual(paints.state(self.root), before)

    def test_the_glow_survives_a_saved_file(self) -> None:
        self.slide(GLOW, 2.0)
        self.swap("variant")
        bpy.ops.wm.save_as_mainfile(filepath=str(FOLDER / "glow.blend"))
        bpy.ops.wm.open_mainfile(filepath=str(FOLDER / "glow.blend"))
        self.root, self.mesh = ship.package()
        self.assertFalse(package_ops.package_root_needs_material_refresh(self.root))
        self.swap("authored")
        self.assertEqual(shown(self.mesh), [(lit(2.0), 0.0)] * 2)
        self.slide(GLOW, 0.0)
        self.assertEqual([slot.material for slot in self.mesh.material_slots], self.in_row("authored"))

    def add_part_beside_the_engine(self):
        """The mesh is an engine; a second one shows the same materials and is none."""
        other = self.mesh.copy()
        other.data = self.mesh.data.copy()
        self.root.users_collection[0].objects.link(other)
        instance = json.loads(other["starbreaker_instance_json"])
        other["starbreaker_instance_json"] = json.dumps({**instance, "mesh_asset": "Data/other.blend"})
        self.root["starbreaker_engine_glow_control"] = json.dumps({"default_strength": 5.0, "targets": [
            {"mesh_asset": "Data/ship.blend", "material_sidecar": SIDECARS["authored"], "source_material_index": 0}]})
        return other

    def test_an_engine_and_a_part_that_shared_a_glow_copy_follow_their_own_slider(self) -> None:
        other = self.add_part_beside_the_engine()
        self.slide(GLOW, 2.0)
        self.assertEqual(self.mesh.material_slots[0].material, other.material_slots[0].material, "one copy")
        self.slide(ENGINE_ON, True)
        self.slide(ENGINE, 7.0)
        self.assertEqual(shown(self.mesh), [(7.0, 0.0), (lit(2.0), 0.0)])
        self.assertEqual(shown(other), [(lit(2.0), 0.0)] * 2)

    def test_the_engine_glow_follows_the_paint_and_only_on_an_engine(self) -> None:
        """A part that is no engine stays dark, as in the game."""
        other = self.add_part_beside_the_engine()
        self.slide(ENGINE_ON, True)
        self.slide(ENGINE, 7.0)
        for paint in ("variant", "other", "authored"):
            with self.subTest(paint=paint):
                self.swap(paint)
                self.assertEqual(shown(self.mesh), [(7.0, 0.0), (OWN, 0.0)])
                self.assertEqual(shown(other), [(OWN, 0.0)] * 2)
        self.slide(ENGINE_ON, False)
        self.assertEqual([slot.material for slot in self.mesh.material_slots], self.in_row("authored"))
        self.assertEqual(copies(), [])


class WearTests(Case):
    def test_the_slider_reaches_every_paint(self) -> None:
        self.slide(WEAR, 0.5)
        self.assertEqual({inputs(m) for m in self.table.values()}, {(OWN, 0.5)})
        self.assertEqual(dict(self.root[paints.REGISTRY].items()), self.table, "one ship: no material is copied")
        for paint in ("variant", "other", "authored"):
            self.swap(paint)
            self.assertEqual(shown(self.mesh), [(OWN, 0.5)] * 2)
        self.slide(WEAR, 0.0)
        self.assertEqual({inputs(m) for m in self.table.values()}, {(OWN, 0.0)})

    def test_a_material_with_the_input_and_no_mark(self) -> None:
        """A relief decal on a host with no wear: a copy of the host, so no mark, with the wear input of the decal."""
        for material in self.table.values():
            del material["starbreaker_translated_wear"]
        for wear in (0.3, 0.0):
            self.slide(WEAR, wear)
            self.assertEqual({inputs(m) for m in self.table.values()}, {(OWN, wear)})
            self.assertFalse(any("starbreaker_translated_wear" in m for m in self.table.values()))

    def test_wear_and_glow_do_not_undo_each_other(self) -> None:
        self.slide(GLOW, 2.0)
        self.slide(WEAR, 0.5)
        self.assertEqual(shown(self.mesh), [(lit(2.0), 0.5)] * 2)
        self.slide(GLOW, 0.0)
        self.assertEqual(shown(self.mesh), [(OWN, 0.5)] * 2)


class ParallaxTests(Case):
    """Each material of each paint has its own depth; in ``variant`` the input is a packed field (LayerBlend_V2)."""

    def setUp(self) -> None:
        super().setUp()
        trees = {}
        for name in ("PomDisplacement", "Displacement"):
            trees[name] = bpy.data.node_groups.new(f"Probe {name}", "ShaderNodeTree")
            trees[name].interface.new_socket(name=name, in_out="INPUT", socket_type="NodeSocketFloat")
        packed = self.in_row("variant")
        self.depths = {}
        for step, material in enumerate(self.table.values(), start=1):
            node = material.node_tree.nodes.new("ShaderNodeGroup")
            node.node_tree, node.name = trees["Displacement" if material in packed else "PomDisplacement"], "probe depth"
            self.depths[material.name] = node.inputs[0].default_value = step / 64  # exact in float32

    def depth(self, material) -> float:
        return material.node_tree.nodes["probe depth"].inputs[0].default_value

    def now(self) -> dict:
        return {m.name: self.depth(m) for m in self.root[paints.REGISTRY].values()}

    def turn(self, is_on: bool) -> None:
        setattr(bpy.context.scene, PARALLAX, is_on)

    def test_off_and_on_reach_every_paint_at_once(self) -> None:
        before = {n: paints.maker.digest(m) for n, m in self.table.items()}
        flat = dict.fromkeys(self.depths, 0.0)
        for paint in ("variant", "other", "authored"):
            with self.subTest(paint=paint):
                self.turn(False)
                self.assertEqual(self.now(), flat)
                self.swap(paint)
                self.assertEqual(self.now(), flat)
                self.assertEqual([slot.material for slot in self.mesh.material_slots], self.in_row(paint))
                self.turn(False)  # twice: the depth is not lost
                self.turn(True)
                self.assertEqual(self.now(), self.depths)
        self.assertEqual({n: paints.maker.digest(m) for n, m in self.table.items()}, before)

    def test_off_survives_a_saved_file(self) -> None:
        self.turn(False)
        self.swap("variant")
        bpy.ops.wm.save_as_mainfile(filepath=str(FOLDER / "parallax.blend"))
        bpy.ops.wm.open_mainfile(filepath=str(FOLDER / "parallax.blend"))
        self.root, self.mesh = ship.package()
        self.assertFalse(getattr(bpy.context.scene, PARALLAX))
        self.assertEqual(self.now(), dict.fromkeys(self.depths, 0.0))
        self.swap("authored")
        self.turn(True)
        self.assertEqual(self.now(), self.depths)

    def test_a_copy_made_while_it_is_off_gets_the_depth_back(self) -> None:
        """A glow copy, the copy of another ship, and a decal that is a copy of its host."""
        self.turn(False)
        self.slide(GLOW, 2.0)
        source = self.in_row("authored")[0]
        clone = bpy.data.materials.new("clone")
        clone.use_nodes = True
        _copy_node(source.node_tree.nodes["probe depth"], clone.node_tree).name = "probe depth"
        glows = [slot.material for slot in self.mesh.material_slots]
        self.assertEqual([self.depth(m) for m in (clone, *glows)], [0.0] * 3)
        self.turn(True)
        self.assertEqual(self.depth(clone), self.depths[source.name])
        self.assertEqual([self.depth(m) for m in glows], [self.depths[m.name] for m in self.in_row("authored")])

    def test_a_material_that_arrives_while_it_is_off(self) -> None:
        """New clothes, or a slot that the add-on built: the closing passes set it."""
        self.turn(False)
        new = self.in_row("authored")[0].copy()
        node = new.node_tree.nodes["probe depth"]
        del node["starbreaker_parallax_depth"]
        node.inputs[0].default_value = 0.5
        package_ops._sync_settings(bpy.context, self.root)
        self.assertEqual(self.depth(new), 0.0)
        self.turn(True)
        self.assertEqual(self.depth(new), 0.5)


class TwoShips(Case):
    """``duplicate``: both ships show the same materials. ``append``: each has its own, with the same names."""

    def second(self, way: str):
        before = set(bpy.data.objects)
        if way == "append":
            with bpy.data.libraries.load(str(SECOND), link=False) as (source, target):
                target.objects = list(source.objects)
            for obj in set(bpy.data.objects) - before:
                bpy.context.scene.collection.objects.link(obj)
        else:
            twins = {obj: obj.copy() for obj in (self.root, *self.root.children_recursive)}
            for obj, twin in twins.items():
                bpy.context.scene.collection.objects.link(twin)
                twin.parent = twins.get(obj.parent)
        bpy.context.view_layer.update()
        root = next(o for o in set(bpy.data.objects) - before if o.get("starbreaker_package_root"))
        return root, next(o for o in root.children_recursive if o.type == "MESH" and o.get(ship.SIDECAR))


class TwoShipsTests(TwoShips):
    def test_each_ship_keeps_its_own_glow_and_wear(self) -> None:
        for way in ("duplicate", "append"):
            with self.subTest(way=way):
                self.setUp()
                root, mesh = self.second(way)
                self.slide(GLOW, 1.0)
                self.slide(WEAR, 0.25)
                self.assertEqual(shown(mesh), [(OWN, 0.0)] * 2, "the other ship")
                self.slide(GLOW, 2.0, root)
                self.slide(WEAR, 0.75, root)
                for one, two in (("variant", "authored"), ("other", "variant"), ("authored", "authored")):
                    self.swap(one)
                    self.swap(two, root)
                    self.assertEqual(shown(self.mesh), [(lit(1.0), 0.25)] * 2)
                    self.assertEqual(shown(mesh), [(lit(2.0), 0.75)] * 2)
                    self.assertEqual((self.colours(), self.colours(mesh)), ([paints.COLOURS[one]] * 2, [paints.COLOURS[two]] * 2))
                self.slide(GLOW, 0.0)
                self.assertEqual((shown(self.mesh), shown(mesh)), ([(OWN, 0.25)] * 2, [(lit(2.0), 0.75)] * 2))
                self.slide(GLOW, 0.0, root)
                self.assertEqual(shown(mesh), [(OWN, 0.75)] * 2)
                self.assertEqual(copies(), [])

    def test_a_ship_duplicated_with_its_glow_on(self) -> None:
        self.slide(GLOW, 1.0)
        root, mesh = self.second("duplicate")
        self.slide(GLOW, 3.0, root)
        self.assertEqual((shown(self.mesh), shown(mesh)), ([(lit(1.0), 0.0)] * 2, [(lit(3.0), 0.0)] * 2))

    def test_the_panel_shows_the_values_of_the_selected_ship(self) -> None:
        from starbreaker_addon import ui

        root, _mesh = self.second("append")
        self.slide(WEAR, 0.25)
        self.slide(WEAR, 0.75, root)
        later: list = []
        with paints.mock.patch.object(ui.bpy.app.timers, "register", lambda call, **_k: later.append(call)):
            ui._sync_scene_package_controls(bpy.context, self.root)
        for call in later:
            call()
        self.assertAlmostEqual(getattr(bpy.context.scene, WEAR), 0.25)
        self.assertAlmostEqual(root[WEAR], 0.75)


    def select(self, root) -> None:
        """The panel draws with this package selected, and its timer runs."""
        from starbreaker_addon import ui

        bpy.context.view_layer.objects.active = root
        later: list = []
        with paints.mock.patch.object(ui.bpy.app.timers, "register", lambda call, **_k: later.append(call)):
            ui._sync_scene_package_controls(bpy.context, root)
        for call in later:
            call()

    def without_table(self, ready: bool):
        """A package with no paint table: a character (``ready``), or one that the add-on built."""
        root = bpy.data.objects.new("StarBreaker No Table", None)
        bpy.context.scene.collection.objects.link(root)
        for name in ("package_root", "scene_path", "export_root", "package_name"):
            root[f"starbreaker_{name}"] = self.root[f"starbreaker_{name}"]
        if ready:
            root["starbreaker_ready"] = json.dumps({"schema": 1, "material_version": 1, "materials": 1, "passes": {}})
        return root

    def built_wear(self, root) -> float:
        importer = paints.mock.Mock(package_root=root, context=bpy.context)
        return round(PackageImporter._wear_strength(importer), 3)

    def test_a_package_with_no_table_keeps_its_wear_when_a_ship_is_selected(self) -> None:
        root = self.without_table(ready=True)
        self.select(root)
        setattr(bpy.context.scene, WEAR, 0.5)
        self.select(self.root)
        self.assertEqual((getattr(bpy.context.scene, WEAR), self.built_wear(root)), (0.0, 0.5))
        self.select(root)
        self.assertEqual(getattr(bpy.context.scene, WEAR), 0.5)

    def test_a_finished_package_starts_with_no_wear(self) -> None:
        self.select(self.root)
        setattr(bpy.context.scene, WEAR, 0.5)
        self.assertEqual(self.built_wear(self.without_table(ready=True)), 0.0)

    def test_the_wear_of_an_older_file_is_the_slider_until_a_ship_changes_it(self) -> None:
        from starbreaker_addon import ui

        with paints.mock.patch.object(ui, "_CONTROL_PROP_SYNCING", True):  # stored in the file, no slider moves
            setattr(bpy.context.scene, WEAR, 0.5)
        root = self.without_table(ready=False)
        self.assertEqual(self.built_wear(root), 0.5)
        self.select(self.root)
        self.assertEqual((getattr(bpy.context.scene, WEAR), self.built_wear(root)), (0.0, 0.5))


class TableMeshTests(TwoShips):
    """The exporter cut a mesh for some paints and gave it one more slot, which belongs to the mesh (WOR-3848)."""

    def setUp(self) -> None:
        super().setUp()
        paints.TableMeshTests.add_meshes(self)
        self.slots = {"authored": 3, "variant": 3, "other": 2}

    def test_glow_and_wear_reach_the_slots_of_each_mesh_and_leave_them(self) -> None:
        self.slide(GLOW, 2.0)
        self.slide(WEAR, 0.5)
        for paint in ("other", "variant", "authored", "other", "authored"):
            with self.subTest(paint=paint):
                self.swap(paint)
                self.assertEqual(shown(self.mesh), [(lit(2.0), 0.5)] * self.slots[paint])
        self.slide(GLOW, 0.0)
        self.slide(WEAR, 0.0)
        for paint in ("authored", "variant", "other"):
            self.swap(paint)
            self.assertEqual([slot.material for slot in self.mesh.material_slots], self.in_row(paint))
            self.assertEqual((copies(), shown(self.mesh)), ([], [(OWN, 0.0)] * self.slots[paint]))

    def test_two_ships_that_share_the_meshes_keep_their_own_settings(self) -> None:
        root, mesh = self.second("duplicate")
        self.slide(GLOW, 1.0)
        self.slide(WEAR, 0.25)
        self.slide(GLOW, 2.0, root)
        self.slide(WEAR, 0.75, root)
        for one, two in (("other", "authored"), ("variant", "variant"), ("authored", "variant"), ("variant", "other"), ("authored", "authored")):
            with self.subTest(one=one, two=two):
                self.swap(one)
                self.swap(two, root)
                self.assertEqual(shown(self.mesh), [(lit(1.0), 0.25)] * self.slots[one])
                self.assertEqual(shown(mesh), [(lit(2.0), 0.75)] * self.slots[two])
        self.slide(GLOW, 0.0)
        self.assertEqual((shown(self.mesh), shown(mesh)), ([(OWN, 0.25)] * 3, [(lit(2.0), 0.75)] * 3))

    def test_a_failed_swap_of_ships_that_share_the_meshes(self) -> None:
        root, mesh = self.second("duplicate")
        self.slide(WEAR, 0.75, root)
        self.swap("variant", root)

        def look() -> list:
            return [(m.data, [(s.link, s.material) for s in m.material_slots]) for m in (self.mesh, mesh)]

        before = look()
        self.assertEqual(before[1][1][2][0], "OBJECT", "the slot of the shared mesh is one of the second ship now")
        for ship_root, paint in ((self.root, "variant"), (root, "other"), (root, "authored")):
            with self.subTest(paint=paint), paints.mock.patch.object(paint_table, "_count_paint", side_effect=RuntimeError("synthetic")):
                with self.assertRaisesRegex(RuntimeError, "synthetic"):
                    self.swap(paint, ship_root)
                self.assertEqual(look(), before)

    def add_host(self) -> object:
        """The added slot is a copy of the material of another part, which is an engine: ``host_part``."""
        registry = self.root[paints.REGISTRY]
        part = self.mesh.copy()
        part.data = self.linked.copy()
        for name in [name for name in part.keys() if name.startswith("starbreaker_paint_")]:
            del part[name]
        part.data.materials.clear()
        part.data.materials.append(None)
        self.root.users_collection[0].objects.link(part)
        part.material_slots[0].link = "OBJECT"
        for number in range(3):
            row = list(self.mesh[paints.ROW + str(number)])
            host = registry[str(row[0])].copy()
            record = json.loads(host["starbreaker_submaterial_json"])
            host["starbreaker_submaterial_json"] = json.dumps({**record, "index": 7, "source_material_index": 7})
            registry[str(100 + number)], registry[str(200 + number)] = host, host.copy()
            part[paints.ROW + str(number)] = [100 + number]
            if len(row) == 3:
                self.mesh[paints.ROW + str(number)] = [*row[:2], 200 + number]
        part.material_slots[0].material = registry["100"]
        self.mesh.material_slots[2].material = registry["200"]
        instance = json.loads(part["starbreaker_instance_json"])
        part["starbreaker_instance_json"] = json.dumps({**instance, "mesh_asset": "Data/engine.blend"})
        self.root["starbreaker_engine_glow_control"] = json.dumps({"default_strength": 5.0, "targets": [
            {"mesh_asset": "Data/engine.blend", "material_sidecar": SIDECARS["authored"], "source_material_index": 7}]})
        return part

    def test_a_relief_decal_over_an_engine_lights_with_it(self) -> None:
        part = self.add_host()
        self.slide(ENGINE_ON, True)
        self.slide(ENGINE, 7.0)
        for paint in ("authored", "variant", "other", "authored"):
            with self.subTest(paint=paint):
                self.swap(paint)
                self.assertEqual(shown(part), [(7.0, 0.0)])
                self.assertEqual(shown(self.mesh), [(OWN, 0.0), (OWN, 0.0), (7.0, 0.0)][:self.slots[paint]])
        self.slide(ENGINE_ON, False)
        self.assertEqual(([slot.material for slot in self.mesh.material_slots], copies()), (self.in_row("authored"), []))

    def test_a_relief_decal_stays_dark_when_a_part_that_is_no_engine_shows_the_material_too(self) -> None:
        part = self.add_host()
        dark = part.copy()
        self.root.users_collection[0].objects.link(dark)
        instance = json.loads(dark["starbreaker_instance_json"])
        dark["starbreaker_instance_json"] = json.dumps({**instance, "mesh_asset": "Data/other.blend"})
        self.slide(ENGINE_ON, True)
        self.slide(ENGINE, 7.0)
        self.assertEqual((shown(part), shown(dark), shown(self.mesh)), ([(7.0, 0.0)], [(OWN, 0.0)], [(OWN, 0.0)] * 3))


class UnfinishedSlotTests(Case):
    def no_builder(self) -> None:
        """The second slot is one that the add-on builds."""

    def test_a_built_slot_gets_the_settings_too(self) -> None:
        for number in range(3):
            self.mesh[paints.ROW + str(number)] = [self.mesh[paints.ROW + str(number)][0], paint_table.ADD_ON_BUILDS]
        self.mesh["starbreaker_scene_child"] = -1
        real = PackageImporter._build_managed_material

        def build(importer, material, *args, **kwargs):
            real(importer, material, *args, **kwargs)
            node = material.node_tree.nodes.new("ShaderNodeGroup")
            node.node_tree, node.name = bpy.data.node_groups["Probe Settings"], "probe settings"
            node.inputs["Emission Strength"].default_value = OWN
            node.inputs["Instance Wear"].default_value = importer._wear_strength()
            material["starbreaker_translated_wear"] = importer._wear_strength()

        self.mesh.material_slots[1].material = self.mesh.material_slots[1].material.copy()
        with paints.mock.patch.object(PackageImporter, "_build_managed_material", build):
            self.slide(GLOW, 2.0)
            self.slide(WEAR, 0.5)
            for paint in ("variant", "other", "authored"):
                with self.subTest(paint=paint):
                    self.swap(paint)
                    self.assertEqual(shown(self.mesh), [(lit(2.0), 0.5)] * 2)
            self.slide(GLOW, 0.0)
        self.assertEqual((shown(self.mesh), copies()), ([(OWN, 0.5)] * 2, []))


class LightingModeTests(Case):
    def no_builder(self) -> None:
        """The switch itself makes an importer, for its probe and lamp passes: only a build fails."""
        for name in ("rebuild_object_materials", "_build_managed_material"):
            patch = paints.mock.patch.object(PackageImporter, name, side_effect=AssertionError("the builder was called"))
            patch.start()
            self.addCleanup(patch.stop)

    def look(self) -> dict:
        view = {o.name: (o.hide_viewport, o.hide_render) for o in (self.root, *self.root.children_recursive)}
        return {"hidden": view, "sampling": [s.material.cycles.emission_sampling for s in self.mesh.material_slots],
                "flag": bpy.context.scene["starbreaker_game_match"]}

    def test_the_order_of_paint_and_mode_does_not_matter(self) -> None:
        """Also for a screen of the pilot view, which Game match hides, on a part that a paint hides."""
        for glow in (0.0, 2.0):
            wanted = {}
            for paint in ("authored", "variant"):
                for mode in ("REALISTIC", "GAME_MATCH"):
                    self.setUp()
                    self.a["starbreaker_ui_pilot_view_only"] = True
                    self.slide(GLOW, glow)
                    self.swap(paint)
                    self.slide(MODE, "REALISTIC")
                    self.slide(MODE, mode)
                    wanted[paint, mode] = self.look()
            self.setUp()
            self.a["starbreaker_ui_pilot_view_only"] = True
            self.slide(GLOW, glow)
            for step in ("GAME_MATCH", "variant", "REALISTIC", "authored", "GAME_MATCH", "variant", "authored", "REALISTIC"):
                if step in paints.COLOURS:
                    self.swap(step)
                else:
                    self.slide(MODE, step)
                now = self.root[paints.ACTIVE], getattr(bpy.context.scene, MODE)
                with self.subTest(glow=glow, step=step, now=now):
                    self.assertEqual(self.look(), wanted[now])


if __name__ == "__main__":
    starbreaker_addon.register()
    make_file()
    result = unittest.main(argv=["paint_settings"], exit=False, verbosity=2).result
    (FOLDER / "result.json").write_text(json.dumps({"run": result.testsRun, "good": result.wasSuccessful()}))
    if not result.wasSuccessful():
        raise SystemExit(1)
