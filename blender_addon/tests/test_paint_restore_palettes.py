"""Returning to the authored paint restores each exterior instance's palette."""
from contextlib import nullcontext
import sys
import types
import unittest
from unittest.mock import patch

from test_package_ops import FakeObject, _load_package_ops


class PaintRestorePaletteTests(unittest.TestCase):
    def check_restore(self, active_sidecar, explicit_palette=True):
        ops, _ = _load_package_ops()
        root = FakeObject('synthetic root', starbreaker_palette_id='synthetic/paint')
        if active_sidecar:
            root[ops.PROP_PAINT_VARIANT_SIDECAR] = 'variant.materials.json'
        child = FakeObject('synthetic component', starbreaker_material_sidecar=(
            'variant.materials.json' if active_sidecar else 'base.materials.json'))
        child.type = 'MESH'
        root.children.append(child)
        instance = types.SimpleNamespace(material_sidecar='base.materials.json',
            palette_id='synthetic/component' if explicit_palette else None)
        expected_palette = 'synthetic/component' if explicit_palette else 'palette/synthetic-default'
        package = types.SimpleNamespace(paints={},
            load_material_sidecar=lambda _: types.SimpleNamespace(raw={'authored_material_set': {'attributes': [
                {'name': 'DefaultPalette', 'value': 'synthetic-default'}]}}),
            liveries={'default': types.SimpleNamespace(material_sidecars=['base.materials.json'])},
            scene=types.SimpleNamespace(root_entity=types.SimpleNamespace(
                material_sidecar='base.materials.json', palette_id='synthetic/base')))
        rebuilt = []

        class Importer:
            def __init__(self, *args, **kwargs):
                pass

            def rebuild_object_materials(self, obj, palette_id):
                rebuilt.append((obj.get(ops.PROP_MATERIAL_SIDECAR), palette_id))
                return 1

            def publish_translation_report(self):
                return {}

        with (
            patch.object(sys.modules['sb_pkg_test_runtime.importer'], 'PackageImporter', Importer),
            patch.object(ops, '_load_package_from_root', return_value=package),
            patch.object(ops, '_scene_instance_from_object', return_value=instance),
            patch.object(ops, '_suspend_heavy_viewports', side_effect=lambda _: nullcontext()),
            patch.object(ops, '_temporary_object_mode', side_effect=lambda _: nullcontext()),
            patch.object(ops, 'apply_palette_to_package_root', return_value=0) as fast,
        ):
            self.assertEqual(ops.apply_paint_to_package_root(types.SimpleNamespace(), root, 'synthetic/base'), 1)
        self.assertEqual(rebuilt, [('base.materials.json', expected_palette)])
        fast.assert_not_called()
        self.assertEqual(root[ops.PROP_PALETTE_ID], 'synthetic/base')
        self.assertNotIn(ops.PROP_PAINT_VARIANT_SIDECAR, root)

    def test_restore_after_a_sidecar_paint_keeps_the_authored_component_palette(self):
        self.check_restore(True)

    def test_restore_after_a_palette_only_paint_rebuilds_the_authored_component_palette(self):
        self.check_restore(False)

    def test_restore_uses_the_sidecar_default_when_the_instance_has_no_palette(self):
        self.check_restore(True, explicit_palette=False)
