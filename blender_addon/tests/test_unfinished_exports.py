"""A paint, an outfit or a hair style that the exporter did not finish: the add-on changes nothing and says what to do
(WOR-3924). It has no code to finish the materials itself. Names are synthetic. Without Blender."""

from __future__ import annotations

import json
import sys
import types
import unittest
from unittest import mock

import fake_nodes

fake_nodes.install()

# These two draw and move bones: they need the real `bpy` and `mathutils`.
_DRAWING = {f"starbreaker_addon.character.{name}": mock.MagicMock() for name in ("picture", "body_shape_scene")}
with mock.patch.dict(sys.modules, _DRAWING):
    from starbreaker_addon.character import armour_scene, choice_table, choices_scene, finished_items, relief_meshes  # noqa: E402
from starbreaker_addon.runtime import material_handoff, package_passes, paint_table  # noqa: E402


class PaintTests(unittest.TestCase):
    def refuse(self, slots=(1, -1, -3), hosts=True, sheets=True, decals=True) -> None:
        part = types.SimpleNamespace(obj=types.SimpleNamespace(name="hull"), slots=[[1, 1, 1], list(slots)])
        table = types.SimpleNamespace(
            header=types.SimpleNamespace(has_hosts=hosts, has_sheets=sheets), parts=[part],
            paints=[types.SimpleNamespace(id="a", name="A"), types.SimpleNamespace(id="b", name="Paint B")])
        paint_table._refuse_unfinished({paint_table.PROP_PAINT_DECALS: 1} if decals else {}, table, 1)

    def test_a_finished_paint_is_taken(self) -> None:
        self.refuse()  # an empty slot and a slot with no record are finished

    def test_each_part_that_the_exporter_left_is_named(self) -> None:
        for text, options in (("hull", {"slots": (1, -2, 1)}), ("relief decals", {"hosts": False}),
                              ("projected decals", {"decals": False}), ("raised sheets", {"sheets": False})):
            with self.subTest(text), self.assertRaisesRegex(
                    RuntimeError, rf"did not finish the paint Paint B \({text}\)\. Nothing was changed\. Export the package again"):
                self.refuse(**options)

    def test_a_slot_that_only_another_paint_left_is_no_fault(self) -> None:
        table = types.SimpleNamespace(
            header=types.SimpleNamespace(has_hosts=True, has_sheets=True), paints=[],
            parts=[types.SimpleNamespace(obj=None, slots=[[-2], [1]])])
        paint_table._refuse_unfinished({paint_table.PROP_PAINT_DECALS: 1}, table, 1)


class PackageFilesTests(unittest.TestCase):
    """The package folder was moved, and the exporter left the step of the lamps to the add-on (WOR-4285)."""

    def change_paint(self, has_blockers: bool, load: mock.Mock) -> mock.Mock:
        """Change the paint; the changes that it began. `load` reads the files of the package."""
        paints = [types.SimpleNamespace(id=name, name=name) for name in "ab"]
        table = types.SimpleNamespace(header=types.SimpleNamespace(has_blockers=has_blockers), parts=[], paints=paints, active=0)
        changes = mock.Mock(side_effect=KeyError("the first change"))
        with mock.patch.multiple(
                paint_table, _read=lambda _root: table, _refuse_unfinished=mock.Mock(), own_objects=lambda _root: [],
                is_game_match=lambda _context: False, meshes_of_others=mock.Mock(), Changes=changes), \
                mock.patch.object(package_passes, "PackagePasses", load):
            try:
                paint_table.apply_paint_from_table(None, {}, "b")
            except KeyError:
                pass
        return changes

    def test_missing_files_stop_the_change_of_the_paint_before_it_begins(self) -> None:
        for error in (RuntimeError("synthetic"), FileNotFoundError("synthetic")):
            with self.subTest(type(error)), self.assertRaisesRegex(RuntimeError, "synthetic.*Nothing was changed"):
                self.change_paint(False, mock.Mock(side_effect=error))

    def test_a_finished_table_reads_no_file(self) -> None:
        load = mock.Mock()
        self.assertEqual((self.change_paint(True, load).call_count, load.call_count), (1, 0))
        self.assertEqual((self.change_paint(False, load).call_count, load.call_count), (1, 1))


def block(left=(), slots=("m_a",)) -> dict:
    return {"left": list(left), "material_slots": {"arms": list(slots)}, "relief_meshes": {}, "materials_file": "Packages/Me/arms.blend"}


def outfit(finished: dict | None, **parts: dict) -> dict:
    return {"finished": finished, "pieces": [{"object": name, "finished": part} for name, part in parts.items()]}


DONE = {"schema": finished_items.FINISHED_SCHEMA, "passes": {"pom_foreign_hosts": 1, "raised_sheets": 1}}


