"""Swap the paints of small table packages in Blender (WOR-3618). A unittest that runs inside Blender:

``blender -b --factory-startup --python-exit-code 1 --python paint_table_blender_probe.py -- <folder>``

The package is the synthetic ship of ``material_handoff_blender_probe.py``; its table comes from
``scripts/paint_table_from_addon.py``: the authored paint, ``variant`` with its own ``.mtl`` and
``other``, which changes colours only. Two helper objects are hidden by a paint. The material
builder fails in every test that swaps a paint.
"""
from __future__ import annotations

import json
import sys
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

import bpy

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS.parent), str(TESTS), str(TESTS.parent / "scripts")]
import material_handoff_blender_probe as ship  # noqa: E402
import paint_table_from_addon as maker  # noqa: E402
import starbreaker_addon  # noqa: E402
from starbreaker_addon import ui  # noqa: E402
from starbreaker_addon.manifest import PackageBundle, PaintVariantRecord  # noqa: E402
from starbreaker_addon.runtime import (  # noqa: E402
    constants, lighting_mode, material_handoff, package_ops, paint_build, paint_table, skybox_world, source_mesh, transparent_depth,
)
from starbreaker_addon.runtime.importer import PackageImporter  # noqa: E402
from starbreaker_addon.runtime.importer import area_lights  # noqa: E402
from starbreaker_addon.runtime.importer.area_lights import remove_area_lights  # noqa: E402
from starbreaker_addon.runtime.importer.emission_gate import GATE_LABEL  # noqa: E402
from starbreaker_addon.runtime.paint_build import object_look  # noqa: E402
from starbreaker_addon.runtime.paint_lamps import table_collections  # noqa: E402

FOLDER = Path(sys.argv[sys.argv.index("--") + 1]).resolve()
TABLE = FOLDER / "export/Packages/ship/table.blend"
SKY = "Data/sky.exr"
COLOURS = {"authored": [0.2, 0.4, 0.6], "variant": [0.1, 0.8, 0.1], "other": [0.7, 0.3, 0.1]}
PAINTS, REGISTRY, ACTIVE = "starbreaker_paints", "starbreaker_paint_registry", "starbreaker_active_paint"
ROW, HIDDEN, USER = "starbreaker_paint_slots_", "starbreaker_paint_hidden", "starbreaker_paint_user_hidden"
DONE = {"schema": 1, "material_version": 1, "materials": 1, "passes": {name: 1 for name in ship.PASSES}}


def make_table_file() -> None:
    scene = ship.fixture(FOLDER / "export")
    sky = bpy.data.images.new("sky", 4, 2, float_buffer=True)
    sky.filepath_raw, sky.file_format = str(FOLDER / "export" / SKY), "OPEN_EXR"
    sky.save()
    ship.write_json(scene, {**json.loads(scene.read_text(encoding="utf-8")), "world": {
        "kind": "skybox", "projection": "equirectangular", "environment": SKY, "strength": 0.5}})
    bpy.ops.wm.read_homefile(app_template="")
    for obj in list(bpy.data.objects):
        bpy.data.objects.remove(obj, do_unlink=True)
    PackageImporter(bpy.context, PackageBundle.load(scene)).import_scene()
    package = PackageBundle.load(scene)
    skybox_world.apply_package_world(bpy.context, package)
    transparent_depth.apply_to_context(bpy.context)
    root, _mesh = ship.package()
    counts = maker.write_table(root, ["variant", "other"])
    assert counts["paints"] == ["authored", "variant", "other"], counts
    assert (counts["materials"], counts["objects"], counts["slots"]) == (6, 1, 2), counts
    # helper_a: a paint hides it. helper_b: only a paint shows it, as the exporter saves it.
    for name, hidden in (("helper_a", [0, 1, 0]), ("helper_b", [1, 0, 1])):
        helper = bpy.data.objects.new(name, bpy.data.meshes.new(name))
        root.users_collection[0].objects.link(helper)
        helper.parent = root
        helper[HIDDEN] = hidden
        helper.hide_viewport = helper.hide_render = bool(hidden[0])
    header = json.loads(root[PAINTS])
    header.update(objects=header["objects"] + 2, hosts=True, sheets=True, blockers=True)  # no relief decal over another object, no sheet, no lamp
    root[PAINTS], root["starbreaker_paint_decals"] = json.dumps(header), 1  # and no projector
    root[ship.READY] = json.dumps(DONE)
    bpy.ops.wm.save_as_mainfile(filepath=str(TABLE))


def state(root) -> dict:
    """All that a swap may change, and what it must leave alone."""
    objects = [root, *root.children_recursive]
    return {
        "slots": {o.name: [(s.link, s.material and s.material.name) for s in o.material_slots] for o in objects},
        "hidden": {o.name: (o.hide_viewport, o.hide_render, o.hide_get(), list(o.get(USER, []))) for o in objects},
        "root": {key: str(root.get(key)) for key in (ACTIVE, "starbreaker_palette_id", PAINTS)},
        "materials": {m.name: maker.digest(m) for m in bpy.data.materials},
    }


class Case(unittest.TestCase):
    def setUp(self) -> None:
        bpy.ops.wm.open_mainfile(filepath=str(TABLE))
        self.root, self.mesh = ship.package()
        self.a, self.b = bpy.data.objects["helper_a"], bpy.data.objects["helper_b"]

    def no_builder(self) -> None:
        for name in ("__init__", "rebuild_object_materials", "_build_managed_material"):
            patch = mock.patch.object(PackageImporter, name, side_effect=AssertionError("the builder was called"))
            patch.start()
            self.addCleanup(patch.stop)

    def swap(self, paint: str, root=None) -> int:
        return package_ops.apply_paint_to_package_root(bpy.context, root or self.root, paint)

    def colours(self, mesh=None) -> list:
        return [slot["colour"] for slot in ship.slots(mesh or self.mesh)]


