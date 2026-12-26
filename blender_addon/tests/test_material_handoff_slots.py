"""An object with finished and empty slots: the load refresh builds only the empty ones (WOR-3217).

The exporter's finished material is made here by the add-on itself, then marked as the
exporter marks it. It has another identity than the add-on would give it, so a kept slot is
not only a reused one. Records are synthetic."""

from __future__ import annotations

import json
import types
import unittest
from unittest import mock

from test_decal_offset import FakeMaterial, FakeObject, FakeSlot
import test_ui_image_slots as slots_base
import test_translated as base

import bpy  # noqa: E402
import shader_graph_samples as samples  # noqa: E402
from starbreaker_addon.manifest import MaterialSidecar  # noqa: E402

WRITER = "starbreaker_material_writer"
SIDECAR = "Data/synthetic/hull_TEX0.materials.json"


class _Importer(slots_base._Importer):
    """The real rebuild; the decal host binding is recorded (it has its own tests)."""

    def _rebind_mesh_decal_for_host(self, obj, **kwargs):
        self.bound = getattr(self, "bound", []) + [(obj.name, set(kwargs.get("finished_slots", ())))]
        return 0


class FinishedSlotTests(base.TranslatedCase):
    def setUp(self) -> None:
        super().setUp()
        patch = mock.patch.object(bpy.data, "materials", slots_base._Materials(), create=True)
        patch.start()
        self.addCleanup(patch.stop)
        raw = self.record(samples.constants()).raw
        records = [
            {**raw, "index": index, "submaterial_name": name, "shader_family": "Synthetic", "activation_state": "active"}
            for index, name in enumerate(("hull", "trim"))
        ]
        self.sidecar = MaterialSidecar.from_value({"submaterials": records})
        self.mesh = slots_base._Mesh(polygons=[], vertex_count=0)

    def importer(self, keep: bool):
        importer = _Importer(self.root, self.sidecar)
        importer.keep_finished_slots = keep
        return importer

    def object(self, *materials, name="mixed"):
        return FakeObject(
            material_slots=[FakeSlot(material) for material in materials],
            mesh=self.mesh,
            name=name,
            starbreaker_material_sidecar=SIDECAR,
            starbreaker_instance_json=json.dumps({"entity_name": name, "ui_bindings": []}),
        )

    def finished(self, writer="exporter:1"):
        """A stand-in for the exporter's material of slot 0."""
        built = self.object(FakeMaterial("ship:hull"), FakeMaterial("ship:trim"), name="source")
        self.importer(False).rebuild_object_materials(built, None)
        material = built.material_slots[0].material
        bpy.data.materials.clear()
        bpy.data.materials.append(material)
        material["starbreaker_material_identity"] = "exporter identity"
        material[WRITER] = writer
        return material

    def test_the_finished_slot_is_kept_and_the_empty_slot_is_built(self) -> None:
        finished = self.finished()
        empty = FakeMaterial("ship:trim")
        obj = self.object(finished, empty)
        importer = self.importer(True)
        self.assertEqual(importer.rebuild_object_materials(obj, None), 1)
        self.assertIs(obj.material_slots[0].material, finished)
        self.assertEqual(finished["starbreaker_material_identity"], "exporter identity")
        built = obj.material_slots[1].material
        self.assertIsNot(built, empty)
        self.assertTrue(len(built.node_tree.nodes))
        self.assertNotIn(WRITER, built)
        self.assertEqual(len(importer.bound), 1, "the decal host binding still runs")

    def test_an_object_with_only_finished_slots_gets_both_face_modifiers(self) -> None:
        # No slot is built, but the NoDraw faces still lie on the hull plate (WOR-3495) and
        # the panes of a canopy on each other (WOR-3667). NoDraw first: glass goes after it.
        from starbreaker_addon.runtime.importer import orchestration

        finished = self.finished()
        obj = self.object(finished, finished)
        calls = mock.Mock()
        with mock.patch.object(orchestration, "hide_nodraw_faces", calls.hide_nodraw_faces), \
                mock.patch.object(orchestration, "separate_glass_panes", calls.separate_glass_panes):
            self.assertEqual(self.importer(True).rebuild_object_materials(obj, None), 0)
        self.assertEqual(calls.mock_calls, [mock.call.hide_nodraw_faces(obj), mock.call.separate_glass_panes(obj)])

    def test_a_second_object_of_the_mesh_keeps_its_own_finished_slot(self) -> None:
        # The layout cache is per mesh and palette: it must not hand one object's slots to another.
        first, second = self.finished(), None
        importer = self.importer(True)
        plain = self.object(FakeMaterial("ship:hull"), FakeMaterial("ship:trim"), name="plain")
        importer.rebuild_object_materials(plain, None)
        second = self.object(first, FakeMaterial("ship:trim"), name="mixed")
        importer.rebuild_object_materials(second, None)
        self.assertIs(second.material_slots[0].material, first)
        self.assertIsNot(plain.material_slots[0].material, first)
        self.assertIs(second.material_slots[1].material, plain.material_slots[1].material)

    def test_a_raised_sheet_is_kept_only_while_its_pass_is(self) -> None:
        """The copy of the exporter has no mark, like each copy of the add-on (WOR-3850)."""
        sheet = self.finished()
        del sheet[WRITER]
        sheet["starbreaker_raised_sheet_source"] = "ship:hull"
        for keep in (True, False):
            with self.subTest(keep=keep):
                importer = self.importer(True)
                importer.keep_raised_sheets = keep
                obj = self.object(sheet, FakeMaterial("ship:trim"))
                importer.rebuild_object_materials(obj, None)
                self.assertEqual(obj.material_slots[0].material is sheet, keep)

    def test_a_paint_or_a_manual_refresh_does_not_keep_it(self) -> None:
        finished = self.finished()
        obj = self.object(finished, FakeMaterial("ship:trim"))
        self.assertEqual(self.importer(False).rebuild_object_materials(obj, None), 2)
        self.assertNotEqual(obj.material_slots[0].material["starbreaker_material_identity"], "exporter identity")
        self.assertNotIn(WRITER, obj.material_slots[0].material)

    def test_a_finished_slot_from_an_older_writer_or_emitter_is_built_again(self) -> None:
        from starbreaker_addon.runtime import material_handoff
        from starbreaker_addon.runtime.importer import graph_emit, to_principled

        finished = self.finished()
        self.assertTrue(material_handoff.is_finished_material(finished))
        with mock.patch.object(graph_emit, "EMITTER_VERSION", graph_emit.EMITTER_VERSION + 1):
            self.assertFalse(material_handoff.is_finished_material(finished))
            self.assertTrue(material_handoff.exporter_material_is_stale(finished))
        versions = {name: version + 1 for name, version in to_principled._VERSIONS.items()}
        with mock.patch.object(to_principled, "_VERSIONS", versions):
            self.assertFalse(material_handoff.is_finished_material(finished))
            obj = self.object(finished, FakeMaterial("ship:trim"))
            self.assertEqual(self.importer(True).rebuild_object_materials(obj, None), 2)
            self.assertNotIn(WRITER, obj.material_slots[0].material)
        with mock.patch.object(material_handoff, "MATERIAL_WRITER_VERSION", 2):
            finished[WRITER] = "exporter:1"
            self.assertFalse(material_handoff.is_finished_material(finished))

    def test_a_finished_slot_with_an_older_palette_group_is_built_again(self) -> None:
        from starbreaker_addon.runtime import material_handoff
        from starbreaker_addon.runtime.palette_utils import PALETTE_GROUP_VERSION

        finished = self.finished()
        group = {"starbreaker_palette_signature": f"{PALETTE_GROUP_VERSION}:0a1b"}
        tree = type("Tree", (dict,), {"name": "StarBreaker Palette ship 0a1b"})(group)
        finished.node_tree.nodes.append(types.SimpleNamespace(node_tree=tree))
        self.assertTrue(material_handoff.is_finished_material(finished))
        for old in ("palette_group_v0:0a1b", "0a1b"):
            tree["starbreaker_palette_signature"] = old
            self.assertFalse(material_handoff.is_finished_material(finished), old)

    def test_the_version_of_a_print_group_is_the_one_of_its_type(self) -> None:
        from starbreaker_addon.runtime.importer import to_principled as tp

        for kind, version in tp._VERSIONS.items():
            self.assertEqual(tp.to_principled_version(tp.to_principled_name(kind)), version)
            wanted = version if kind in tp.PRINT_LIGHTING_TYPES else None
            for suffix in ("", ".001"):
                with self.subTest(kind=kind, suffix=suffix):
                    self.assertEqual(tp.to_principled_version(tp.to_principled_name(kind, True) + suffix), wanted)

    def test_a_repaint_of_decal_copies_leaves_a_paint_table_material_alone(self) -> None:
        # A package with no table can show a clone from the table of another package in the file.
        from starbreaker_addon.runtime.importer.palette import PaletteMixin

        painted = []
        importer = PaletteMixin()
        importer.package = types.SimpleNamespace(palettes={"palette/b": types.SimpleNamespace(id="palette/b")})
        importer._ensure_palette_group = lambda palette: None
        importer._apply_palette_to_material = lambda material, palette, group: painted.append(material.name)
        clones = [FakeMaterial("ship:own__host_primary"), FakeMaterial("ship:table__host_primary")]
        for clone in clones:
            clone["starbreaker_palette_id"] = "palette/a"
            clone.as_pointer = lambda clone=clone: id(clone)
        importer.table_materials = frozenset({id(clones[1])})
        obj = FakeObject(
            material_slots=[FakeSlot(clone) for clone in clones], mesh=self.mesh, starbreaker_palette_id="palette/b")
        importer.repaint_decal_copies(types.SimpleNamespace(children_recursive=[obj]), {})
        self.assertEqual(painted, ["ship:own__host_primary"])

    def test_the_materials_of_the_paints_and_of_the_character_options_are_protected(self) -> None:
        from starbreaker_addon.runtime import paint_table

        paint, option, other = (self.finished() for _ in range(3))
        for material in (paint, option, other):
            material.as_pointer = lambda material=material: id(material)
        root = {"starbreaker_paint_registry": {"0": paint}, "starbreaker_choice_registry": {"0": option}}
        with mock.patch.object(paint_table, "_is_finished", lambda material: True):
            self.assertEqual(paint_table.table_materials([root, {"mesh": other}]), {id(paint), id(option)})

    def test_every_old_material_is_built_again_when_they_share_a_group(self) -> None:
        # The first build makes the shared group current in place: the others keep old nodes round it.
        from starbreaker_addon.runtime import material_handoff
        from starbreaker_addon.runtime.importer import graph_emit, to_principled

        raised = (
            (graph_emit, "EMITTER_VERSION", graph_emit.EMITTER_VERSION + 1),
            (to_principled, "_VERSIONS", {name: version + 1 for name, version in to_principled._VERSIONS.items()}),
        )
        for module, name, value in raised:
            for case in ("one object", "two objects", "stopped, then opened again"):
                with self.subTest(raised=name, case=case):
                    bpy.data.materials.clear()
                    source = self.object(FakeMaterial("ship:hull"), FakeMaterial("ship:trim"), name="source")
                    self.importer(False).rebuild_object_materials(source, None)
                    hull, trim = (slot.material for slot in source.material_slots)
                    hull[WRITER] = trim[WRITER] = "exporter:1"
                    if case == "one object":
                        objects = [self.object(hull, trim)]
                    else:
                        objects = [self.object(hull, FakeMaterial("ship:trim"), name="first"),
                                   self.object(FakeMaterial("ship:hull"), trim, name="second")]
                        # Not the material that the first object's empty slot gets.
                        trim["starbreaker_material_identity"] = "exporter identity"
                    with mock.patch.object(module, name, value):
                        importer = self.importer(True)
                        for obj in objects:
                            if case.startswith("stopped") and obj is objects[1]:
                                self.assertTrue(material_handoff.exporter_material_is_stale(trim))
                                importer = self.importer(True)
                            importer.rebuild_object_materials(obj, None)
                        for obj in objects:
                            for slot in obj.material_slots:
                                self.assertNotIn(WRITER, slot.material)
                                self.assertFalse(material_handoff.exporter_material_is_stale(slot.material))

    def test_a_current_material_stays_finished_when_an_old_one_is_built(self) -> None:
        finished = self.finished()
        old = FakeMaterial("ship:trim")
        old.node_tree.nodes.append(object())
        old[WRITER] = "exporter:0"
        bpy.data.materials.append(old)
        obj = self.object(finished, old)
        self.assertEqual(self.importer(True).rebuild_object_materials(obj, None), 1)
        self.assertIs(obj.material_slots[0].material, finished)
        self.assertEqual(finished[WRITER], "exporter:1")

    def test_an_image_of_the_exporter_gets_the_stamp_of_its_file(self) -> None:
        # Without the stamp the purge of unused images does not know that it is the add-on's.
        from starbreaker_addon.runtime.material_handoff import stamp_exporter_images

        def image(**props):
            return types.SimpleNamespace(get=props.get, library=None, filepath="//colour.png")

        new, stamped = image(starbreaker_stored_values=True), image(starbreaker_stored_values=True, starbreaker_source_mtime_ns="1")
        palette = image(starbreaker_source_mtime_ns="")
        importer = mock.Mock(_image_file_path=lambda _image: "/export/colour.png")
        stamp_exporter_images([new, stamped, palette, image()], importer)
        self.assertEqual(
            importer._refresh_image_source.call_args_list,
            [mock.call(new, "/export/colour.png"), mock.call(palette, "/export/colour.png")],
        )

    def test_a_material_of_the_add_on_is_never_a_finished_one(self) -> None:
        from starbreaker_addon.runtime import material_handoff

        for writer in (None, "", "add-on", "exporter:", "exporter:x"):
            with self.subTest(writer=writer):
                material = self.finished()
                if writer is None:
                    del material[WRITER]
                else:
                    material[WRITER] = writer
                self.assertFalse(material_handoff.is_finished_material(material))
                self.assertFalse(material_handoff.exporter_material_is_stale(material))

    def test_the_faces_of_a_finished_decal_clone_stay_in_its_slot(self) -> None:
        # The base decal in slot 0 would take them back in a full rebuild (WOR-1549).
        importer = self.importer(True)
        decal, clone = FakeMaterial("ship:decal"), FakeMaterial("ship:decal__host_primary")
        polygon = types.SimpleNamespace(material_index=1)
        obj = self.object(decal, clone)
        obj.data = types.SimpleNamespace(polygons=[polygon], get=lambda _name: None)
        importer._restore_generated_decal_host_variant_polygons(obj, protected_slot_count=2, finished_slots={1})
        self.assertEqual(polygon.material_index, 1)
        importer._restore_generated_decal_host_variant_polygons(obj, protected_slot_count=2)
        self.assertEqual(polygon.material_index, 0)

    def test_a_finished_decal_clone_is_the_one_that_a_later_bind_uses(self) -> None:
        # The bind of a relief decal to another object asks for the same clone by name: a new
        # build would replace the exporter's one in every slot that holds it (WOR-3845).
        parts = ("decal key", "host key", "relief_pom_host_v2")
        clone = self.finished()
        clone.as_pointer = lambda: id(clone)
        clone["starbreaker_material_identity"] = _Importer._decal_host_variant_identity(*parts)
        self.assertTrue(self.importer(True)._decal_host_variant_was_issued(clone, *parts))
        self.assertFalse(self.importer(True)._decal_host_variant_was_issued(clone, "decal key", "new host", parts[2]))
        self.assertFalse(self.importer(False)._decal_host_variant_was_issued(clone, *parts), "a full rebuild")
        clone[WRITER] = "exporter:0"
        self.assertFalse(self.importer(True)._decal_host_variant_was_issued(clone, *parts), "an older writer")


if __name__ == "__main__":
    unittest.main()
