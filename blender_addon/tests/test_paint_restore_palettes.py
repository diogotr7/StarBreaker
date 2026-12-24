"""Returning to the authored paint restores each exterior instance's palette."""
from contextlib import nullcontext
import sys
import types
import unittest
from unittest.mock import patch

from test_package_ops import FakeObject, _load_package_ops


class PaintRestorePaletteTests(unittest.TestCase):
    def check_restore(self, active_sidecar, explicit_palette=True, root_paint_sidecar=None):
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
        paints = {}
        if root_paint_sidecar:
            # A paint variant that shares the root palette id but has its own exterior sidecar.
            paints['synthetic/base'] = types.SimpleNamespace(exterior_material_sidecar=root_paint_sidecar)
            expected_palette = 'synthetic/base'
        package = types.SimpleNamespace(paints=paints,
            load_material_sidecar=lambda _: types.SimpleNamespace(raw={'authored_material_set': {'attributes': [
                {'name': 'DefaultPalette', 'value': 'synthetic-default'}]}}),
            liveries={'default': types.SimpleNamespace(material_sidecars=['base.materials.json'])},
            scene=types.SimpleNamespace(interiors=[], root_entity=types.SimpleNamespace(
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

            def drawn_host_slots(self, package_root) -> dict:
                return {}

            def repaint_decal_copies(self, package_root, slots_before) -> None:
                pass

        with (
            patch.object(sys.modules['sb_pkg_test_runtime.importer'], 'PackageImporter', Importer),
            patch.object(ops, '_load_package_from_root', return_value=package),
            patch.object(ops, '_scene_instance_from_object', return_value=instance),
            patch.object(ops, '_suspend_heavy_viewports', side_effect=lambda _: nullcontext()),
            patch.object(ops, '_temporary_object_mode', side_effect=lambda _: nullcontext()),
            patch.object(ops, 'apply_palette_to_package_root', return_value=0) as fast,
        ):
            self.assertEqual(ops.apply_paint_to_package_root(types.SimpleNamespace(), root, 'synthetic/base'), 1)
        self.assertEqual(rebuilt, [(root_paint_sidecar or 'base.materials.json', expected_palette)])
        fast.assert_not_called()
        self.assertEqual(root[ops.PROP_PALETTE_ID], 'synthetic/base')
        if root_paint_sidecar:
            self.assertEqual(root[ops.PROP_PAINT_VARIANT_SIDECAR], root_paint_sidecar)
        else:
            self.assertNotIn(ops.PROP_PAINT_VARIANT_SIDECAR, root)

    def test_restore_after_a_sidecar_paint_keeps_the_authored_component_palette(self):
        self.check_restore(True)

    def test_restore_after_a_palette_only_paint_rebuilds_the_authored_component_palette(self):
        self.check_restore(False)

    def test_restore_uses_the_sidecar_default_when_the_instance_has_no_palette(self):
        self.check_restore(True, explicit_palette=False)

    def test_a_paint_with_the_root_palette_id_keeps_its_exterior_sidecar(self):
        # WOR-1054 review: sharing the root palette id must not drop the paint's own sidecar.
        self.check_restore(False, root_paint_sidecar='paint.materials.json')