class SwapTests(Case):
    def setUp(self) -> None:
        super().setUp()
        self.no_builder()

    def test_each_paint_and_the_way_back(self) -> None:
        start = state(self.root)
        materials = start["materials"]
        self.assertEqual(self.colours(), [COLOURS["authored"]] * 2)
        for paint in ("variant", "other", "authored"):
            with self.subTest(paint=paint):
                self.assertEqual(self.swap(paint), 2)
                self.assertEqual(self.colours(), [COLOURS[paint]] * 2)
                self.assertEqual((self.root[ACTIVE], self.root["starbreaker_palette_id"]), (paint, paint))
                self.assertEqual(state(self.root)["materials"], materials, "a swap changes no material")
        self.assertEqual(state(self.root), start)
        self.assertEqual(self.swap("authored"), 0)

    def test_a_glow_of_the_paint_gets_its_emission_sampling(self) -> None:
        # The lighting mode was changed while the paint was hidden: its glow had no faces, so it was off.
        glows = [self.root[REGISTRY][str(number)] for number in self.mesh[f"{ROW}1"]]
        for glow in glows:
            glow.node_tree.nodes.new("ShaderNodeMath").label = GATE_LABEL
            glow.cycles.emission_sampling = "NONE"
        self.swap("variant")
        self.assertEqual([glow.cycles.emission_sampling for glow in glows], ["AUTO"] * 2)

    def test_a_swap_does_not_read_the_glow_of_a_material_that_it_did_not_change(self) -> None:
        other = bpy.data.materials.new("of another object")
        other.use_nodes = True
        other.node_tree.nodes.new("ShaderNodeMath").label = GATE_LABEL
        bpy.data.objects.new("other", bpy.data.meshes.new("other")).data.materials.append(other)
        other.cycles.emission_sampling = "FRONT"  # a value that each calculation writes over
        self.swap("variant")
        self.assertEqual(other.cycles.emission_sampling, "FRONT")
        lighting_mode.sync_game_match_flag(bpy.context)
        self.assertEqual(other.cycles.emission_sampling, "AUTO", "a change of the lighting mode does all")

    def test_a_swap_needs_no_package_folder(self) -> None:
        self.root["starbreaker_scene_path"] = "/nowhere/scene.json"
        self.assertEqual(self.swap("variant"), 2)

    def test_a_paint_shows_and_hides_its_helpers(self) -> None:
        shown = lambda: [not (o.hide_viewport or o.hide_render) for o in (self.a, self.b)]  # noqa: E731
        self.assertEqual(shown(), [True, False])
        self.swap("variant")
        self.assertEqual(shown(), [False, True])
        self.swap("other")
        self.assertEqual(shown(), [True, False])

    def decal_offset(self, lifts: list[int]) -> object:
        """The part of the table with the modifier of the exporter: on for the paint of the export only when ``lifts[0]`` is 0."""
        for name in ("starbreaker_decal_offset", "starbreaker_decal_offset_1"):
            self.mesh.vertex_groups.new(name=name)
        modifier = self.mesh.modifiers.new("StarBreaker Decal Offset", "DISPLACE")
        modifier.strength, modifier.vertex_group = 0.002, "starbreaker_decal_offset"
        modifier.show_viewport = modifier.show_render = lifts[0] >= 0
        self.mesh["starbreaker_paint_lifts"] = lifts
        return modifier

    def test_a_part_that_only_another_paint_shows_as_a_decal_gets_the_decal_offset(self) -> None:
        modifier = self.decal_offset([-1, 1, -1])
        for paint, shown in (("variant", True), ("other", False), ("variant", True), ("authored", False)):
            self.swap(paint)
            self.assertEqual((modifier.show_viewport, modifier.show_render), (shown, shown), paint)
            if shown:
                self.assertEqual(modifier.vertex_group, "starbreaker_decal_offset_1")
        self.assertAlmostEqual(modifier.strength, 0.002)

    def test_a_paint_with_other_decals_lifts_those(self) -> None:
        modifier = self.decal_offset([0, 1, 0])
        groups = []
        for paint in ("variant", "other"):
            self.swap(paint)
            groups.append((modifier.vertex_group, modifier.show_render))
        self.assertEqual(groups, [("starbreaker_decal_offset_1", True), ("starbreaker_decal_offset", True)])

    def test_a_swap_without_the_modifier_works_and_a_failed_one_puts_it_back(self) -> None:
        modifier = self.decal_offset([-1, 1, -1])
        with mock.patch.object(paint_table, "_sync_face_modifiers", side_effect=[ValueError("no"), None]):
            with self.assertRaises(ValueError):
                self.swap("variant")
        self.assertEqual((modifier.show_render, modifier.vertex_group), (False, "starbreaker_decal_offset"))
        self.mesh.modifiers.remove(modifier)
        self.assertEqual(self.swap("variant"), 2)

    def test_a_part_that_the_user_hid_stays_hidden(self) -> None:
        self.a.hide_render = True
        self.a.hide_set(True)
        for paint in ("variant", "other", "authored", "variant", "authored"):
            self.swap(paint)
            self.assertTrue(self.a.hide_get(), paint)
            self.assertTrue(self.a.hide_render, paint)
            self.assertEqual(self.a.hide_viewport, paint == "variant", paint)
        self.assertNotIn(USER, self.a)

    def test_the_hide_state_of_the_user_survives_a_saved_file(self) -> None:
        self.a.hide_viewport = True
        self.swap("variant")
        path = FOLDER / "hidden.blend"
        bpy.ops.wm.save_as_mainfile(filepath=str(path))
        bpy.ops.wm.open_mainfile(filepath=str(path))
        self.root, self.mesh = ship.package()
        self.swap("other")
        helper = bpy.data.objects["helper_a"]
        self.assertEqual((helper.hide_viewport, helper.hide_render), (True, False))

    def test_hidden_paints_survive_clean_up_save_and_open(self) -> None:
        path = FOLDER / "purged.blend"
        for _ in range(2):
            bpy.data.orphans_purge(do_local_ids=True, do_linked_ids=True, do_recursive=True)
            bpy.ops.wm.save_as_mainfile(filepath=str(path))
            bpy.ops.wm.open_mainfile(filepath=str(path))
        self.root, self.mesh = ship.package()
        for paint, colour in COLOURS.items():
            self.swap(paint)
            self.assertEqual(self.colours(), [colour] * 2)

    def test_a_damaged_table_changes_nothing(self) -> None:
        header = json.loads(self.root[PAINTS])

        def paints(**changes):
            self.root[PAINTS] = json.dumps({**header, **changes})

        def extra_material():
            self.root[REGISTRY]["1"] = bpy.data.materials.new("not built")
            self.root[REGISTRY]["1"].node_tree.nodes.clear()

        def shared_slot():
            self.mesh.material_slots[0].link = "DATA"

        faults = {
            "text": lambda: self.root.__setitem__(PAINTS, "{"),
            "no list": lambda: self.root.pop(PAINTS),
            "version": lambda: paints(schema=1),
            "no paint": lambda: paints(paints=[]),
            "no name": lambda: paints(paints=[{"id": "authored"}]),
            "same id": lambda: paints(paints=[header["paints"][0]] * 3),
            "a paint too few": lambda: paints(paints=header["paints"][:2]),
            "a paint too many": lambda: paints(paints=[*header["paints"], {"id": "x", "name": "x", "authored": False}]),
            "active": lambda: self.root.__setitem__(ACTIVE, "gone"),
            "no active": lambda: self.root.pop(ACTIVE),
            "no registry": lambda: self.root.pop(REGISTRY),
            "one material missing": lambda: self.root[REGISTRY].pop("3"),
            "material not built": extra_material,
            "row missing": lambda: self.mesh.pop(ROW + "2"),
            "row short": lambda: self.mesh.__setitem__(ROW + "2", [0]),
            "row number": lambda: self.mesh.__setitem__(ROW + "2", [0, 77]),
            "row text": lambda: self.mesh.__setitem__(ROW + "2", "0,1"),
            "all rows of an object": lambda: [self.mesh.pop(ROW + str(n)) for n in range(3)],
            "slot of the mesh": shared_slot,
            "hidden short": lambda: self.b.__setitem__(HIDDEN, [0, 1]),
            "hidden value": lambda: self.b.__setitem__(HIDDEN, [0, 1, 2]),
            "decal offset short": lambda: self.mesh.__setitem__("starbreaker_paint_lifts", [0, 1]),
            "helper deleted": lambda: bpy.data.objects.remove(self.b),
        }
        for name, damage in faults.items():
            with self.subTest(fault=name):
                Case.setUp(self)
                damage()
                before = state(self.root)
                with self.assertRaisesRegex(paint_table.PaintTableError, "damaged.*Nothing was changed"):
                    self.swap("variant")
                self.assertEqual(state(self.root), before)

    def test_a_paint_that_is_not_in_the_list(self) -> None:
        before = state(self.root)
        with self.assertRaisesRegex(RuntimeError, "no paint 'gold'"):
            self.swap("gold")
        self.assertEqual(state(self.root), before)

    def test_a_failure_halfway_puts_the_old_paint_back(self) -> None:
        self.a.hide_render = True
        before = state(self.root)
        real, seen = paint_table.Changes._write, []

        def fail_at_the_end(owner, name, value):
            if name == ACTIVE and not seen:
                seen.append(state(self.root))
                raise RuntimeError("synthetic")
            real(owner, name, value)

        with mock.patch.object(paint_table.Changes, "_write", staticmethod(fail_at_the_end)):
            with self.assertRaisesRegex(RuntimeError, "synthetic"):
                self.swap("variant")
        self.assertNotEqual(seen[0]["slots"], before["slots"], "it failed after the slots were set")
        self.assertNotEqual(seen[0]["hidden"], before["hidden"])
        self.assertEqual(state(self.root), before)

    def test_a_duplicate_of_a_part_follows_the_paint(self) -> None:
        copy = self.mesh.copy()
        self.mesh.users_collection[0].objects.link(copy)
        self.assertEqual(self.swap("variant"), 4)
        self.assertEqual(self.colours(copy), [COLOURS["variant"]] * 2)

    def test_the_translation_report_counts_the_paint_that_shows(self) -> None:
        header = json.loads(self.root[PAINTS])
        for paint, counts in zip(header["paints"], ((5, {}), (4, {"retired": 2}), (7, {}))):
            paint["counts"] = {"translated": counts[0], "missing_data": counts[1]}
        self.root[PAINTS] = json.dumps(header)
        # The load built two more materials.
        start = {"translated": 7, "fallbacks": [], "missing_data": {"file": 1}, "missing_data_examples": {"file": "a"}}
        self.root["starbreaker_translation_report"] = json.dumps(start, sort_keys=True)
        ids = [paint["id"] for paint in header["paints"]]
        for paint, translated, missing in ((ids[1], 6, {"file": 1, "retired": 2}), (ids[2], 9, {"file": 1}), (ids[0], 7, {"file": 1})):
            self.swap(paint)
            self.assertEqual(json.loads(self.root["starbreaker_translation_report"]), {**start, "translated": translated, "missing_data": missing})

    def test_palette_and_livery_are_refused(self) -> None:
        before = state(self.root)
        for change in (package_ops.apply_palette_to_package_root, package_ops.apply_livery_to_package_root):
            with self.assertRaisesRegex(RuntimeError, "Use Apply Paint"):
                change(bpy.context, self.root, "other")
        self.assertEqual(state(self.root), before)


class OperatorTests(Case):
    def setUp(self) -> None:
        super().setUp()
        self.no_builder()
        bpy.context.view_layer.objects.active = self.mesh

    def test_the_list_comes_from_the_table(self) -> None:
        self.root["starbreaker_scene_path"] = "/nowhere/scene.json"
        self.assertEqual([item[0] for item in ui._paint_items(None, bpy.context)], ["authored", "other", "variant"])
        self.root[PAINTS] = "{"
        self.assertEqual([item[0] for item in ui._paint_items(None, bpy.context)], [""])
        with self.assertRaisesRegex(RuntimeError, "paint list cannot be read"):
            bpy.ops.starbreaker.apply_paint("INVOKE_DEFAULT")

    def test_the_operator_swaps_and_reports_a_damaged_table(self) -> None:
        self.assertEqual(bpy.ops.starbreaker.apply_paint(paint_id="variant"), {"FINISHED"})
        self.assertEqual(self.colours(), [COLOURS["variant"]] * 2)
        self.mesh.pop(ROW + "0")
        with self.assertRaisesRegex(RuntimeError, "damaged"):
            bpy.ops.starbreaker.apply_paint(paint_id="authored")
        self.assertEqual(self.colours(), [COLOURS["variant"]] * 2)

    def test_two_copies_of_one_ship_and_undo(self) -> None:
        bpy.ops.wm.read_homefile(use_empty=True)
        bpy.context.preferences.edit.use_global_undo = True
        for _ in range(2):
            before = set(bpy.data.objects)
            with bpy.data.libraries.load(str(TABLE), link=False) as (source, target):
                target.objects = list(source.objects)
            for obj in set(bpy.data.objects) - before:
                bpy.context.scene.collection.objects.link(obj)
        roots = sorted(o.name for o in bpy.data.objects if o.get("starbreaker_package_root"))
        self.assertEqual(len(roots), 2)

        def look():
            return [state(bpy.data.objects[name]) for name in roots]

        def meshes(root):
            return next(o for o in root.children_recursive if o.type == "MESH" and o.get(ship.SIDECAR))

        registries = [set(bpy.data.objects[name][REGISTRY].values()) for name in roots]
        self.assertFalse(registries[0] & registries[1], "each copy has its own materials")
        start = look()
        bpy.context.view_layer.objects.active = bpy.data.objects[roots[0]]
        bpy.context.view_layer.update()
        bpy.ops.ed.undo_push(message="start")
        self.assertEqual(bpy.ops.starbreaker.apply_paint("EXEC_DEFAULT", True, paint_id="variant"), {"FINISHED"})
        swapped = look()
        self.assertEqual(self.colours(meshes(bpy.data.objects[roots[0]])), [COLOURS["variant"]] * 2)
        self.assertEqual(swapped[1], start[1])
        bpy.ops.ed.undo()
        self.assertEqual(look(), start, "one undo step puts everything back")
        bpy.ops.ed.redo()
        self.assertEqual(look(), swapped)