class OutfitTests(unittest.TestCase):
    def plan(self, previous: dict, new: dict, version: int | None = material_handoff.MATERIAL_WRITER_VERSION):
        ready = {"schema": 1, "materials": 1, "passes": {}} | ({} if version is None else {"material_version": version})
        root = {"starbreaker_ready": json.dumps(ready), "starbreaker_scene_path": "Packages/Me/scene.json",
                "starbreaker_package_name": "Me"}
        with mock.patch.object(finished_items, "_names_in", lambda _path: ({"m_a"}, set())), \
                mock.patch.object(finished_items, "_check_slots"):
            return finished_items.plan(root, mock.MagicMock(), previous, new)

    def test_a_finished_outfit_is_planned(self) -> None:
        plan = self.plan(outfit(DONE), outfit(DONE, arms=block()))
        self.assertEqual((plan.changed, plan.outfit_changed), (frozenset({"arms"}), True))

    def test_what_the_exporter_left_stops_the_change(self) -> None:
        for name, new, text in (
            ("a result of an older program", outfit(None, arms=block()), "did not write the materials.*newest program"),
            ("a newer schema", outfit(DONE | {"schema": 99}, arms=block()), "did not write the materials"),
            ("no hosts", outfit(DONE | {"passes": {}}, arms=block()), "the decals over another item, the raised sheets"),
            ("no raised sheets", outfit(DONE | {"passes": {"pom_foreign_hosts": 1}}, arms=block()), r"\(the raised sheets\)"),
            ("a part that is left", outfit(DONE, arms=block(left=["skin"])), r"\(arms\).*fault of the exporter"),
            ("an empty slot", outfit(DONE, arms=block(slots=("m_a", None))), r"\(arms\)"),
        ):
            with self.subTest(name), self.assertRaisesRegex(finished_items.ItemFileError, text) as caught:
                self.plan(outfit(DONE), new)
            self.assertIn("Nothing was changed", str(caught.exception))

    def test_a_part_that_stays_as_it_was_left_does_not_stop_a_change_of_another_part(self) -> None:
        arms = block(left=["skin"])
        plan = self.plan(outfit(DONE, arms=arms), outfit(DONE, arms=arms, legs=block()))
        self.assertEqual(plan.changed, frozenset({"legs"}))

    def test_an_old_export_can_only_keep_its_outfit(self) -> None:
        worn = outfit(None)
        self.assertFalse(self.plan(worn, worn, version=None).outfit_changed)
        with self.assertRaisesRegex(finished_items.ItemFileError, "old export"):
            self.plan(worn, outfit(DONE, arms=block()), version=None)


class Item:
    """An object with a mesh: of a library, or a cut copy that comes from one."""

    def __init__(self, cut: bool = False) -> None:
        self.data = types.SimpleNamespace(library="file", get={}.get)
        if cut:
            self.data = types.SimpleNamespace(library=None, get={relief_meshes.PROP_SOURCE_MESH: self.data}.get)


class ReliefSwapTests(unittest.TestCase):
    def test_a_cut_mesh_that_the_user_edited_stays_and_the_others_change(self) -> None:
        new, cut, edited, plain, gone = Item(), Item(cut=True), Item(cut=True), Item(), Item(cut=True)
        reliefs = {item: {"mesh": "m"} for item in (new, cut, edited)}  # `gone` has no decal over another item now
        with mock.patch.object(relief_meshes, "has_source", lambda item: item.data.library is None), \
                mock.patch.object(relief_meshes, "is_edited", lambda mesh: mesh is edited.data):
            swap, kept = relief_meshes.plan_swap([new, cut, edited, plain, gone], reliefs, set())
            self.assertEqual((swap, kept), ([new, cut, gone], {edited}))
            self.assertEqual(relief_meshes.plan_swap([cut], reliefs, {cut}), ([], set()), "a part that stays")


class ChoiceTests(unittest.TestCase):
    def test_a_style_whose_materials_are_not_finished_changes_nothing(self) -> None:
        option = types.SimpleNamespace(id="style_b", title="Style B", exported=True)
        slot = types.SimpleNamespace(id="hair", kind=choices_scene.ITEM, title="Hair", option=lambda _id: option)
        scalp = mock.MagicMock(type="MESH")
        root = {}
        with mock.patch.object(choices_scene, "package_scene", lambda _root: ({}, types.SimpleNamespace(slot=lambda _id: slot))), \
                mock.patch.object(choices_scene.choices, "chosen_options", lambda *_: {}), \
                mock.patch.object(choices_scene, "_linked", lambda *_: {scalp: "b.materials.json"}), \
                mock.patch.object(armour_scene, "refresh_visibility") as shown:
            for name, read, text in (
                ("no row for the scalp", mock.Mock(return_value={}), "did not finish the materials of Style B. Nothing was changed"),
                ("a broken table", mock.Mock(side_effect=choice_table.ChoiceTableError("synthetic")), "synthetic"),
            ):
                with self.subTest(name), mock.patch.object(choice_table, "read", read), \
                        self.assertRaisesRegex(choices_scene.ChoiceError, text):
                    choices_scene.choose(None, root, "hair", "style_b")
        self.assertEqual((root, shown.call_count, scalp.__setitem__.call_count), ({}, 0, 0))


if __name__ == "__main__":
    unittest.main()
