"""The shared missing-data group: a material with the exporter's ``missing_data``
field, or of any family but an excluded one whose translation fails, gets
``SB_MissingData``, never a hand-made shader, and the translation report counts it apart.
Records are synthetic."""

import os
import types
import unittest
from unittest import mock

import fake_nodes

fake_nodes.install()

import shader_graph_samples as samples  # noqa: E402
import test_translated as base  # noqa: E402
from starbreaker_addon.manifest import SubmaterialRecord  # noqa: E402
from starbreaker_addon.runtime.constants import (  # noqa: E402
    MATERIAL_BUILT_MISSING_DATA,
    MATERIAL_BUILT_TRANSLATED,
    PROP_MATERIAL_SOURCE,
)
from starbreaker_addon.runtime.importer import missing_data  # noqa: E402
from starbreaker_addon.runtime.importer.builders import BuildersMixin  # noqa: E402
from starbreaker_addon.templates import template_plan_for_submaterial  # noqa: E402


class MissingDataTests(base.TranslatedCase):
    def importer(self):
        hand = []

        class Importer(base.Importer, BuildersMixin, base.MaterialsMixin):
            def _palette_scope(self, palette=None):
                return "synthetic scope"

            def _sweep_unreachable_nodes(self, material):
                pass

            def _report_missing_palette_finish(self, material, palette):
                pass

            def _build_principled_material(self, material, *args):
                hand.append(material.name)

        importer = Importer(self.root)
        importer.hand = hand
        return importer

    def managed(self, importer, raw, family="Synthetic"):
        record = SubmaterialRecord.from_value(
            {**raw, "shader_family": family, "submaterial_name": "surface", "activation_state": "active"}
        )
        material = fake_nodes.Material(f"synthetic {family}")
        sidecar = types.SimpleNamespace(normalized_export_relative_path="Data/synthetic.materials.json", source_material_path=None)
        importer._build_managed_material(material, "", sidecar, record, None, "synthetic identity")
        return material

    def group_of(self, material):
        groups = [n for n in material.node_tree.nodes if n.bl_idname == "ShaderNodeGroup"]
        self.assertEqual(len(groups), 1)
        return groups[0]

    def test_a_screen_with_no_glow_keeps_its_graph_and_is_reported_only_for_an_object_with_a_ui(self):
        # WOR-2761: the graph is right for a render target with no UI (all channels 0).
        # WOR-3226: an object with a UI keeps the graph too (dark glass, not magenta) and the warning.
        raw = self.record(samples.constants()).raw
        missing = {"cause": "runtime_value", "reason": "no emission with the values of the material: x"}
        raw["shader_graph"][missing_data.UI_MISSING_DATA_FIELD] = missing
        record = SubmaterialRecord.from_value({**raw, "submaterial_name": "screen", "index": 6})
        with_ui = missing_data.submaterial_for_ui_object(record)
        self.assertEqual((with_ui.index, with_ui.raw["missing_data"]), (6, missing))
        self.assertEqual(with_ui.raw["shader_graph"], record.raw["shader_graph"])
        self.assertNotIn("missing_data", record.raw)  # the record of the other objects is not changed
        plain = self.importer()
        self.assertEqual(self.managed(plain, record.raw)[PROP_MATERIAL_SOURCE], MATERIAL_BUILT_TRANSLATED)
        self.assertEqual(plain.translation_report()["missing_data"], {})
        importer = self.importer()
        material = self.managed(importer, with_ui.raw)
        self.assertEqual(material[PROP_MATERIAL_SOURCE], MATERIAL_BUILT_TRANSLATED)
        warning = ({"runtime_value": 1}, {"runtime_value": f"surface: {missing['reason']}"})
        report = importer.translation_report()
        self.assertEqual((report["missing_data"], report["missing_data_examples"]), warning)
        # A refresh that keeps the material gives the same warning.
        again = self.importer()
        kept = SubmaterialRecord.from_value({**with_ui.raw, "shader_family": "Synthetic",
                                             "submaterial_name": "surface", "activation_state": "active"})
        self.assertFalse(again._material_source_is_stale(material, kept, None))
        report = again.translation_report()
        self.assertEqual((report["missing_data"], report["missing_data_examples"]), warning)

    def test_a_graph_with_no_condition_is_the_same_record_for_each_object(self):
        record = self.record(samples.constants())
        self.assertIs(missing_data.submaterial_for_ui_object(record), record)

    def test_a_material_with_missing_data_gets_the_shared_group(self):
        importer = self.importer()
        raw = {"missing_data": {"cause": "texture_file", "reason": "synthetic reason"}}
        material = self.managed(importer, raw)
        group = self.group_of(material)
        self.assertEqual(group.node_tree.name, missing_data.MISSING_DATA_GROUP)
        self.assertEqual(material[PROP_MATERIAL_SOURCE], MATERIAL_BUILT_MISSING_DATA)
        self.assertEqual(importer.hand, [])
        report = importer.translation_report()
        self.assertEqual(report["missing_data"], {"texture_file": 1})
        self.assertEqual((report["translated"], report["fallbacks"]), (0, []))
        # One group for all such materials.
        other = self.managed(importer, raw, family="Other")
        self.assertIs(self.group_of(other).node_tree, group.node_tree)

    def test_a_refused_material_of_a_family_that_is_not_excluded_gets_the_shared_group_and_is_counted(self):
        # WOR-1138: also a family the add-on has never seen (a later game patch).
        importer = self.importer()
        material = self.managed(importer, {})
        self.assertEqual(self.group_of(material).node_tree.name, missing_data.MISSING_DATA_GROUP)
        self.assertEqual(importer.hand, [])
        self.assertEqual(importer.translation_report()["missing_data"], {missing_data.MISSING_DATA_REFUSED: 1})

    def test_a_refused_material_keeps_why_its_translation_was_refused(self):
        # WOR-1915: "Translated: 0, hand port: 0" alone did not say why each material was refused.
        importer = self.importer()
        self.managed(importer, {})
        report = importer.translation_report()
        self.assertEqual(
            report["missing_data_examples"],
            {missing_data.MISSING_DATA_REFUSED: "surface: the package has no graph for this material"},
        )

    def test_a_reused_missing_data_material_is_counted_as_missing_data(self):
        # WOR-1116: a refresh that keeps a current missing-data material must not report it as a hand port.
        raw = {"missing_data": {"cause": "engine_slot", "reason": "synthetic reason"}}
        material = self.managed(self.importer(), raw)
        importer = self.importer()  # a new run: its report is empty
        record = SubmaterialRecord.from_value(
            {**raw, "shader_family": "Synthetic", "submaterial_name": "surface", "activation_state": "active"}
        )
        self.assertFalse(importer._material_source_is_stale(material, record, None))
        report = importer.translation_report()
        self.assertEqual((report["missing_data"], report["fallbacks"]), ({"engine_slot": 1}, []))

    def test_a_stencil_only_material_is_built_as_nodraw(self):
        # WOR-1277: `stencil_only` (in place of a graph) is invisible, as NoDraw: not missing data, not a hand port.
        importer = self.importer()
        importer._build_nodraw_material = mock.Mock()
        material = self.managed(importer, {"stencil_only": {"reason": "stencil only: synthetic reason"}})
        importer._build_nodraw_material.assert_called_once_with(material)
        self.assertEqual(importer.hand, [])
        self.assertEqual(importer.translation_report()["missing_data"], {})

    def test_a_reused_stencil_only_material_is_current_and_not_reported(self):
        # WOR-1277: the build of a nodraw material has no report entry and no graph; a refresh keeps it the same.
        raw = {"stencil_only": {"reason": "stencil only: synthetic reason"}}
        importer = self.importer()
        importer._build_nodraw_material = mock.Mock()
        material = self.managed(importer, raw)
        importer = self.importer()  # a new run: its report is empty
        record = SubmaterialRecord.from_value(
            {**raw, "shader_family": "Synthetic", "submaterial_name": "surface", "activation_state": "active"}
        )
        self.assertFalse(importer._material_source_is_stale(material, record, None))
        report = importer.translation_report()
        self.assertEqual((report["missing_data"], report["fallbacks"]), ({}, []))

    def inactive_decal(self):
        # The exporter's rule: a decal with no base colour file is inactive (`activation_state`).
        return SubmaterialRecord.from_value({
            "shader_family": "MeshDecal", "submaterial_name": "surface",
            "activation_state": {"state": "inactive", "reason": "missing_base_color_texture"},
        })

    def test_an_inactive_decal_that_is_refused_is_built_as_nodraw(self):
        # WOR-1395: the exporter marks it inactive; with no translation it draws nothing, not the marker.
        importer = self.importer()
        importer._build_nodraw_material = mock.Mock()
        material = fake_nodes.Material("synthetic inactive decal")
        sidecar = types.SimpleNamespace(normalized_export_relative_path="Data/synthetic.materials.json", source_material_path=None)
        importer._build_managed_material(material, "", sidecar, self.inactive_decal(), None, "synthetic identity")
        importer._build_nodraw_material.assert_called_once_with(material)
        self.assertNotEqual(material[PROP_MATERIAL_SOURCE], MATERIAL_BUILT_MISSING_DATA)
        self.assertEqual(importer.hand, [])
        report = importer.translation_report()
        self.assertEqual((report["missing_data"], report["fallbacks"]), ({}, []))

    def test_a_reused_inactive_decal_is_current_and_not_reported(self):
        # WOR-1395: a refresh keeps the NoDraw build of an inactive decal; it is neither missing data nor a fallback.
        importer = self.importer()
        importer._build_nodraw_material = mock.Mock()
        material = fake_nodes.Material("synthetic inactive decal")
        sidecar = types.SimpleNamespace(normalized_export_relative_path="Data/synthetic.materials.json", source_material_path=None)
        importer._build_managed_material(material, "", sidecar, self.inactive_decal(), None, "synthetic identity")
        importer = self.importer()  # a new run: its report is empty
        self.assertFalse(importer._material_source_is_stale(material, self.inactive_decal(), None))
        report = importer.translation_report()
        self.assertEqual((report["missing_data"], report["fallbacks"]), ({}, []))

    def test_a_missing_data_material_built_before_is_stale_once_it_is_inactive(self):
        # WOR-1395: scenes built before the rule carry the marker; a refresh rebuilds them as NoDraw.
        material = self.managed(self.importer(), {})
        self.assertEqual(material[PROP_MATERIAL_SOURCE], MATERIAL_BUILT_MISSING_DATA)
        self.assertTrue(self.importer()._material_source_is_stale(material, self.inactive_decal(), None))

    def test_no_retired_family_is_excluded(self):
        # The family tasks WOR-1112..1137: none of these may reach a hand-made shader again.
        retired = ("Illum", "HardSurface", "GlassPBR", "MeshDecal", "HairPBR", "Hair", "Layer", "LayerBlend_V2",
                   "DisplayScreen", "Monitor", "Decal", "UIMesh", "UIPlane", "Hologram", "HologramCIG",
                   "HolographicProjection", "Eye", "HumanSkin_V2", "Organic", "Vegetation", "Cloth",
                   "ScopePBR", "Scopes", "Shield", "Shield_FromConcept2", "Shield_Holo", "Shield_UVWVolume",
                   "AuxMesh", "CharCustomizerHighlighting", "JumpPointTunnel", "Lensoptics.Enable", "Lightning",
                   "QuantumDriveInternal", "SDFImpactGlow")
        for family in retired:
            self.assertNotIn(family, missing_data.EXCLUDED_FAMILIES)

    def test_the_excluded_families_are_the_owner_list(self):
        # The WOR-1042 plan, "Excluded" (revision 7), and the planet families (WOR-1308):
        # they keep the principled builder.
        self.assertEqual(missing_data.EXCLUDED_FAMILIES, frozenset({
            "Sky", "SkyHDR", "Starfield", "CubemapBackdrop.General", "Water", "WaterDecal", "WaterVolume",
            "Waterfall", "RaindropOccluder", "PlanetTerrain", "PlanetTerrainV5", "PlanetOcean", "FrozenOcean",
            "GeometryBeam", "LightBeam.LightBeam", "TemplBeamProc",
            "Laser_projectile", "Particles", "Particleimposter", "VFX_Transparent", "SpaceDust", "Common.Cloud",
            "DistanceClouds", "DistanceNebula", "VolumeObject", "Ping", "PingCIG", "MeshDataDebug",
            "SdfDebugDraw", "ReferenceImage", "UpscaleHalfRes", "",
        }))

    def test_a_vfx_transparent_surface_is_blended_with_the_opacity_and_diffuse_of_its_file(self):
        # WOR-3278: an opaque plan showed the raw noise texture of the Railen's cargo air shields.
        class Importer(base.Importer, BuildersMixin, base.MaterialsMixin):
            def _roughness_group_source_socket(self, *args, **kwargs):
                return None

            def _image_node(self, nodes, image_path, **kwargs):
                if image_path is None:
                    return None
                made = [n for n in nodes if n.bl_idname == "ShaderNodeTexImage"]
                return made[0] if made else nodes.new("ShaderNodeTexImage")

        record = SubmaterialRecord.from_value({
            "shader_family": "VFX_Transparent", "submaterial_name": "shield", "activation_state": "active",
            "alpha_config": {"opacity": 0.25}, "emissive": {"strength": 0.5},
            "authored_attributes": [{"name": "Diffuse", "value": "0.5,0.25,1"}],
            "texture_slots": [{"slot": "TexSlot1", "role": "base_color", "export_path": "synthetic_noise.png"}],
        })
        plan = template_plan_for_submaterial(record)
        self.assertEqual((plan.template_key, plan.blend_method, plan.uses_alpha), ("effects", "BLEND", True))
        material = fake_nodes.Material("synthetic shield")
        Importer(self.root)._build_principled_material(material, record, None, plan)
        nodes = material.node_tree.nodes
        surface = next(n for n in nodes if n.bl_idname == "ShaderNodeBsdfPrincipled")
        texture = next(n for n in nodes if n.bl_idname == "ShaderNodeTexImage")

        def factor(input_name, texture_output):
            """The node that multiplies the texture into the input, and its other operand."""
            node = surface.inputs[input_name].links[0].from_node
            self.assertEqual(node.operation, "MULTIPLY")
            self.assertIs(node.inputs[0].links[0].from_socket, texture.outputs[texture_output])
            return node.inputs[1].default_value

        self.assertEqual(tuple(factor("Base Color", "Color")), (0.5, 0.25, 1.0))
        self.assertEqual(factor("Alpha", "Alpha"), 0.25)
        self.assertEqual(surface.inputs["Emission Strength"].default_value, 0.5)

    def test_a_refused_layer_blend_v2_material_gets_the_shared_group(self):
        # WOR-1113: LayerBlend_V2 is retired; with no graph it never reaches the hand-made layered shader.
        importer = self.importer()
        material = self.managed(importer, {}, family="LayerBlend_V2")
        self.assertEqual(self.group_of(material).node_tree.name, missing_data.MISSING_DATA_GROUP)
        self.assertEqual(importer.hand, [])
        self.assertEqual(importer.translation_report()["missing_data"], {missing_data.MISSING_DATA_REFUSED: 1})

    def test_only_an_excluded_family_keeps_the_principled_builder(self):
        # The engine names shaders without case; a family with no table keeps the case of its .mtl.
        for family, hand in (("Sky", ["synthetic Sky"]), ("sky", ["synthetic sky"]), ("PARTICLEIMPOSTER", ["synthetic PARTICLEIMPOSTER"]),
                             ("PlanetTerrain", ["synthetic PlanetTerrain"]), ("", ["synthetic "]), ("ScopePBR", []),
                             ("Synthetic", [])):
            with self.subTest(family=family):
                importer = self.importer()
                material = self.managed(importer, {}, family=family)
                self.assertEqual(importer.hand, hand)
                if not hand:
                    self.assertEqual(self.group_of(material).node_tree.name, missing_data.MISSING_DATA_GROUP)

    def test_an_excluded_family_with_missing_data_gets_the_shared_group(self):
        importer = self.importer()
        material = self.managed(importer, {"missing_data": {"cause": "layer", "reason": "synthetic reason"}}, family="Sky")
        self.assertEqual(self.group_of(material).node_tree.name, missing_data.MISSING_DATA_GROUP)
        self.assertEqual(importer.hand, [])

    def test_strict_mode_accepts_the_shared_group(self):
        importer = self.importer()
        with mock.patch.dict(os.environ, STARBREAKER_STRICT_TRANSLATED="1"):
            material = self.managed(importer, {"missing_data": {"cause": "layer", "reason": "synthetic reason"}})
        self.assertEqual(material[PROP_MATERIAL_SOURCE], MATERIAL_BUILT_MISSING_DATA)


if __name__ == "__main__":
    unittest.main()