class UnfinishedCase(Case):
    """The exporter could not finish the second slot: its number is -2 in each paint."""

    def setUp(self) -> None:
        super().setUp()
        for number in range(3):
            self.mesh[ROW + str(number)] = [self.mesh[ROW + str(number)][0], paint_table.ADD_ON_BUILDS]
        self.mesh["starbreaker_scene_child"] = -1
        # What the load leaves there: the add-on's own material, not one of the table.
        own = self.mesh.material_slots[1].material.copy()
        own.pop(ship.WRITER, None)
        self.mesh.material_slots[1].material = own


class UnfinishedSlotTests(UnfinishedCase):
    def test_only_that_slot_is_built_in_each_paint_and_back(self) -> None:
        table = {m.name: maker.digest(m) for m in self.root[REGISTRY].values()}
        real, built = PackageImporter._build_managed_material, []

        def build(importer, material, *args, **kwargs):
            built.append(material.name)
            return real(importer, material, *args, **kwargs)

        sidecars = {"authored": "Data/ship.materials.json", "variant": "Data/paint.materials.json", "other": "Data/ship.materials.json"}
        with mock.patch.object(PackageImporter, "_build_managed_material", build):
            for paint in ("variant", "other", "authored"):
                with self.subTest(paint=paint):
                    self.swap(paint)
                    self.assertEqual(self.colours(), [COLOURS[paint]] * 2)
                    first = self.mesh.material_slots[0].material
                    self.assertEqual(first, self.root[REGISTRY][str(self.mesh[ROW + str(list(COLOURS).index(paint))][0])])
                    self.assertEqual(self.mesh[ship.SIDECAR], sidecars[paint])
                    self.assertEqual({m.name: maker.digest(m) for m in self.root[REGISTRY].values()}, table)
        self.assertFalse(set(built) & set(table), "a material of the table was built again")

    def test_a_part_that_the_paint_does_not_name_keeps_its_colours(self) -> None:
        """It names no palette, so its build must not take the one of the paint (WOR-3932)."""
        part = self.mesh.copy()
        self.root.users_collection[0].objects.link(part)
        part["starbreaker_scene_child"] = 5
        part["starbreaker_instance_json"] = json.dumps({
            "entity_name": "part", "mesh_asset": "Data/part.blend", "material_sidecar": part[ship.SIDECAR], "palette_id": None})
        part.pop("starbreaker_palette_id", None)
        for number in range(3):
            part[ROW + str(number)] = list(self.mesh[ROW + "0"])
        for paint in ("variant", "other", "authored"):
            with self.subTest(paint=paint):
                self.swap(paint)
                self.assertEqual(self.colours(), [COLOURS[paint]] * 2)
                self.assertEqual(self.colours(part), [COLOURS["authored"]] * 2)
                self.assertEqual(part["starbreaker_palette_id"], "authored")

    def test_a_finished_decal_of_the_old_paint_does_not_stay(self) -> None:
        """The exporter finished it, but the add-on found no colour of a host for it."""
        self.mesh.material_slots[1].material[ship.WRITER] = "exporter:1"
        self.assertTrue(material_handoff.is_finished_material(self.mesh.material_slots[1].material))
        for paint in ("variant", "authored"):
            self.swap(paint)
            self.assertEqual(self.colours(), [COLOURS[paint]] * 2)

    def test_without_the_package_folder_nothing_changes(self) -> None:
        self.root["starbreaker_scene_path"] = "/nowhere/scene.json"
        before = state(self.root)
        with self.assertRaisesRegex(RuntimeError, "needs the files of the package.*Nothing was changed"):
            self.swap("variant")
        self.assertEqual(state(self.root), before)

    def no_hosts(self) -> None:
        """The exporter could not do the pass over other objects."""
        self.root[PAINTS] = json.dumps({**json.loads(self.root[PAINTS]), "hosts": False})

    def test_with_no_result_of_the_exporter_the_pass_runs_also_when_all_slots_are_finished(self) -> None:
        for number in range(3):
            self.mesh[ROW + str(number)] = [self.mesh[ROW + str(number)][0]] * 2
        self.mesh.material_slots[1].material = self.mesh.material_slots[0].material
        self.no_hosts()
        with mock.patch.object(PackageImporter, "apply_relief_pom_foreign_hosts") as bind:
            for number, paint in enumerate(("variant", "authored"), 1):
                self.swap(paint)
                self.assertEqual(self.colours(), [COLOURS[paint]] * 2)
                self.assertEqual(bind.call_count, number)

    def add_slot(self, material) -> None:
        """As the foreign-host pass does (``relief_pom_host_foreign._slot_for``)."""
        self.mesh.data.materials.append(material)
        self.mesh.data["starbreaker_decal_foreign_host_slots"] = [2]

    def test_a_slot_that_the_load_added_is_no_damage_and_its_pass_runs_again(self) -> None:
        self.add_slot(self.mesh.material_slots[1].material.copy())
        self.no_hosts()
        with mock.patch.object(PackageImporter, "apply_relief_pom_foreign_hosts") as bind:
            for number, paint in enumerate(("variant", "authored"), 1):
                self.swap(paint)
                self.assertEqual(self.colours()[:2], [COLOURS[paint]] * 2)
                self.assertEqual(bind.call_count, number)

    def test_a_table_slot_that_something_changed_runs_the_closing_passes_again(self) -> None:
        for number in range(3):  # each slot is finished
            self.mesh[ROW + str(number)] = [self.mesh[ROW + str(number)][0]] * 2
        for has_sheets in (True, False):
            with self.subTest(has_sheets=has_sheets):
                self.root[PAINTS] = json.dumps({**json.loads(self.root[PAINTS]), "sheets": has_sheets})
                self.mesh.material_slots[0].material = self.mesh.material_slots[0].material.copy()
                with mock.patch.object(PackageImporter, "apply_raised_sheet_shadows") as sheets, \
                        mock.patch.object(paint_build.PaintBuilder, "finish", autospec=True, side_effect=paint_build.PaintBuilder.finish) as finish:
                    self.swap("variant" if has_sheets else "authored")
                self.assertEqual((finish.call_count, sheets.call_count), (1, 0 if has_sheets else 1))

    def test_an_added_slot_that_no_pass_recorded_is_damage(self) -> None:
        self.mesh.data.materials.append(None)
        with self.assertRaisesRegex(paint_table.PaintTableError, "has 3 slots, but a row of 2"):
            self.swap("variant")

    def test_a_failed_build_puts_the_old_paint_back(self) -> None:
        before = state(self.root)
        properties = [self.mesh.get(name) for name in (ship.SIDECAR, "starbreaker_palette_id")]
        with mock.patch.object(PackageImporter, "rebuild_object_materials", side_effect=RuntimeError("synthetic")):
            with self.assertRaisesRegex(RuntimeError, "synthetic"):
                self.swap("variant")
        after = state(self.root)
        self.assertEqual((after["slots"], after["root"]), (before["slots"], before["root"]))
        self.assertEqual([self.mesh.get(name) for name in (ship.SIDECAR, "starbreaker_palette_id")], properties)


class SourceMeshTests(UnfinishedCase):
    """A pass that cuts faces and adds a slot starts from the mesh of the exporter in each swap."""

    def setUp(self) -> None:
        super().setUp()
        patch = mock.patch.object(PackageImporter, "apply_relief_pom_foreign_hosts", self.run_pass)
        patch.start()
        self.addCleanup(patch.stop)
        _name, self.points, self.count = self.look()
        self.run_pass(self.root)
        self.name = self.mesh.data.name

    def run_pass(self, root) -> int:
        """As the foreign-host pass: one more slot for each run, and a changed point."""
        objects = [obj for obj in root.children_recursive if obj.type == "MESH"]
        source_mesh.forget_edited(objects)
        mesh = source_mesh.own_mesh(self.mesh)
        mesh.materials.append(self.mesh.material_slots[1].material.copy())
        added = list(mesh.get("starbreaker_decal_foreign_host_slots", []))
        mesh["starbreaker_decal_foreign_host_slots"] = [*added, len(mesh.materials) - 1]
        mesh.vertices[0].co.x += 1.0
        source_mesh.record_shapes(objects)
        return 1

    def look(self) -> tuple:
        mesh = self.mesh.data
        return mesh.name, [tuple(v.co) for v in mesh.vertices], len(self.mesh.material_slots)

    def once(self) -> tuple:
        return self.name, [(self.points[0][0] + 1.0, *self.points[0][1:]), *self.points[1:]], self.count + 1

    def test_each_swap_gives_the_mesh_of_a_load(self) -> None:
        self.assertEqual(self.look(), self.once())
        count = len(bpy.data.meshes)
        for paint in ("variant", "other", "authored"):
            self.swap(paint)
            self.assertEqual(self.look(), self.once())
            self.assertEqual(self.colours()[:2], [COLOURS[paint]] * 2)
            self.assertEqual(len(bpy.data.meshes), count, "a replaced mesh stays in the file")

    def test_an_edit_of_the_user_is_never_lost(self) -> None:
        self.mesh.data.vertices[1].co.z = 7.0
        for number, paint in enumerate(("variant", "other", "authored"), 1):
            self.swap(paint)
            self.mesh.data.vertices[1 + number].co.z = 7.0
            self.assertEqual([v.co.z for v in self.mesh.data.vertices][1:2 + number], [7.0] * (1 + number))

    def test_a_failed_swap_puts_the_changed_mesh_back(self) -> None:
        before, mesh, count = self.look(), self.mesh.data, len(bpy.data.meshes)
        with mock.patch.object(PackageImporter, "rebuild_object_materials", side_effect=RuntimeError("synthetic")):
            with self.assertRaisesRegex(RuntimeError, "synthetic"):
                self.swap("variant")
        self.assertEqual((self.look(), self.mesh.data, len(bpy.data.meshes)), (before, mesh, count))

    def test_a_package_with_no_table_keeps_no_source(self) -> None:
        for name in (PAINTS, REGISTRY, ACTIVE):
            del self.root[name]
        del self.mesh.data["starbreaker_source_mesh"]
        mesh = source_mesh.own_mesh(self.mesh)
        self.assertEqual((mesh, mesh.get("starbreaker_source_mesh")), (self.mesh.data, None))


