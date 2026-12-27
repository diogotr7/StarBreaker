"""The material identity v15: plain text with the exporter's record key (WOR-3338).

A record with no ``record_key`` (an older export) keeps the v14 hash of the whole record.
"""
from __future__ import annotations

import unittest
from unittest import mock

import test_decal_offset as base  # installs the fake bpy

import bpy  # noqa: E402
from starbreaker_addon.manifest import MaterialSidecar, SubmaterialRecord  # noqa: E402
from starbreaker_addon.runtime.constants import PROP_MATERIAL_IDENTITY  # noqa: E402
from starbreaker_addon.runtime.importer.missing_data import UI_MISSING_DATA_FIELD, submaterial_for_ui_object  # noqa: E402
from starbreaker_addon.runtime.importer.slot_ids import hidden_submaterial  # noqa: E402
from starbreaker_addon.runtime.importer.utils import _material_identity, _material_name  # noqa: E402

SIDECAR_PATH = "Data/Objects/Ships/hull_TEX0.materials.json"
KEY, OTHER_KEY = "00112233445566778899aabbccddeeff", "ffeeddccbbaa99887766554433221100"


def record(key: str | None = KEY, index: int = 3) -> SubmaterialRecord:
    return SubmaterialRecord.from_value({
        "index": index, "submaterial_name": "panel", "blender_material_name": "hull_mtl_panel",
        "shader_graph": {UI_MISSING_DATA_FIELD: {"cause": "runtime_value", "reason": "synthetic"}},
        **({"record_key": key} if key else {}),
    })


class MaterialIdentityTests(unittest.TestCase):
    def setUp(self) -> None:
        self.sidecar = MaterialSidecar(
            geometry_path=None, normalized_export_relative_path=SIDECAR_PATH, source_material_path=None,
            palette_contract={}, submaterials=[], raw={},
        )
        patch = mock.patch.object(bpy.data, "materials", base.FakeMaterialsCollection(), create=True)
        patch.start()
        self.addCleanup(patch.stop)

    def identity(self, submaterial: SubmaterialRecord, scope: str = "scope") -> str:
        return _material_identity(SIDECAR_PATH, self.sidecar, submaterial, None, scope)

    def material(self, submaterial: SubmaterialRecord, importer=None, scope: str = "test-scope"):
        importer = importer or base.MaterialReuseImporterUnderTest()
        importer._palette_scope = lambda palette=None: scope
        return importer.material_for_submaterial(SIDECAR_PATH, self.sidecar, submaterial, None)

    def test_a_record_with_a_key_has_a_plain_text_identity(self) -> None:
        self.assertEqual(self.identity(record()), f"runtime_material_v15|{SIDECAR_PATH}|3|{KEY}|scope")

    def test_a_record_with_no_key_gets_the_v14_hash(self) -> None:
        # The fleet's v14, from before the record key: a file saved with it still finds its materials.
        self.assertEqual(self.identity(record(None)), "8f265f297e1a6ca7a04ded4a9f1bd266")

    def test_a_slot_that_the_sidecar_lacks_has_the_identity_that_the_exporter_writes(self) -> None:
        # WOR-4101: the exporter finishes it (``scene_materials.rs``, ``record_of_no_record``).
        hidden = hidden_submaterial(49, record())
        self.assertEqual(self.identity(hidden), f"runtime_material_v15|{SIDECAR_PATH}|49|no_record|scope")
        self.assertEqual(hidden.raw, {
            "index": 49, "record_key": "no_record", "shader": "NoDraw", "shader_family": "NoDraw",
            "submaterial_name": record().submaterial_name,
        })

    def test_a_ui_copy_of_a_record_has_its_own_material(self) -> None:
        # The copy keeps the record key (WOR-3226: the two objects never share a material).
        plain, with_ui = record(), submaterial_for_ui_object(record())
        self.assertEqual(plain.raw["record_key"], with_ui.raw["record_key"])
        importer = base.MaterialReuseImporterUnderTest()
        first, second = self.material(plain, importer), self.material(with_ui, importer)
        self.assertIsNot(first, second)
        self.assertNotEqual(first[PROP_MATERIAL_IDENTITY], second[PROP_MATERIAL_IDENTITY])

    def test_two_identities_with_one_preferred_name_get_two_names(self) -> None:
        self.material(record())  # holds the preferred name
        names = {
            _material_name(SIDECAR_PATH, self.sidecar, record(), self.identity(record(key), scope))
            for key, scope in ((KEY, "a"), (KEY, "b"), (OTHER_KEY, "a"))
        }
        self.assertEqual(len(names), 3, names)
        for name in names:
            self.assertRegex(name, r"^hull_mtl_panel#[0-9a-f]{8}$")

    def test_two_screens_of_one_record_get_two_names(self) -> None:
        # With one name, Blender numbers them (``.001``) in the order of the build. The name of a decal on a
        # screen, and the list of its receivers, have that number in them (WOR-3791).
        self.material(record())
        name = lambda image: _material_name(SIDECAR_PATH, self.sidecar, record(), f"{self.identity(record())}|ui:{image}")  # noqa: E731
        self.assertNotEqual(name("a.png"), name("b.png"))
        self.assertEqual(name("a.png"), name("a.png"))

    def test_a_later_import_reuses_the_material_until_the_key_changes(self) -> None:
        for key in (KEY, None):  # None: an older export
            with self.subTest(key=key), mock.patch.object(bpy.data, "materials", base.FakeMaterialsCollection()):
                first = self.material(record(key))
                again = base.MaterialReuseImporterUnderTest()
                self.assertIs(self.material(record(key), again), first)
                self.assertEqual(again.rebuild_calls, [])
                self.assertIsNot(self.material(record(OTHER_KEY)), first)

    def test_a_paint_change_and_back_finds_both_materials_again(self) -> None:
        for key in (KEY, None):
            with self.subTest(key=key), mock.patch.object(bpy.data, "materials", base.FakeMaterialsCollection()):
                importer = base.MaterialReuseImporterUnderTest()
                first = self.material(record(key), importer, "paint a")
                second = self.material(record(key), importer, "paint b")
                self.assertIsNot(first, second)
                importer.rebuild_calls.clear()
                self.assertIs(self.material(record(key), importer, "paint a"), first)
                self.assertIs(self.material(record(key), importer, "paint b"), second)
                self.assertEqual(importer.rebuild_calls, [])


if __name__ == "__main__":
    unittest.main()
