"""Two objects with one mesh and one screen material, one with a UI and one without (WOR-3140).

The material's ``shader_graph`` record has ``ui_image_missing_data``: the graph is right only
for an object that no UI draws into (WOR-2761). Both objects keep the graph, but only the one
with a UI is reported (WOR-3226), so they must not share a material. These tests send both through
``rebuild_object_materials`` and the real material build and reuse. Records are synthetic."""

from __future__ import annotations

import json
import types
import unittest
from unittest import mock

from test_decal_offset import FakeMaterial, FakeMesh, FakeObject, FakeSlot
import fake_nodes

fake_nodes.install()

import bpy  # noqa: E402
import shader_graph_samples as samples  # noqa: E402
import test_translated as base  # noqa: E402
from starbreaker_addon.manifest import MaterialSidecar  # noqa: E402
from starbreaker_addon.runtime.constants import (  # noqa: E402
    MATERIAL_BUILT_TRANSLATED,
    PROP_MATERIAL_SOURCE,
    PROP_SUBMATERIAL_JSON,
)
from starbreaker_addon.runtime.importer.builders import BuildersMixin  # noqa: E402
from starbreaker_addon.runtime.importer.missing_data import MISSING_DATA_FIELD, UI_MISSING_DATA_FIELD  # noqa: E402
from starbreaker_addon.runtime.importer.orchestration import OrchestrationMixin  # noqa: E402

SIDECAR = "Data/synthetic/screen_TEX0.materials.json"
# A UI whose image failed: the image path is None for both objects, so only the binding differs.
UI_WITH_NO_IMAGE = [{"helper_name": "synthetic_screen", "generated_image_path": None}]
# How the material was built, and whether its record has the missing data.
EXPECTED = {"ui": (MATERIAL_BUILT_TRANSLATED, True), "no ui": (MATERIAL_BUILT_TRANSLATED, False)}


class _Materials(list):
    """``bpy.data.materials``."""

    def get(self, name):
        return next((material for material in self if material.name == name), None)

    def new(self, name):
        self.append(fake_nodes.Material(name))
        return self[-1]


class _Importer(base.Importer, BuildersMixin, base.MaterialsMixin, OrchestrationMixin):
    def __init__(self, root, sidecar):
        super().__init__(root)
        self.package.palettes = {}
        self.package.scene = types.SimpleNamespace(
            raw={}, root_entity=types.SimpleNamespace(palette_id=None), children=[], interiors=[]
        )
        self.package.load_material_sidecar = lambda path: sidecar
        self.package_root = None
        self.import_palette_override = None
        self.runtime_shared_groups_ready = True
        self.material_cache = {}
        self.material_identity_cache = {}
        self.material_identity_index = {}
        self.material_identity_index_ready = False
        self.slot_mapping_cache = {}
        self.sidecar_submaterials_by_index = {}
        self.sidecar_submaterials_by_name = {}
        self.sidecar_submaterials_by_name_all = {}

    def _palette_scope(self, palette=None):
        return "synthetic scope"

    def _sweep_unreachable_nodes(self, material):
        pass

    def _report_missing_palette_finish(self, material, palette):
        pass

    def _remove_replaced_slot_material(self, material):
        pass


class _Mesh(FakeMesh):
    """A mesh with no slot map and no slot names: the IDs come from the slots."""

    def get(self, _key, default=None):
        return default


class UiImageSlotTests(base.TranslatedCase):
    def setUp(self) -> None:
        super().setUp()
        patch = mock.patch.object(bpy.data, "materials", _Materials(), create=True)
        patch.start()
        self.addCleanup(patch.stop)

    def sources(self, order: tuple[str, ...], placeholder: str | None) -> dict[str, tuple[str, bool]]:
        """How the slot material of each object was built, with the objects built in ``order``."""
        raw = self.record(samples.constants()).raw
        raw["shader_graph"][UI_MISSING_DATA_FIELD] = {"cause": "runtime_value", "reason": "synthetic reason"}
        screen = {**raw, "index": 0, "submaterial_name": "screen", "shader_family": "Synthetic", "activation_state": "active"}
        importer = _Importer(self.root, MaterialSidecar.from_value({"submaterials": [screen]}))
        mesh = _Mesh(polygons=[], vertex_count=0)
        objects = {}
        for name in order:
            instance = {"entity_name": name, "ui_bindings": UI_WITH_NO_IMAGE if name == "ui" else []}
            objects[name] = FakeObject(
                material_slots=[FakeSlot(FakeMaterial(placeholder) if placeholder else None)],
                mesh=mesh,
                name=name,
                starbreaker_material_sidecar=SIDECAR,
                starbreaker_instance_json=json.dumps(instance),
            )
            self.assertEqual(importer.rebuild_object_materials(objects[name], None), 1)
        # Read after both builds: the second object must not change the first one's material.
        self.assertEqual(importer.translation_report()["missing_data"], {"runtime_value": 1})
        built = {name: obj.material_slots[0].material for name, obj in objects.items()}
        return {
            name: (material[PROP_MATERIAL_SOURCE], MISSING_DATA_FIELD in json.loads(material[PROP_SUBMATERIAL_JSON]))
            for name, material in built.items()
        }

    def check_both_orders(self, placeholder: str | None) -> None:
        for order in (("ui", "no ui"), ("no ui", "ui")):
            with self.subTest(order=order):
                bpy.data.materials.clear()
                self.assertEqual(self.sources(order, placeholder), EXPECTED)

    def test_a_slot_with_an_mtl_id(self) -> None:
        self.check_both_orders("ship:screen")

    def test_slots_with_no_mtl_id_are_filled_by_position(self) -> None:
        self.check_both_orders(None)


if __name__ == "__main__":
    unittest.main()