class ShapeTests(UnfinishedCase):
    """``source_mesh.is_edited`` finds each thing that a user can edit in the mesh of a pass."""

    def test_each_edit_is_found(self) -> None:
        mesh = self.mesh.data.copy()
        mesh.color_attributes.new("Color", "BYTE_COLOR", "CORNER")
        mesh.color_attributes.new("Glow", "FLOAT_COLOR", "POINT")
        up = [(0.0, 0.0, 1.0)] * len(mesh.loops)
        mesh.normals_split_custom_set(up)
        mesh["starbreaker_source_mesh"] = self.mesh.data

        def slot() -> None:
            mesh.polygons[0].material_index = 1 - mesh.polygons[0].material_index

        edits = {
            "point": lambda: setattr(mesh.vertices[0], "co", (3.0, 1.0, 2.0)),
            "UV map": lambda: setattr(mesh.uv_layers[0].data[0], "uv", (0.25, 7.0)),
            "byte colour": lambda: setattr(mesh.color_attributes["Color"].data[1], "color_srgb", (0.2, 0.4, 0.6, 1.0)),
            "float colour": lambda: setattr(mesh.color_attributes["Glow"].data[1], "color", (0.2, 0.4, 0.6, 1.0)),
            "normal": lambda: mesh.normals_split_custom_set([(0.6, 0.0, 0.8), *up[1:]]),
            "shading": lambda: setattr(mesh.polygons[0], "use_smooth", not mesh.polygons[0].use_smooth),
            "sharp edge": lambda: setattr(mesh.edges[0], "use_edge_sharp", not mesh.edges[0].use_edge_sharp),
            "slot of a face": slot,
        }
        user = SimpleNamespace(type="MESH", data=mesh)
        source_mesh.record_shapes([user])
        for name, edit in edits.items():
            with self.subTest(name):
                self.assertFalse(source_mesh.is_edited(mesh))
                edit()
                self.assertTrue(source_mesh.is_edited(mesh))
            source_mesh.record_shapes([user])
        with source_mesh.keeps_shape(mesh):
            slot()
        self.assertFalse(source_mesh.is_edited(mesh), "a change of the add-on is no edit of the user")


class TableMeshTests(Case):
    """The exporter ran the pass over other objects for every paint. The mesh of ``other`` is that of the mesh
    file; the other two paints share a cut one, with one more slot."""

    def setUp(self) -> None:
        super().setUp()
        self.add_meshes()

    def add_meshes(self) -> None:
        library = FOLDER / "mesh.blend"
        bpy.data.libraries.write(str(library), {self.mesh.data})
        with bpy.data.libraries.load(str(library), link=True) as (_there, here):
            here.meshes = [self.mesh.data.name]
        (self.linked,) = here.meshes
        self.cut = self.linked.copy()
        self.cut["starbreaker_source_mesh"] = self.linked
        self.cut["starbreaker_decal_foreign_host_slots"] = [2]
        self.cut.vertices[0].co.x += 1.0
        rows = [list(self.mesh[ROW + str(number)]) for number in range(3)]
        self.cut.materials.append(self.root[REGISTRY][str(rows[0][0])])
        self.mesh.data = self.cut
        for number, added in enumerate(([rows[0][0]], [rows[1][1]], [])):
            self.mesh[ROW + str(number)] = [*rows[number], *added]
        self.mesh["starbreaker_paint_mesh_0"], self.mesh["starbreaker_paint_mesh_1"] = self.cut, self.linked
        self.mesh["starbreaker_paint_meshes"] = [0, 0, 1]
        self.mesh["starbreaker_paint_looks"] = [0, 1, 0]
        self.mesh["starbreaker_scene_child"] = -1
        source_mesh.record_shapes([self.mesh])
        header = json.loads(self.root[PAINTS])
        header.update(hosts=True, slots=3, looks=[["Data/ship.materials.json", "authored"], ["Data/paint.materials.json", "variant"]])
        for paint in header["paints"]:
            paint["palette"] = None if paint["authored"] else paint["id"]
        self.root[PAINTS] = json.dumps(header)

    def look(self) -> tuple:
        return self.mesh.data, [(slot.link, slot.material) for slot in self.mesh.material_slots]

    def wanted(self, number: int) -> tuple:
        links = ["OBJECT", "OBJECT", "DATA"]
        materials = [self.root[REGISTRY][str(n)] for n in self.mesh[ROW + str(number)]]
        return (self.cut, self.cut, self.linked)[number], list(zip(links, materials))

    def test_a_swap_takes_the_mesh_and_the_slots_of_the_paint_and_builds_nothing(self) -> None:
        self.no_builder()
        self.root["starbreaker_scene_path"] = "/nowhere/scene.json"
        start, count = state(self.root), len(bpy.data.meshes)
        self.assertEqual(self.look(), self.wanted(0))
        for number, paint in ((2, "other"), (1, "variant"), (2, "other"), (0, "authored")):
            with self.subTest(paint):
                self.assertGreater(self.swap(paint), 0)
                self.assertEqual(self.look(), self.wanted(number))
                self.assertEqual((self.mesh[ship.SIDECAR], self.mesh["starbreaker_palette_id"]),
                                 (("Data/paint.materials.json", "variant") if number == 1 else ("Data/ship.materials.json", "authored")))
                self.assertEqual(self.root["starbreaker_palette_id"], "" if paint == "authored" else paint)
        after = state(self.root)
        self.assertEqual((after["slots"], after["materials"]), (start["slots"], start["materials"]))
        self.assertEqual(len(bpy.data.meshes), count)

    def test_a_later_build_of_the_object_has_the_new_paint(self) -> None:
        self.swap("variant")
        package = package_ops._load_package_from_root(self.root)
        importer = PackageImporter(bpy.context, package, package_root=self.root, create_template_collection=False)
        self.mesh.material_slots[0].material = None
        importer.rebuild_object_materials(self.mesh, None)
        self.assertEqual(self.colours()[0], COLOURS["variant"])

    def test_a_failed_swap_puts_the_mesh_back(self) -> None:
        self.no_builder()
        before = state(self.root), self.look()
        with mock.patch.object(paint_table, "_count_paint", side_effect=RuntimeError("synthetic")):
            with self.assertRaisesRegex(RuntimeError, "synthetic"):
                self.swap("other")
        self.assertEqual((state(self.root), self.look()), before)

    def test_a_slot_that_the_add_on_builds_does_not_run_the_pass(self) -> None:
        for number in range(3):
            row = list(self.mesh[ROW + str(number)])
            self.mesh[ROW + str(number)] = [row[0], paint_table.ADD_ON_BUILDS, *row[2:]]
        own = self.mesh.material_slots[1].material.copy()
        own.pop(ship.WRITER, None)
        self.mesh.material_slots[1].material = own
        with mock.patch.object(PackageImporter, "apply_relief_pom_foreign_hosts", side_effect=AssertionError("the pass")):
            for number, paint in ((2, "other"), (1, "variant"), (0, "authored")):
                self.swap(paint)
                self.assertEqual(self.mesh.data, (self.cut, self.cut, self.linked)[number])
                self.assertEqual(self.colours()[:2], [COLOURS[paint]] * 2)

    def test_a_mesh_that_the_user_edited_stays_and_the_pass_runs(self) -> None:
        def bind(_root) -> int:  # as the pass: it changes the mesh of the object
            source_mesh.forget_edited([self.mesh])
            source_mesh.own_mesh(self.mesh).vertices[2].co.x += 1.0
            source_mesh.record_shapes([self.mesh])
            return 1

        self.cut.vertices[1].co.z = 7.0
        with mock.patch.object(PackageImporter, "apply_relief_pom_foreign_hosts", side_effect=bind) as run:
            for number, paint in enumerate(("other", "variant", "other", "authored"), 1):
                self.swap(paint)
                self.assertEqual(self.mesh.data.vertices[1].co.z, 7.0, paint)
                self.assertEqual(self.colours()[:2], [COLOURS[paint]] * 2)
                self.assertEqual(run.call_count, number)

    def test_a_slot_with_no_record_stays_as_it_is(self) -> None:
        self.no_builder()
        plain = bpy.data.materials.new("placeholder")
        self.mesh.material_slots[1].material = plain
        for number in range(3):
            row = list(self.mesh[ROW + str(number)])
            self.mesh[ROW + str(number)] = [row[0], paint_table.NO_RECORD, *row[2:]]
        for number, paint in ((2, "other"), (1, "variant"), (0, "authored")):
            self.swap(paint)
            first = self.root[REGISTRY][str(self.mesh[ROW + str(number)][0])]
            self.assertEqual([slot.material for slot in self.mesh.material_slots][:2], [first, plain])

    def test_a_table_with_a_mesh_missing_changes_nothing(self) -> None:
        del self.mesh["starbreaker_paint_mesh_1"]
        before = state(self.root)
        with self.assertRaisesRegex(paint_table.PaintTableError, "does not have a number below 1 for each paint"):
            self.swap("other")
        self.assertEqual(state(self.root), before)


