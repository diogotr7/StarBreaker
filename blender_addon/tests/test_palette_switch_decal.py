"""A palette-only paint switch builds the materials that read the palette's decal again (WOR-3115).

The decal image is in the material, not in the shared palette group, so the fast
path of ``apply_palette_to_package_root`` cannot swap it with the group.
"""
from __future__ import annotations

import json
import types
import unittest
from unittest import mock

import test_translated as base  # installs the fake bpy
import shader_graph_samples as samples

from starbreaker_addon.manifest import SubmaterialRecord
from starbreaker_addon.runtime import shader_graph_plan as planning
from starbreaker_addon.runtime.constants import (
    PROP_MATERIAL_IDENTITY, PROP_PALETTE_ID, PROP_SUBMATERIAL_JSON, PROP_TRANSLATED_VARIANT,
)
from starbreaker_addon.runtime.importer import orchestration, translated
from starbreaker_addon.runtime.importer.material_build import MaterialBuildMixin

SIDECAR = "Data/synthetic/hull.materials.json"
STENCIL = "Data/Textures/emblem_stencil.png"


class Importer(MaterialBuildMixin, base.Importer):
    apply_palette_to_package_root = orchestration.OrchestrationMixin.apply_palette_to_package_root

    def __init__(self, root, palettes, sidecar) -> None:
        super().__init__(root)
        self.package.palettes = palettes
        self.package.scene = types.SimpleNamespace(interiors=[], raw={})
        self.package.load_material_sidecar = lambda path: sidecar if path == SIDECAR else None
        self.context.view_layer = types.SimpleNamespace(update=lambda: None)
        self.repainted: list[str] = []

    def _effective_palette_id(self, palette_id):
        return palette_id

    def _ensure_runtime_shared_groups(self) -> None:
        pass

    def _ensure_palette_group(self, palette):
        return None

    def _apply_palette_to_material(self, material, palette, palette_group) -> None:
        self.repainted.append(material.name)

    def _ensure_runtime_nodraw_group(self):
        return self._wrapper_stub("StarBreaker Runtime NoDraw")

    def _sweep_unreachable_nodes(self, material) -> None:
        pass

    _apply_material_node_layout = _sweep_unreachable_nodes

    def _report_missing_palette_finish(self, material, palette) -> None:
        pass

    def _relief_pom_multiplies_host(self, material) -> bool:
        return False


class PaletteSwitchDecalTests(base.TranslatedCase):
    def setUp(self) -> None:
        super().setUp()
        document = samples.parallax(1)
        binding = self.record(document, {"Tiling": 2.0, "Depth": 0.3}).raw[planning.SIDECAR_FIELD]
        decal = {**binding, "textures": {**binding["textures"], "Base Map": translated.PALETTE_DECAL_TEXTURE}}
        (self.root / STENCIL).touch()

        def submaterial(index, name, graph, state="active"):
            return SubmaterialRecord.from_value({
                "index": index, "submaterial_name": name, "shader": "MeshDecal", "shader_family": "MeshDecal",
                "activation_state": {"state": state, "reason": "synthetic"}, planning.SIDECAR_FIELD: graph,
            })

        self.records = [
            submaterial(0, "active decal", decal),
            submaterial(1, "inactive decal", decal, "inactive"),
            submaterial(2, "other", binding),
        ]
        sidecar = types.SimpleNamespace(
            submaterials=self.records, normalized_export_relative_path=SIDECAR, source_material_path=None
        )

        def palette(name, source, exported):
            return types.SimpleNamespace(**{
                **vars(self.palette), "id": name, "decal_texture": exported,
                "raw": {**self.palette.raw, "decal": {"source_path": source, "export_path": exported}},
            })

        palettes = {p.id: p for p in (palette("palette/empty", "", None), palette("palette/emblem", STENCIL, STENCIL))}
        self.importer = Importer(self.root, palettes, sidecar)
        self.package_object = base.fake_nodes.Material("root")  # keeps the scope of each palette
        self.package_object.children_recursive = []
        self.materials = [base.fake_nodes.Material(r.submaterial_name) for r in self.records]
        for target, value in (("images", base.FakeImages()), ("materials", self.materials)):
            patch = mock.patch.object(base.bpy.data, target, value, create=True)
            patch.start()
            self.addCleanup(patch.stop)
        patch = mock.patch.object(orchestration, "_effective_exterior_material_sidecars", lambda *_: {SIDECAR})
        patch.start()
        self.addCleanup(patch.stop)
        for material, record in zip(self.materials, self.records):
            self.importer._build_managed_material(
                material, SIDECAR, sidecar, record, palettes["palette/empty"], f"identity {record.index}"
            )

    def switch(self, palette_id):
        self.importer.repainted.clear()
        self.importer.apply_palette_to_package_root(self.package_object, palette_id)

    def stencil(self, material):
        return next(
            (n.image for n in material.node_tree.nodes if n.bl_idname == "ShaderNodeTexImage" and n.label == "Base Map"),
            None,
        )

    def test_the_switch_loads_the_decal_of_the_new_palette_and_drops_it_again(self) -> None:
        active, inactive, _ = self.materials
        self.assertTrue(self.stencil(active).get(translated.PROP_IMAGE_NO_IMAGE))
        self.assertNotIn(PROP_TRANSLATED_VARIANT, inactive)  # NoDraw: no palette decal

        self.switch("palette/emblem")
        for material in (active, inactive):
            with self.subTest(material=material.name):
                self.assertEqual(self.stencil(material).path, str(self.root / STENCIL))
                self.assertEqual(material[PROP_PALETTE_ID], "palette/emblem")

        self.switch("palette/empty")
        self.assertTrue(self.stencil(active).get(translated.PROP_IMAGE_NO_IMAGE))
        self.assertIsNone(self.stencil(inactive))

    def test_only_a_material_that_reads_the_decal_is_built_again(self) -> None:
        nodes = list(self.materials[2].node_tree.nodes)
        self.switch("palette/emblem")
        self.assertEqual(self.importer.repainted, ["other"])
        self.assertEqual(list(self.materials[2].node_tree.nodes), nodes)

    def test_the_identity_follows_the_palette_and_keeps_the_screen_image(self) -> None:
        # With the old identity, a later refresh to the old palette would reuse the new image.
        active = self.materials[0]
        active[PROP_MATERIAL_IDENTITY] = "old|ui:Data/screen.png"
        self.switch("palette/emblem")
        emblem = active[PROP_MATERIAL_IDENTITY]
        self.assertTrue(emblem.endswith("|ui:Data/screen.png"))
        self.assertFalse(emblem.startswith("old"))
        self.switch("palette/empty")
        empty = active[PROP_MATERIAL_IDENTITY]
        self.assertNotEqual(empty, emblem)
        self.switch("palette/emblem")
        self.assertEqual(active[PROP_MATERIAL_IDENTITY], emblem)
        self.switch("palette/empty")
        self.assertEqual(active[PROP_MATERIAL_IDENTITY], empty)

    def test_the_identity_of_a_record_with_a_key_follows_the_palette_too(self) -> None:
        active = self.materials[0]
        record = {**json.loads(active[PROP_SUBMATERIAL_JSON]), "record_key": "00112233445566778899aabbccddeeff"}
        active[PROP_SUBMATERIAL_JSON] = json.dumps(record)
        self.test_the_identity_follows_the_palette_and_keeps_the_screen_image()
        self.assertTrue(active[PROP_MATERIAL_IDENTITY].startswith(f"runtime_material_v15|{SIDECAR}|0|{record['record_key']}|"))


if __name__ == "__main__":
    unittest.main()
