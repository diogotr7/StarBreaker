"""Strict retirement verification must stop before any hand-made shading work."""

import inspect
import os
import types
import unittest
from unittest import mock

import fake_nodes

fake_nodes.install()
from starbreaker_addon.runtime.importer.builders import BuildersMixin
from starbreaker_addon.runtime.importer import translated


class StrictMaterialsTests(unittest.TestCase):
    def test_every_family_builder_refuses_before_touching_the_material(self):
        # An empty host/material deliberately cannot execute any shader work.
        for mixin in (BuildersMixin,):
            for name, method in inspect.getmembers(mixin, inspect.isfunction):
                if not (name.startswith('_build_') and name.endswith('_material')):
                    continue
                if name in ('_build_managed_material', '_build_nodraw_material'):
                    continue  # shared lifecycle / visibility, not family shading
                with self.subTest(builder=name), mock.patch.dict(os.environ, STARBREAKER_STRICT_TRANSLATED='1'):
                    args = [types.SimpleNamespace(name='synthetic material')]
                    args += [None] * (len(inspect.signature(method).parameters) - 2)
                    with self.assertRaisesRegex(RuntimeError, 'strict translated.*' + name):
                        method(types.SimpleNamespace(), *args)

    def test_strict_mode_checks_cached_hand_port_materials(self):
        from starbreaker_addon.runtime.importer.translated import TranslatedMixin
        from starbreaker_addon.runtime.constants import MATERIAL_BUILT_HAND_PORT, PROP_MATERIAL_SOURCE
        importer = TranslatedMixin()
        importer._translation_for = lambda *args: None
        material = {PROP_MATERIAL_SOURCE: MATERIAL_BUILT_HAND_PORT}
        material = type('Material', (dict,), {'name': 'synthetic cached material'})(material)
        with mock.patch.dict(os.environ, STARBREAKER_STRICT_TRANSLATED='1'):
            record = types.SimpleNamespace(raw={}, shader_family='Sky', activation_state='active')  # excluded: still a hand port
            self.assertTrue(importer._material_source_is_stale(material, record, None))


import test_translated as base
import shader_graph_samples as samples
from starbreaker_addon.runtime import shader_graph_plan as planning
from starbreaker_addon.runtime.importer.strict_materials import LegacyBuilderError, legacy_builder


class StrictLifecycleTests(base.TranslatedCase):
    def importer(self):
        class Importer(base.Importer, BuildersMixin, base.MaterialsMixin):
            def _palette_scope(self, palette=None):
                return 'synthetic scope'

            def _sweep_unreachable_nodes(self, material):
                pass

            def _report_missing_palette_finish(self, material, palette):
                pass
        return Importer(self.root)

    def managed(self, importer, record, ui_image=None):
        material = fake_nodes.Material('synthetic lifecycle')
        from starbreaker_addon.manifest import SubmaterialRecord
        # 'Sky': an excluded family, the only one that still reaches a hand-made builder.
        record = SubmaterialRecord.from_value({**record.raw, 'shader_family': 'Sky',
            'submaterial_name': record.submaterial_name, 'activation_state': 'active'})
        sidecar = types.SimpleNamespace(normalized_export_relative_path='Data/synthetic.materials.json', source_material_path=None)
        importer._build_managed_material(material, '', sidecar, record, None, 'synthetic identity', ui_image)
        return material

    def test_missing_graph_stops_at_the_family_builder_with_the_reason(self):
        record = self.record(samples.constants())
        record.raw.clear()
        with mock.patch.dict(os.environ, STARBREAKER_STRICT_TRANSLATED='1'):
            with self.assertRaisesRegex(LegacyBuilderError, 'no graph for this material'):
                self.managed(self.importer(), record)

    def test_an_object_with_no_ui_image_is_translated_not_refused(self):
        document = samples.document('strict-screen', [samples.UV, samples.texture('Map', 'srgb')],
            [{'id': 'read', 'op': 'sample', 'args': [{'input': 'UV'}], 'texture': 'Map'}],
            {'emission': {'op': 'read', 'output': 'color'}})
        record = self.record(document)
        record.raw[planning.SIDECAR_FIELD]['textures']['Map'] = planning.RENDER_TO_TEXTURE
        # WOR-1416: its render target is the image with all channels 0; no builder is entered.
        with mock.patch.dict(os.environ, STARBREAKER_STRICT_TRANSLATED='1'), \
                mock.patch.object(translated, 'render_target_no_image', return_value=None):
            material = self.managed(self.importer(), record)
        from starbreaker_addon.runtime.constants import PROP_MATERIAL_SOURCE, MATERIAL_BUILT_TRANSLATED
        self.assertEqual(material[PROP_MATERIAL_SOURCE], MATERIAL_BUILT_TRANSLATED)

    def test_translated_builds_still_apply_shared_identity_and_settings(self):
        record = self.record(samples.constants())
        with mock.patch.dict(os.environ, STARBREAKER_STRICT_TRANSLATED='1'):
            material = self.managed(self.importer(), record)
        from starbreaker_addon.runtime.constants import PROP_MATERIAL_IDENTITY, PROP_MATERIAL_SOURCE, MATERIAL_BUILT_TRANSLATED
        self.assertEqual(material[PROP_MATERIAL_IDENTITY], 'synthetic identity')
        self.assertEqual(material[PROP_MATERIAL_SOURCE], MATERIAL_BUILT_TRANSLATED)
        self.assertFalse(material.use_backface_culling)

    def test_strict_mode_does_not_reuse_an_importer_cached_hand_port(self):
        from starbreaker_addon.manifest import MaterialSidecar, SubmaterialRecord
        from starbreaker_addon.runtime.constants import PROP_MATERIAL_SOURCE, MATERIAL_BUILT_HAND_PORT
        importer = self.importer()
        record = SubmaterialRecord.from_value({'index': 0, 'submaterial_name': 'surface',
            'shader_family': 'Sky', 'activation_state': 'active'})
        sidecar = MaterialSidecar.from_value({'source_material_path': 'Data/synthetic.mtl'})
        material = fake_nodes.Material('synthetic cached hand port')
        material[PROP_MATERIAL_SOURCE] = MATERIAL_BUILT_HAND_PORT
        importer.material_identity_cache = {('', 0, 'synthetic scope', '', False): 'synthetic identity'}
        importer.material_cache = {'synthetic identity': material}
        importer.material_identity_index = {}
        importer._reusable_material = lambda *args: material
        importer._local_editable_material = lambda *args: (material, False)
        with mock.patch.dict(os.environ, STARBREAKER_STRICT_TRANSLATED='1'):
            with self.assertRaises(LegacyBuilderError):
                importer.material_for_submaterial('', sidecar, record, None)

    def test_normal_mode_keeps_the_original_builder_result(self):
        @legacy_builder
        def builder(self, material, value):
            return value
        with mock.patch.dict(os.environ, STARBREAKER_STRICT_TRANSLATED='0'):
            self.assertEqual(builder(None, None, 7), 7)


if __name__ == '__main__':
    unittest.main()