class DecalTests(Case):
    """The exporter wrote the decals of every paint (WOR-3913). ``authored`` and ``variant`` cut the same faces with other
    materials, and ``variant`` draws a raised copy. ``other`` has no decal there."""

    def setUp(self) -> None:
        super().setUp()
        registry = self.root[REGISTRY]
        rows = [list(self.mesh[ROW + str(number)]) for number in range(3)]
        self.first, self.second = registry[str(rows[0][0])], registry[str(rows[1][0])]
        self.copy = self.second.copy()
        registry["90"] = self.copy
        self.cut = bpy.data.meshes.new("decal")
        self.cut.from_pydata([(0, 0, 0), (1, 0, 0), (0, 1, 0)], [], [(0, 1, 2)])
        self.cut.materials.append(self.first)
        self.decal = bpy.data.objects.new("decal", self.cut)
        self.root.users_collection[0].objects.link(self.decal)
        self.decal.parent = self.mesh
        self.decal["starbreaker_decal_projector"] = "-1:0"
        for number, row in enumerate(([rows[0][0]], [rows[1][0]], [paint_table.NO_RECORD])):
            self.decal[ROW + str(number)] = row
        self.decal["starbreaker_paint_sheets_1"] = [90]
        self.decal["starbreaker_paint_mesh_0"], self.decal["starbreaker_paint_meshes"] = self.cut, [0, 0, 0]
        self.decal[HIDDEN] = [0, 0, 1]
        self.root["starbreaker_projector_report"] = "a"
        self.root["starbreaker_paint_texts"] = json.dumps({"starbreaker_projector_report": ["a", "b", "c"]})

    def look(self) -> tuple:
        slot = self.decal.material_slots[0]
        return (self.cut.materials[0], slot.link, slot.material, self.decal.hide_viewport, self.decal.hide_render,
                self.root["starbreaker_projector_report"])

    def test_each_paint_shows_its_decal_and_no_pass_runs(self) -> None:
        self.no_builder()
        start = self.look()
        self.assertEqual(start, (self.first, "DATA", self.first, False, False, "a"))
        wanted = {"variant": (self.second, "OBJECT", self.copy, False, False, "b"), "authored": start}
        with mock.patch.object(PackageImporter, "apply_projected_decals", side_effect=AssertionError("the pass")):
            for paint in ("variant", "other", "variant", "authored", "other", "authored"):
                with self.subTest(paint):
                    self.swap(paint)
                    if paint == "other":
                        self.assertEqual(self.look()[3:], (True, True, "c"))
                    else:
                        self.assertEqual(self.look(), wanted[paint])

    def test_a_failed_swap_puts_the_decal_back(self) -> None:
        self.no_builder()
        for paint, target in (("authored", "variant"), ("variant", "authored"), ("variant", "other")):
            with self.subTest(paint=paint, target=target):
                self.swap(paint)
                before = self.look()
                with mock.patch.object(paint_table, "_count_paint", side_effect=RuntimeError("synthetic")):
                    with self.assertRaisesRegex(RuntimeError, "synthetic"):
                        self.swap(target)
                self.assertEqual(self.look(), before)

    def test_when_the_add_on_made_the_decals_each_swap_runs_the_pass(self) -> None:
        del self.root["starbreaker_paint_decals"]
        self.mesh["starbreaker_scene_child"] = -1
        before = self.look()
        with mock.patch.object(PackageImporter, "apply_projected_decals", return_value=[]) as run:
            for number, paint in enumerate(("variant", "other", "authored"), 1):
                self.swap(paint)
                self.assertEqual((run.call_count, self.look()), (number, before), "the table leaves the decals to the pass")

    def test_a_swap_that_builds_a_slot_keeps_the_decals_of_the_table(self) -> None:
        self.mesh["starbreaker_scene_child"] = -1
        for number in range(3):
            self.mesh[ROW + str(number)] = [self.mesh[ROW + str(number)][0], paint_table.ADD_ON_BUILDS]
        own = self.mesh.material_slots[1].material.copy()
        own.pop(ship.WRITER, None)
        self.mesh.material_slots[1].material = own
        with mock.patch.object(PackageImporter, "apply_projected_decals", side_effect=AssertionError("the pass")):
            self.swap("other")
        self.assertTrue(self.decal.hide_render)
        self.assertEqual(self.colours(), [COLOURS["other"]] * 2)

    def test_the_control_hides_the_decal_in_every_paint(self) -> None:
        self.no_builder()
        turn = lambda is_on: setattr(bpy.context.scene, "starbreaker_projected_decals", is_on)  # noqa: E731
        hidden = lambda: self.look()[3:5]  # noqa: E731
        wanted = {"authored": (False, False), "variant": (False, False), "other": (True, True)}
        with mock.patch.object(PackageImporter, "apply_projected_decals", side_effect=AssertionError("the pass")):
            for start in wanted:
                for target in wanted:
                    with self.subTest(start=start, target=target):
                        self.swap(start)
                        turn(False)
                        turn(False)  # twice: what the paint says is not lost
                        self.assertEqual(hidden(), (True, True))
                        self.swap(target)
                        self.assertEqual(hidden(), (True, True))
                        turn(True)
                        self.assertEqual(hidden(), wanted[target])
                        self.assertEqual([key for key in self.decal.keys() if key.endswith(("_off", "_user_hidden"))], [])

    def test_the_control_keeps_what_the_user_hid(self) -> None:
        self.no_builder()
        self.decal.hide_viewport = True
        bpy.context.scene.starbreaker_projected_decals = False
        self.swap("other")
        self.swap("variant")
        bpy.context.scene.starbreaker_projected_decals = True
        self.assertEqual(self.look()[3:5], (True, False))

    def test_the_control_off_in_a_saved_file_and_after_a_failed_swap(self) -> None:
        self.no_builder()
        bpy.context.scene.starbreaker_projected_decals = False
        with mock.patch.object(paint_table, "_count_paint", side_effect=RuntimeError("synthetic")):
            with self.assertRaisesRegex(RuntimeError, "synthetic"):
                self.swap("other")
        path, name = str(TABLE.with_name("decals_off.blend")), self.decal.name
        bpy.ops.wm.save_as_mainfile(filepath=path)
        bpy.ops.wm.open_mainfile(filepath=path)
        self.root, self.mesh = ship.package()
        self.decal = bpy.data.objects[name]
        self.assertFalse(bpy.context.scene.starbreaker_projected_decals)
        self.assertTrue(self.decal.hide_viewport and self.decal.hide_render)
        bpy.context.scene.starbreaker_projected_decals = True
        self.assertFalse(self.decal.hide_viewport or self.decal.hide_render)
        self.swap("other")
        self.assertTrue(self.decal.hide_viewport and self.decal.hide_render)

    def test_a_decal_that_arrives_while_the_control_is_off(self) -> None:
        from starbreaker_addon.runtime import package_ops

        bpy.context.scene.starbreaker_projected_decals = False
        twin = self.decal.copy()  # an appended ship: its file has the control on
        del twin["starbreaker_projected_decals_off"]
        twin.hide_viewport = twin.hide_render = False
        package_ops._sync_settings(bpy.context, self.root)
        self.assertTrue(twin.hide_viewport and twin.hide_render)

    def test_stowed_gear_and_the_control(self) -> None:
        from starbreaker_addon.runtime.projected_decal_control import is_hidden, set_hidden

        bpy.context.scene.starbreaker_projected_decals = False
        self.assertFalse(is_hidden(self.decal))
        set_hidden(self.decal, True)
        bpy.context.scene.starbreaker_projected_decals = True
        self.assertTrue(is_hidden(self.decal) and self.decal.hide_viewport)
        bpy.context.scene.starbreaker_projected_decals = False
        set_hidden(self.decal, False)
        self.assertTrue(self.decal.hide_render)
        bpy.context.scene.starbreaker_projected_decals = True
        self.assertFalse(self.decal.hide_render or self.decal.hide_viewport)

    def test_a_deleted_decal_is_no_damage(self) -> None:
        self.no_builder()
        bpy.data.objects.remove(self.decal)
        self.swap("variant")
        self.assertEqual(self.colours(), [COLOURS["variant"]] * 2)

    def test_a_damaged_decal_changes_nothing(self) -> None:
        faults = {
            "a row for another mesh": lambda: self.decal.__setitem__(ROW + "1", [0, 0]),
            "no mesh": lambda: self.decal.pop("starbreaker_paint_meshes"),
            "sheet missing": lambda: self.root[REGISTRY].pop("90"),
            "a text too few": lambda: self.root.__setitem__("starbreaker_paint_texts", json.dumps({"x": ["a", "b"]})),
            "text": lambda: self.root.__setitem__("starbreaker_paint_texts", "{"),
        }
        for name, damage in faults.items():
            with self.subTest(fault=name):
                self.setUp()
                damage()
                before = self.look()
                with self.assertRaisesRegex(paint_table.PaintTableError, "Nothing was changed"):
                    self.swap("variant")
                self.assertEqual(self.look(), before)


