"""Lamp -> light record lookup of the area-light pass (WOR-1863)."""
import importlib.util
from pathlib import Path
import unittest

from starbreaker_addon.manifest import SceneManifest

PATH = Path(__file__).resolve().parents[1] / "starbreaker_addon/runtime/area_light_records.py"
SPEC = importlib.util.spec_from_file_location("area_light_records_under_test", PATH)
alr = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(alr)

SCENE = SceneManifest.from_value({
    "root_entity": {"entity_name": "root", "lights": [{"name": "nav", "shadow_casting": False}]},
    "children": [{"entity_name": "child", "lights": [{"name": "lamp", "shadow_casting": True}]}],
    "interiors": [
        {"name": "int", "lights": [{"name": "lamp", "affects_this_area_only": True, "shadow_casting": False}]},
        {"name": "ext", "lights": [{"name": "ext_lamp"}]},
    ],
})


class AreaLightRecordTests(unittest.TestCase):
    def setUp(self):
        self.records = alr.light_records_by_owner(SCENE)

    def test_interior_lamp_reads_its_own_container_first(self):
        self.assertTrue(alr.lamp_record(self.records, 0, "lamp")["affects_this_area_only"])
        self.assertTrue(alr.lamp_record(self.records, None, "lamp")["shadow_casting"])

    def test_entity_lamp_under_an_interior_anchor_falls_back_to_the_entities(self):
        # scene.blend parents root-entity lamps under an interior anchor.
        self.assertEqual(alr.lamp_record(self.records, 1, "nav")["name"], "nav")
        self.assertIsNone(alr.lamp_record(self.records, 1, "missing"))

    def test_source_name_strips_the_blender_suffix_only_without_a_stored_name(self):
        self.assertEqual(alr.source_name(None, "synthetic_lamp.002"), "synthetic_lamp")
        self.assertEqual(alr.source_name("stored", "other.001"), "stored")


if __name__ == "__main__":
    unittest.main()