class LampTests(Case):
    """The exporter wrote the blockers of the lamps of every paint (WOR-3916). ``authored`` and ``variant`` have other
    ones, and ``other`` has none. The second lamp has the same ones in each paint, and no list."""

    def setUp(self) -> None:
        super().setUp()
        self.first, self.second, self.fixed = (self.collection(name) for name in ("first", "second", "fixed"))
        self.lamp, self.steady = self.new_lamp("lamp", self.first), self.new_lamp("steady", self.fixed)
        self.lamp["starbreaker_paint_blocker_0"], self.lamp["starbreaker_paint_blocker_1"] = self.first, self.second
        self.lamp["starbreaker_paint_blockers"] = [0, 1, -1]
        self.root["starbreaker_area_light_report"] = json.dumps({"lighting_mode": "REALISTIC", "lamps_with_shadow_exclusions": 2})
        self.wanted = {"authored": (self.first, self.fixed, 2), "variant": (self.second, self.fixed, 2), "other": (None, self.fixed, 1)}

    def collection(self, name: str):
        collection = bpy.data.collections.new(name)
        collection["starbreaker_area_receivers"] = self.root
        collection.objects.link(self.mesh)
        return collection

    def new_lamp(self, name: str, blockers):
        lamp = bpy.data.objects.new(name, bpy.data.lights.new(name, "POINT"))
        self.root.users_collection[0].objects.link(lamp)
        lamp.parent = self.root
        lamp.light_linking.blocker_collection = blockers
        return lamp

    def look(self) -> tuple:
        report = json.loads(self.root["starbreaker_area_light_report"])
        return (*(lamp.light_linking.blocker_collection for lamp in (self.lamp, self.steady)), report["lamps_with_shadow_exclusions"])

    def no_pass(self):
        return mock.patch.object(PackageImporter, "apply_area_lights", side_effect=AssertionError("the pass"))

    def set_mode(self, mode: str) -> None:
        setattr(bpy.context.scene, constants.SCENE_LIGHTING_MODE_PROP, mode)

    def test_each_paint_shows_its_blockers_and_no_pass_runs(self) -> None:
        self.no_builder()
        with self.no_pass():
            for paint in ("variant", "other", "variant", "authored", "other", "authored"):
                with self.subTest(paint):
                    self.swap(paint)
                    self.assertEqual(self.look(), self.wanted[paint])

    def test_the_blockers_of_hidden_paints_survive_a_saved_file(self) -> None:
        self.swap("other")
        bpy.ops.wm.save_as_mainfile(filepath=str(FOLDER / "lamps.blend"))
        bpy.ops.wm.open_mainfile(filepath=str(FOLDER / "lamps.blend"))
        self.root, self.mesh = ship.package()
        self.lamp = bpy.data.objects["lamp"]
        for paint, name in (("variant", "second"), ("authored", "first")):
            self.swap(paint)
            self.assertEqual(self.lamp.light_linking.blocker_collection, bpy.data.collections[name])

    def test_a_failed_swap_puts_the_blockers_back(self) -> None:
        self.no_builder()
        for paint, target in (("authored", "variant"), ("variant", "other"), ("other", "authored")):
            with self.subTest(paint=paint, target=target):
                self.swap(paint)
                with mock.patch.object(paint_table, "_count_paint", side_effect=RuntimeError("synthetic")):
                    with self.assertRaisesRegex(RuntimeError, "synthetic"):
                        self.swap(target)
                self.assertEqual(self.look(), self.wanted[paint])

    def test_a_collection_of_the_user_stays(self) -> None:
        self.no_builder()
        own = bpy.data.collections.new("own")
        self.lamp.light_linking.blocker_collection = own
        self.swap("variant")
        self.assertEqual(self.look(), (own, self.fixed, 1))

    def test_a_change_of_the_lighting_mode_keeps_the_table(self) -> None:
        """The pass takes its own collections away, and the lamps leave those of the table. A later swap takes the table
        again, and removes the collection that the pass made for the lamp in between."""
        remove_area_lights(self.root, keep=table_collections(self.root.children_recursive))
        self.assertEqual([lamp.light_linking.blocker_collection for lamp in (self.lamp, self.steady)], [None, None])
        self.assertNotIn("fixed", bpy.data.collections)
        self.set_mode("GAME_MATCH")
        self.no_builder()
        self.swap("variant")
        self.assertIsNone(self.lamp.light_linking.blocker_collection, "the game has no such blockers")
        self.set_mode("REALISTIC")
        self.lamp.light_linking.blocker_collection = self.collection("of the pass")
        self.fixed = None
        with self.no_pass():
            self.swap("authored")
        self.assertEqual(self.lamp.light_linking.blocker_collection, self.first)
        self.assertNotIn("of the pass", bpy.data.collections)

    def test_with_no_result_of_the_exporter_each_swap_runs_the_pass(self) -> None:
        self.root[PAINTS] = json.dumps({**json.loads(self.root[PAINTS]), "blockers": False})
        self.mesh["starbreaker_scene_child"] = -1
        with mock.patch.object(PackageImporter, "apply_area_lights", return_value={}) as run:
            for number, paint in enumerate(("variant", "authored"), 1):
                self.swap(paint)
                self.assertEqual((run.call_count, self.lamp.light_linking.blocker_collection), (number, self.first))

    def test_a_removed_package_takes_its_collections_along(self) -> None:
        remove_area_lights(self.root)
        self.assertFalse({"first", "second", "fixed"} & set(bpy.data.collections.keys()))

    def add_other_package(self, sets: int) -> None:
        """A second package in the scene: each lamp has one blocker of its own (WOR-4057)."""
        self.other = bpy.data.objects.new("other", None)
        self.other["starbreaker_package_root"] = True
        bpy.context.scene.collection.objects.link(self.other)
        self.other_lamps = []
        for number in range(sets):
            blocker = bpy.data.objects.new(f"far {number}", self.a.data)
            lamp = bpy.data.objects.new(f"far lamp {number}", bpy.data.lights.new("far", "POINT"))
            collection = bpy.data.collections.new(f"far {number}")
            collection["starbreaker_area_receivers"] = self.other
            collection.objects.link(blocker)
            for obj in (blocker, lamp):
                bpy.context.scene.collection.objects.link(obj)
                obj.parent = self.other
            lamp.light_linking.blocker_collection = collection
            self.other_lamps.append(lamp)

    def sets(self) -> int:
        """The light sets of the shadow links in the scene, as Cycles counts them."""
        members: dict = {obj: set() for obj in bpy.context.scene.objects}
        for collection in {obj.light_linking.blocker_collection for obj in members} - {None}:
            for obj in collection.all_objects:
                members.setdefault(obj, set()).add(collection)
        return len({frozenset(collections) for collections in members.values()})

    def test_a_refresh_beside_another_package_runs_the_pass_only_over_the_limit(self) -> None:
        def refresh():
            with mock.patch.object(PackageImporter, "apply_area_lights", return_value={}) as run:
                package_ops.refresh_materials_for_package_root(bpy.context, self.root, "authored")
            return run.call_count

        self.assertEqual(refresh(), 0, "one package alone")
        self.add_other_package(62)
        self.assertEqual((self.sets(), refresh()), (64, 0))
        extra = self.collection("one more")
        extra.objects.link(self.a)
        self.new_lamp("one more", extra)
        self.assertEqual((self.sets(), refresh()), (65, 1))

    def test_the_pass_after_a_refresh_brings_two_packages_within_the_limit(self) -> None:
        self.add_other_package(63)
        self.assertEqual(self.sets(), 65)
        package_ops.refresh_materials_for_package_root(bpy.context, self.root, "authored")
        self.assertEqual(self.sets(), 64)
        self.assertTrue(all(lamp.light_linking.blocker_collection for lamp in self.other_lamps), "the other package keeps its links")

    def test_a_lamp_that_got_no_room_gets_it_when_the_other_package_is_gone(self) -> None:
        self.root["starbreaker_area_light_report"] = json.dumps({"lighting_mode": "REALISTIC", "lamps_over_link_limit": 1})
        package_ops.refresh_materials_for_package_root(bpy.context, self.root, "authored")
        self.assertNotIn("lamps_over_link_limit", json.loads(self.root["starbreaker_area_light_report"]))

    def add_buried_lamps(self, count: int):
        """Lamps of the ship, each with its origin in a small mesh of its own: the pass wants one blocker set for each."""
        data = bpy.data.meshes.new("shell")
        data.from_pydata([(-0.1, -0.1, 0.01), (0.1, -0.1, 0.01), (0, 0.1, 0.01)], [], [(0, 1, 2)])
        for number in range(count):
            shell, lamp = bpy.data.objects.new(f"shell {number}", data), self.new_lamp(f"buried {number}", None)
            self.root.users_collection[0].objects.link(shell)
            shell.parent = self.root
            shell.location = lamp.location = (number, 500, 0)
        return mock.patch.object(area_lights.alr, "lamp_record", side_effect=lambda records, owner, name: (
            {"shadow_casting": False} if name.startswith("buried") else None))

    def refresh_with_the_pass(self) -> int:
        with mock.patch.object(PackageImporter, "apply_area_lights", autospec=True, side_effect=PackageImporter.apply_area_lights) as run:
            package_ops.refresh_materials_for_package_root(bpy.context, self.root, "authored")
        return run.call_count

    def buried(self) -> int:
        return sum(obj.name.startswith("buried") and obj.light_linking.blocker_collection is not None for obj in self.root.children_recursive)

    def test_a_package_over_the_limit_alone_has_the_report_of_the_exporter(self) -> None:
        """No refresh can give its last lamps room, so the pass must not run at each one."""
        with self.add_buried_lamps(70):
            PackageImporter(bpy.context, package_ops._load_package_from_root(self.root), package_root=self.root, create_template_collection=False).apply_area_lights()
            self.assertEqual((self.sets(), self.buried()), (64, 63))
            self.assertNotIn("lamps_over_link_limit", json.loads(self.root["starbreaker_area_light_report"]))
            self.assertEqual([self.refresh_with_the_pass() for _ in range(2)], [0, 0])

    def test_only_the_lamps_that_lost_their_room_to_another_package_count(self) -> None:
        self.add_other_package(40)
        with self.add_buried_lamps(70):
            for name in ("steady", "lamp"):
                bpy.data.objects[name].light_linking.blocker_collection = None
            self.root["starbreaker_area_light_report"] = json.dumps({"lighting_mode": "REALISTIC", "lamps_over_link_limit": 1})
            self.assertEqual((self.refresh_with_the_pass(), self.sets(), self.buried()), (1, 64, 23))
            self.assertEqual(json.loads(self.root["starbreaker_area_light_report"])["lamps_over_link_limit"], 40)
            for obj in (self.other, *self.other.children_recursive):
                bpy.data.objects.remove(obj)
            self.assertEqual((self.refresh_with_the_pass(), self.buried()), (1, 63))
            self.assertEqual(self.refresh_with_the_pass(), 0)

    def test_a_paint_change_beside_another_package_stays_within_the_limit(self) -> None:
        """The steady lamp and 62 far ones with the default set are 64. The mesh of the ship has one set in ``authored``
        and in ``variant``; a blocker of its own for ``variant`` needs one more."""
        self.no_builder()
        self.second.objects.link(self.a)
        self.add_other_package(62)
        self.assertEqual(self.sets(), 64)
        with self.no_pass():
            self.swap("variant")
            self.assertEqual((self.sets(), self.look()), (64, (None, self.fixed, 1)))
            self.assertEqual(json.loads(self.root["starbreaker_area_light_report"])["lamps_over_link_limit"], 1)
            self.assertTrue(all(lamp.light_linking.blocker_collection for lamp in self.other_lamps))
            self.swap("authored")
            self.assertEqual((self.sets(), self.look()), (64, self.wanted["authored"]))

    def test_a_damaged_list_changes_nothing(self) -> None:
        faults = {
            "a number too few": lambda: self.lamp.__setitem__("starbreaker_paint_blockers", [0, 1]),
            "no collection": lambda: bpy.data.collections.remove(self.second),
        }
        for name, damage in faults.items():
            with self.subTest(fault=name):
                self.setUp()
                damage()
                before = self.look()
                with self.assertRaisesRegex(paint_table.PaintTableError, "Nothing was changed"):
                    self.swap("variant")
                self.assertEqual(self.look(), before)


class SheetTests(Case):
    """Slot 1 is a raised sheet in ``variant`` and slot 0 in ``other`` (WOR-3914)."""

    def setUp(self) -> None:
        super().setUp()
        self.rows = [list(self.mesh[ROW + str(number)]) for number in range(3)]
        self.copies = {}
        for paint, slot in ((1, 1), (2, 0)):
            copy = self.root[REGISTRY][str(self.rows[paint][slot])].copy()
            copy["starbreaker_raised_sheet_source"] = "its material"
            self.root[REGISTRY][str(90 + paint)] = self.copies[paint, slot] = copy
            self.mesh[f"starbreaker_paint_sheets_{paint}"] = [90 + paint if index == slot else paint_table.EMPTY_SLOT for index in range(2)]

    def wanted(self, paint: int) -> list:
        return [self.copies.get((paint, slot), self.root[REGISTRY][str(number)]) for slot, number in enumerate(self.rows[paint])]

    def shown(self) -> list:
        return [slot.material for slot in self.mesh.material_slots]

    def test_each_paint_shows_its_copies_and_no_pass_runs(self) -> None:
        self.no_builder()
        for number, paint in ((1, "variant"), (2, "other"), (1, "variant"), (0, "authored")):
            with self.subTest(paint):
                self.assertEqual(self.swap(paint), 2)
                self.assertEqual(self.shown(), self.wanted(number))
        self.assertEqual(self.swap("authored"), 0)

    def test_with_no_sheets_of_the_exporter_the_pass_gets_the_originals(self) -> None:
        self.mesh["starbreaker_scene_child"] = -1
        self.root[PAINTS] = json.dumps({**json.loads(self.root[PAINTS]), "sheets": False})
        seen = []
        with mock.patch.object(PackageImporter, "apply_raised_sheet_shadows", side_effect=lambda *_: seen.append(self.shown())):
            self.swap("variant")
        self.assertEqual(seen, [[self.root[REGISTRY][str(number)] for number in self.rows[1]]])

    def test_a_missing_copy_changes_nothing(self) -> None:
        self.root[REGISTRY].pop("91")
        before = self.shown()
        with self.assertRaisesRegex(paint_table.PaintTableError, "a raised sheet of .* needs a material that is missing"):
            self.swap("other")
        self.assertEqual(self.shown(), before)


class PaintPartsTests(unittest.TestCase):
    """The look of an object in a paint, from ``parts`` of paints.json."""

    def setUp(self) -> None:
        record = PaintVariantRecord.from_value({
            "palette_id": "palette/red", "exterior_material_sidecar": "Data/red.materials.json",
            "parts": [
                {"children": [0, 2], "material_sidecar": None, "palette_id": "palette/red"},
                {"children": [1], "material_sidecar": "Data/part_red.materials.json", "palette_id": None},
            ]})
        attributes = [{"name": "DefaultPalette", "value": "Libs/Palettes/Part_Default"}]
        sidecar = SimpleNamespace(raw={"authored_material_set": {"attributes": attributes}})
        self.package = SimpleNamespace(
            paints={"palette/red": record},
            palettes={name: SimpleNamespace(id=name, raw={"role": role}) for name, role in (
                ("palette/red", None), ("palette/blue", None), ("palette/cabin", None), ("palette/neutral", "no_palette_default"))},
            scene=SimpleNamespace(root_entity=SimpleNamespace(palette_id="palette/blue")),
            load_material_sidecar=lambda path: sidecar if path == "Data/part_red.materials.json" else None)

    def look(self, child: int | None, palette: str | None = None, authored: bool = False) -> tuple:
        instance = {"entity_name": "part", "mesh_asset": "Data/part.blend", "material_sidecar": "Data/own.materials.json", "palette_id": palette}
        obj = {"starbreaker_instance_json": json.dumps(instance), "starbreaker_scene_child": child}
        return tuple(object_look(self.package, paint_table.Paint("palette/red", "Red", authored), obj))

    def test_the_hull_and_the_parts_of_the_paint(self) -> None:
        self.assertEqual(self.look(-1), ("Data/red.materials.json", "palette/red"))
        self.assertEqual(self.look(2), ("Data/own.materials.json", "palette/red"))
        self.assertEqual(self.look(1), ("Data/part_red.materials.json", "palette/part_default"))

    def test_every_other_object_looks_as_in_the_scene(self) -> None:
        for child in (3, None):
            self.assertEqual(self.look(child, "palette/cabin"), ("Data/own.materials.json", "palette/cabin"))
        for ship_palette, palette in (("palette/blue", "palette/blue"), (None, "palette/neutral")):
            self.package.scene.root_entity.palette_id = ship_palette
            self.assertEqual(self.look(-1, authored=True), ("Data/own.materials.json", palette))
            for child in (3, None):
                self.assertEqual(self.look(child), ("Data/own.materials.json", palette), "not the palette of the paint")

    def test_a_paint_with_no_palette_record_names_none(self) -> None:
        self.package.palettes.clear()
        self.assertEqual(self.look(-1), ("Data/red.materials.json", None))


class FaceModifierTests(Case):
    """The NoDraw faces and the glass panes follow the paint (WOR-3495, WOR-3667)."""

    def setUp(self) -> None:
        super().setUp()
        self.no_builder()

    def modifiers(self) -> dict:
        return {m.name: m.node_group.name.rsplit(" ", 1)[1] for m in self.mesh.modifiers if m.type == "NODES" and m.node_group}

    def test_a_paint_with_other_nodraw_and_glass_slots_and_back(self) -> None:
        names = ("StarBreaker NoDraw Faces", "StarBreaker Glass Panes")
        rows = [list(self.mesh[ROW + str(number)]) for number in range(3)]
        registry = self.root[REGISTRY]
        nodraw, glass = registry[str(rows[1][1])], registry[str(rows[2][0])]
        nodraw["starbreaker_template_key"] = "nodraw"
        glass["starbreaker_shader_family"] = "GlassPBR"
        glass["starbreaker_submaterial_json"] = json.dumps({"alpha_config": {"cull_back": True}})
        faces = lambda: len(self.mesh.evaluated_get(bpy.context.evaluated_depsgraph_get()).data.polygons)  # noqa: E731
        whole = faces()
        for paint, wanted, left in (("variant", {names[0]: "1"}, whole // 2), ("other", {names[1]: "0"}, whole),
                                    ("variant", {names[0]: "1"}, whole // 2), ("authored", {}, whole)):
            with self.subTest(paint=paint):
                self.swap(paint)
                self.assertEqual({k: v for k, v in self.modifiers().items() if k in names}, wanted)
                self.assertEqual(faces(), left)


class LoadTests(Case):
    """The refresh after a file is opened, as the load timer does it."""

    def age(self) -> dict:
        """An older exporter wrote every paint material, and one closing pass is open."""
        for material in self.root[REGISTRY].values():
            material[ship.WRITER] = "exporter:0"
        ready = json.loads(self.root[ship.READY])
        del ready["passes"]["transparent_depth"]
        self.root[ship.READY] = json.dumps(ready)
        return state(self.root)

    def load(self) -> int:
        dirty = package_ops.dirty_package_material_objects(self.root)
        return package_ops.refresh_materials_for_package_root(
            bpy.context, self.root, only_unloaded=True, target_objects=dirty)

    def test_a_complete_table_file_needs_nothing(self) -> None:
        self.assertFalse(package_ops.package_root_needs_material_refresh(self.root))

    def test_an_open_pass_runs_and_no_paint_material_is_built(self) -> None:
        for paint in COLOURS:
            with self.subTest(paint=paint):
                Case.setUp(self)
                self.swap(paint)
                before = self.age()
                self.assertTrue(package_ops.package_root_needs_material_refresh(self.root))
                self.assertEqual(package_ops.dirty_package_material_objects(self.root), [])
                with mock.patch.object(PackageImporter, "_build_managed_material", side_effect=AssertionError("built")):
                    self.assertEqual(self.load(), 0)
                self.assertEqual(state(self.root), before)
                self.assertIn("transparent_depth", json.loads(self.root[ship.READY])["passes"])

    def test_an_unbuilt_part_beside_the_table_is_built_and_the_table_stays(self) -> None:
        self.age()
        part = self.mesh.copy()
        self.mesh.users_collection[0].objects.link(part)
        for number in range(3):
            del part[f"{ROW}{number}"]
        for index, name in enumerate(("hull", "trim")):
            part.material_slots[index].material = bpy.data.materials.new(f"ship:{name}")
            part.material_slots[index].material.node_tree.nodes.clear()
        kept = {m.name: (maker.digest(m), m.get(ship.WRITER)) for m in self.root[REGISTRY].values()}
        self.assertEqual(package_ops.dirty_package_material_objects(self.root), [part])
        self.load()
        self.assertEqual(self.colours(part), [COLOURS["authored"]] * 2)
        self.assertEqual({m.name: (maker.digest(m), m.get(ship.WRITER)) for m in self.root[REGISTRY].values()}, kept)
        self.no_builder()
        self.assertEqual(self.swap("other"), 2)
        self.assertEqual(self.colours(), [COLOURS["other"]] * 2)

    def test_refresh_materials_builds_no_paint_material(self) -> None:
        self.swap("variant")
        before = state(self.root)
        with mock.patch.object(PackageImporter, "_build_managed_material", side_effect=AssertionError("built")):
            package_ops.refresh_materials_for_package_root(bpy.context, self.root, "variant")
        self.assertEqual(state(self.root), before)


class SceneStepTests(Case):
    """The steps whose result is in the scene, not on the package (WOR-3898)."""

    @staticmethod
    def scene_state() -> tuple:
        scene = bpy.context.scene
        world = scene.world
        return scene.cycles.transparent_max_bounces, world and world.get("starbreaker_skybox_environment")

    def append(self, mode: str) -> None:
        bpy.ops.wm.read_homefile(app_template="")
        bpy.context.scene.starbreaker_lighting_mode = mode
        with bpy.data.libraries.load(str(TABLE), link=False) as (src, dst):
            dst.objects = src.objects
        for obj in dst.objects:
            bpy.context.scene.collection.objects.link(obj)
        self.root, self.mesh = ship.package()

    def test_a_refresh_after_an_append_gives_the_scene_its_depth_sky_and_lighting_mode(self) -> None:
        for mode, sampling in (("REALISTIC", "AUTO"), ("GAME_MATCH", "NONE")):
            with self.subTest(mode=mode):
                self.append(mode)
                self.assertEqual(self.scene_state(), (8, None))
                glow = self.mesh.material_slots[0].material
                glow.node_tree.nodes.new("ShaderNodeMath").label = GATE_LABEL
                glow.cycles.emission_sampling = "AUTO"
                with mock.patch.object(PackageImporter, "_build_managed_material", side_effect=AssertionError("built")):
                    package_ops.refresh_materials_for_package_root(bpy.context, self.root, "authored")
                self.assertEqual(self.scene_state(), (1024, SKY))
                self.assertEqual(glow.cycles.emission_sampling, sampling)
                self.assertFalse(package_ops.package_root_needs_material_refresh(self.root))

    def test_a_refresh_keeps_the_sky_that_the_user_changed_or_chose(self) -> None:
        scene = bpy.context.scene
        self.assertEqual(self.scene_state(), (1024, SKY))
        strength = scene.world.node_tree.nodes["Background"].inputs["Strength"]
        strength.default_value = 2.0
        package_ops.refresh_materials_for_package_root(bpy.context, self.root, "authored")
        self.assertEqual(strength.default_value, 2.0)
        # As ``system_sky.apply_system_sky`` leaves the scene.
        scene["starbreaker_world_before_system_sky"] = scene.world
        scene.world = system = bpy.data.worlds.new("Stanton System Sky")
        package_ops.refresh_materials_for_package_root(bpy.context, self.root, "authored")
        self.assertEqual(scene.world, system)

    def test_a_load_keeps_the_world_of_the_user(self) -> None:
        bpy.context.scene.world = own = bpy.data.worlds.new("own")
        LoadTests.age(self)
        LoadTests.load(self)
        self.assertEqual(bpy.context.scene.world, own)


class SharedGroupTests(Case):
    """A newer add-on builds a shared group again with other sockets (WOR-3626)."""

    def registry(self) -> list:
        return list(self.root[REGISTRY].values())

    @staticmethod
    def look(material) -> tuple:
        """The links and the values of the material; the names of its groups may change."""
        tree = material.node_tree
        links = sorted((k.from_node.name, k.from_socket.identifier, k.to_node.name, k.to_socket.identifier)
                       for k in tree.links)
        values = sorted((n.name, s.identifier, repr(maker._value(s.default_value)))
                        for n in tree.nodes for s in (*n.inputs, *n.outputs) if hasattr(s, "default_value"))
        return links, values

    @staticmethod
    def groups(materials) -> set:
        found, trees = set(), [m.node_tree for m in materials]
        while trees:
            new = {n.node_tree for n in trees.pop().nodes if getattr(n, "node_tree", None)} - found
            found |= new
            trees += new
        return found

    @staticmethod
    def make_old(group) -> None:
        """As an older add-on wrote it: another version and one socket more."""
        for stamp in (ship.VERSION, "starbreaker_game_tangent_frame_version"):
            if stamp in group:
                group[stamp] -= 1
        for stamp in ("starbreaker_runtime_signature", "starbreaker_palette_signature"):
            if stamp in group:
                group[stamp] = "old"
        group.interface.new_socket(name="Old Input", in_out="INPUT", socket_type="NodeSocketFloat")

    @staticmethod
    def is_old(group) -> bool:
        return "Old Input" in [item.name for item in group.interface.items_tree]

    def test_a_built_part_leaves_the_groups_of_the_table(self) -> None:
        groups = self.groups(self.registry())
        for prefix in (ship.SHARED, "StarBreaker Palette "):
            self.assertTrue(any(g.name.startswith(prefix) for g in groups), (prefix, [g.name for g in groups]))
        for group in groups:
            self.make_old(group)
        for number, material in enumerate(self.registry()):  # else the part takes them and nothing is built
            material[ship.IDENTITY] = f"exporter identity {number}"
        part = self.mesh.copy()
        self.mesh.users_collection[0].objects.link(part)
        for number in range(3):
            del part[f"{ROW}{number}"]
        for index, name in enumerate(("hull", "trim")):
            part.material_slots[index].material = bpy.data.materials.new(f"ship:{name}")
            part.material_slots[index].material.node_tree.nodes.clear()
        before = {m.name: self.look(m) for m in self.registry()}
        self.assertEqual(package_ops.dirty_package_material_objects(self.root), [part])
        package_ops.refresh_materials_for_package_root(
            bpy.context, self.root, only_unloaded=True, target_objects=[part])
        built = self.groups(slot.material for slot in part.material_slots)
        self.assertTrue(built)
        self.assertEqual([g.name for g in built if self.is_old(g)], [], "the new part has new groups")
        self.assertEqual(self.colours(part), [COLOURS["authored"]] * 2)
        self.assertEqual({m.name: self.look(m) for m in self.registry()}, before)
        self.assertEqual(self.groups(self.registry()), groups)
        self.no_builder()
        for paint in ("variant", "other", "authored"):
            self.swap(paint)
            self.assertEqual(self.colours(), [COLOURS[paint]] * 2)
            for row in ship.slots(self.mesh):
                self.assertIn("Surface", row["shader_links"])

    def importer(self):
        return PackageImporter(bpy.context, package_ops._load_package_from_root(self.root))

    def test_each_kind_of_shared_group(self) -> None:
        from starbreaker_addon.runtime.importer import layer_group_copy, projected_decal_nodes, relief_pom_game_tangent
        from starbreaker_addon.runtime.importer import to_principled

        def copied():
            source = bpy.data.node_groups.get("copy source") or bpy.data.node_groups.new("copy source", "ShaderNodeTree")
            if not source.interface.items_tree:
                source.interface.new_socket(name="Value", in_out="INPUT", socket_type="NodeSocketFloat")
                source["starbreaker_variant_key"], source[ship.VERSION] = "key", 2
            return layer_group_copy.layer_group_copy(source, " copy", lambda _tree: True, lambda _tree, _node: None)

        def projected():
            return projected_decal_nodes._group(
                "projected", 7, (("Value", "NodeSocketFloat"),), (("Out", "NodeSocketFloat"),), {},
                lambda _body, value: {"Out": value["Value"]})

        kinds = {
            "layer copy": lambda _i: copied(),
            "projected decal": lambda _i: projected(),
            "relief frame": lambda _i: relief_pom_game_tangent.frame_group(),
            "to principled": lambda _i: to_principled.ensure_to_principled_group("cloth"),
            "runtime": lambda i: i._ensure_runtime_ddna_roughness_group(),
            "tint adaptor": lambda i: i._ensure_tint_decal_adaptor_group(),
        }
        for kind, ensure in kinds.items():
            for in_table in (True, False):
                with self.subTest(kind=kind, in_table=in_table):
                    Case.setUp(self)
                    importer = self.importer()
                    old = ensure(importer)
                    name = old.name
                    self.make_old(old)
                    if kind == "tint adaptor":
                        old.nodes.clear()
                    tree = (self.registry()[0] if in_table else bpy.data.materials.new("user")).node_tree
                    node, value = tree.nodes.new("ShaderNodeGroup"), tree.nodes.new("ShaderNodeValue")
                    node.node_tree = old
                    tree.links.new(value.outputs[0], node.inputs[0])
                    new = ensure(importer)
                    self.assertEqual(new.name, name)
                    self.assertFalse(self.is_old(new))
                    self.assertEqual(node.node_tree != new, in_table)
                    if in_table:
                        self.assertTrue(node.inputs[0].is_linked)
                        self.assertTrue(self.is_old(node.node_tree))
                    self.assertEqual(ensure(importer), new, "it is made once")


class NoTableTests(Case):
    def test_a_package_with_no_table_goes_the_way_of_today(self) -> None:
        for prop in (PAINTS, REGISTRY, ACTIVE):
            del self.root[prop]
        with mock.patch.object(PackageImporter, "rebuild_object_materials", autospec=True,
                               side_effect=PackageImporter.rebuild_object_materials) as rebuild:
            self.swap("variant")
        self.assertTrue(rebuild.called)
        self.assertEqual(self.colours(), [COLOURS["variant"]] * 2)


if __name__ == "__main__":
    starbreaker_addon.register()
    make_table_file()
    result = unittest.main(argv=["paint_table"], exit=False, verbosity=2).result
    (FOLDER / "result.json").write_text(json.dumps({"run": result.testsRun, "good": result.wasSuccessful()}))
    if not result.wasSuccessful():
        raise SystemExit(1)
