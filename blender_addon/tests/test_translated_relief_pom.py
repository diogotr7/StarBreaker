"""Translated relief-only MeshDecal POM: the host tint (WOR-854, add-on rule).

The add-on multiplies the albedo of a translated relief-only POM decal by the colour of
its host (``BuildersMixin._tint_translated_relief_pom``). Stub suite (no Blender): the
translated material is built by the real translated builder, the host variants by the
real ``BuildersMixin`` methods.
"""

from __future__ import annotations

import json
import types
import unittest

import shader_graph_samples as samples
import test_translated as base

fake_nodes = base.fake_nodes

# The stub node API has no Mix (legacy) node: Blender's ``ShaderNodeMixRGB`` sockets.
fake_nodes._SPECS.setdefault(
    "ShaderNodeMixRGB",
    ([("Fac", fake_nodes.F), ("Color1", fake_nodes.C), ("Color2", fake_nodes.C)], [("Color", fake_nodes.C)]),
)

from starbreaker_addon.runtime.constants import (  # noqa: E402
    MATERIAL_BUILT_HAND_PORT,
    MATERIAL_BUILT_MISSING_DATA,
    MATERIAL_BUILT_TRANSLATED,
    PROP_HAS_POM,
    PROP_MATERIAL_SOURCE,
    PROP_SHADER_FAMILY,
    PROP_SUBMATERIAL_JSON,
)
from starbreaker_addon.runtime.importer.builders import BuildersMixin  # noqa: E402

TINT = "SB_ReliefPOMHostTint"
CONTROL_JSON = json.dumps(
    {
        "shader_family": "MeshDecal",
        "decoded_feature_flags": {
            "tokens": ["DIFFUSE_MAP", "PARALLAX_OCCLUSION_MAPPING"],
            "has_decal": False,
            "has_stencil_map": False,
            "has_parallax_occlusion_mapping": True,
        },
        "texture_slots": [{"slot": "TexSlot1", "role": "base_color"}, {"slot": "TexSlot4", "role": "height"}],
    }
)
CONTROL_WITH_SOURCE_JSON = json.dumps(
    dict(
        json.loads(CONTROL_JSON),
        texture_slots=[
            {"slot": "TexSlot1", "role": "base_color", "export_path": "Data/synthetic/decal_source.png"},
            {"slot": "TexSlot4", "role": "height"},
        ],
    )
)
VISIBLE_JSON = json.dumps(
    {
        "shader_family": "MeshDecal",
        "decoded_feature_flags": {"tokens": ["DECAL", "PARALLAX_OCCLUSION_MAPPING"], "has_decal": True},
        "texture_slots": [{"slot": "TexSlot1", "role": "decal_sheet"}],
    }
)


def uv_albedo_graph() -> dict:
    """A graph whose albedo is a node (so the surface group has a linked ``Albedo``)."""
    ops = [{"id": "n1", "op": "scale", "args": [{"input": "UV"}, 0.5]}]
    return samples.document("relief", [samples.UV], ops, {"albedo": {"op": "n1"}})


class Importer(base.Importer, BuildersMixin):
    """The translated importer with the real host-variant methods of the builders."""

    def _palette_group_node(self, nodes, links, palette, *, x: int, y: int):
        node = nodes.new("ShaderNodeGroup")
        tree = fake_nodes.Tree("StarBreaker Palette test")
        for name in ("Primary", "Secondary", "Tertiary", "Glass Color"):
            tree.interface.new_socket(name, "OUTPUT", "NodeSocketColor")
        node.node_tree = tree
        node.name = "Palette"
        return node

    def _report_missing_palette_finish(self, material, palette) -> None:
        pass


class ReliefPomTintTests(base.TranslatedCase):
    def setUp(self) -> None:
        super().setUp()
        self.palette = types.SimpleNamespace(
            id="palette/test",
            raw={},
            primary=(0.8, 0.2, 0.1),
            secondary=(0.1, 0.6, 0.3),
            tertiary=(0.2, 0.3, 0.9),
            glass=(0.5, 0.6, 0.7),
            **base.DECALS,
        )
        self.materials = {}
        bpy = base.bpy
        self.addCleanup(lambda: setattr(bpy.data, "materials", self._before))
        self._before = getattr(bpy.data, "materials", None)
        bpy.data.materials = types.SimpleNamespace(
            get=self.materials.get,
            remove=lambda material, do_unlink=True: self.materials.pop(material.name, None),
        )

    def relief_material(self, family: str = "MeshDecal", payload: str = CONTROL_JSON, translated: bool = True):
        importer = Importer(self.root)
        if translated:
            material, built = self.build(importer, self.record(uv_albedo_graph()), "pom", palette=self.palette)
            self.assertTrue(built)
            material[PROP_MATERIAL_SOURCE] = MATERIAL_BUILT_TRANSLATED  # the material builder sets it
        else:
            material, _ = self.build(importer, self.record(uv_albedo_graph()), "pom", palette=self.palette)
            material[PROP_MATERIAL_SOURCE] = MATERIAL_BUILT_HAND_PORT
        for node in material.node_tree.nodes:  # Blender's location is a vector with x and y
            node.location = fake_nodes._Location(tuple(node.location))
        material[PROP_SHADER_FAMILY] = family
        material[PROP_HAS_POM] = True
        material[PROP_SUBMATERIAL_JSON] = payload
        material.copy = lambda: self.copy_of(material)
        self.materials[material.name] = material
        return importer, material

    def copy_of(self, material):
        """A copy of the material: the same node tree (shared, which the tests do not mind)."""
        clone = fake_nodes.Material(material.name + ".001")
        clone.update(material)
        clone.node_tree = material.node_tree
        clone.copy = lambda: self.copy_of(clone)
        return clone

    @staticmethod
    def surface(material):
        return next(
            n for n in material.node_tree.nodes if n.bl_idname == "ShaderNodeGroup" and n.node_tree.name.startswith("SB To Principled")
        )

    @staticmethod
    def tints(material):
        return [n for n in material.node_tree.nodes if n.name == TINT]

    def test_the_channel_variant_tints_the_albedo_with_the_palette_channel(self) -> None:
        importer, material = self.relief_material()
        old_source = self.surface(material).inputs["Albedo"].links[0].from_socket
        variant = importer._ensure_mesh_decal_host_variant(material, "secondary", self.palette)
        self.assertEqual(variant["starbreaker_mesh_decal_variant_mode"], "translated_relief_pom_host_tint_v1")
        (tint,) = self.tints(variant)
        self.assertEqual(tint.bl_idname, "ShaderNodeMixRGB")
        self.assertEqual(tint.blend_type, "MULTIPLY")
        self.assertEqual(tint.inputs[0].default_value, 1.0)
        albedo = self.surface(variant).inputs["Albedo"]
        self.assertEqual([l.from_socket for l in albedo.links], [tint.outputs[0]])
        self.assertIs(tint.inputs[1].links[0].from_socket, old_source)
        host = tint.inputs[2].links[0].from_socket
        self.assertEqual((host.node.node_tree.name, host.name), ("StarBreaker Palette test", "Secondary"))

    def test_a_reused_channel_clone_is_reported_for_the_new_import(self) -> None:
        importer, material = self.relief_material()
        variant = importer._ensure_mesh_decal_host_variant(material, "secondary", self.palette)
        self.materials[variant.name] = variant
        reported = []
        importer._report_missing_palette_finish = lambda clone, palette: reported.append(clone)
        self.assertIs(importer._ensure_mesh_decal_host_variant(material, "secondary", self.palette), variant)
        self.assertEqual(reported, [variant])

    def test_the_material_host_variant_tints_and_reuses_a_translated_decal(self) -> None:
        importer, material = self.relief_material()
        host = self.copy_of(material)
        host.name = "synthetic host"
        host["starbreaker_material_identity"] = "synthetic host identity"
        first = importer._ensure_mesh_decal_host_material_variant(material, host)
        self.materials[first.name] = first
        self.assertEqual(len(self.tints(first)), 1)
        self.assertTrue(self.tints(first)[0].inputs[2].links)
        second = importer._ensure_mesh_decal_host_material_variant(material, host)
        self.assertIs(second, first)

    def test_host_variant_identity_survives_a_base_display_name_change(self) -> None:
        # Refresh can add or remove Blender's numeric name suffix while the
        # managed base identity stays the same. Names must not enter its clones' identities.
        for route in ("channel", "host", "mesh_rgb", "illum_rgb", "illum_composite"):
            with self.subTest(route=route):
                importer, material = self.relief_material()
                material["starbreaker_material_identity"] = "synthetic stable decal identity"
                host = self.copy_of(material)
                host["starbreaker_material_identity"] = "synthetic stable host identity"

                def variant():
                    if route == "channel":
                        return importer._ensure_mesh_decal_host_variant(material, "secondary", self.palette)
                    if route == "host":
                        return importer._ensure_mesh_decal_host_material_variant(material, host)
                    if route == "mesh_rgb":
                        return importer._ensure_mesh_decal_host_rgb_variant(material, (0.25, 0.5, 0.75))
                    if route == "illum_rgb":
                        return importer._ensure_illum_pom_host_rgb_variant(material, (0.25, 0.5, 0.75))
                    return importer._ensure_illum_decal_host_rgb_variant(material, (0.25, 0.5, 0.75))

                first = variant()["starbreaker_material_identity"]
                material.name += ".001"
                self.assertEqual(variant()["starbreaker_material_identity"], first)

    def test_reused_channel_clone_updates_an_older_display_name_identity(self) -> None:
        importer, material = self.relief_material()
        material["starbreaker_material_identity"] = "synthetic stable decal identity"
        variant = importer._ensure_mesh_decal_host_variant(material, "secondary", self.palette)
        expected = variant["starbreaker_material_identity"]
        variant["starbreaker_material_identity"] = "synthetic older identity"
        self.materials[variant.name] = variant
        reused = importer._ensure_mesh_decal_host_variant(material, "secondary", self.palette)
        self.assertIs(reused, variant)
        self.assertEqual(reused["starbreaker_material_identity"], expected)

    def test_a_black_palette_channel_gives_a_white_tint(self) -> None:
        self.palette.secondary = (0.0, 0.0, 0.0)
        importer, material = self.relief_material()
        variant = importer._ensure_mesh_decal_host_variant(material, "secondary", self.palette)
        (tint,) = self.tints(variant)
        self.assertEqual(tuple(tint.inputs[2].default_value), (1.0, 1.0, 1.0, 1.0))
        self.assertFalse(tint.inputs[2].links)

    def test_the_hand_port_variant_keeps_its_own_mode_and_gets_no_tint_node(self) -> None:
        importer, material = self.relief_material(translated=False)
        variant = importer._ensure_mesh_decal_host_variant(material, "secondary", self.palette)
        self.assertEqual(variant["starbreaker_mesh_decal_variant_mode"], "control_only_pom_host_tinted_v8")
        self.assertEqual(self.tints(variant), [])

    def test_a_second_tint_reuses_the_node_and_changes_only_the_host_colour(self) -> None:
        _, material = self.relief_material()
        self.assertTrue(BuildersMixin._tint_translated_relief_pom(material, (0.1, 0.2, 0.3)))
        (first,) = self.tints(material)
        old_source = first.inputs[1].links[0].from_socket
        self.assertTrue(BuildersMixin._tint_translated_relief_pom(material, (0.4, 0.5, 0.6)))
        (second,) = self.tints(material)
        self.assertIs(first, second)
        self.assertEqual(len([n for n in material.node_tree.nodes if n.bl_idname == "ShaderNodeMixRGB"]), 1)
        self.assertIs(second.inputs[1].links[0].from_socket, old_source)
        self.assertEqual(tuple(second.inputs[2].default_value), (0.4, 0.5, 0.6, 1.0))
        self.assertEqual([l.from_socket for l in self.surface(material).inputs["Albedo"].links], [second.outputs[0]])

    def test_a_second_tint_with_a_socket_replaces_the_colour_link(self) -> None:
        importer, material = self.relief_material()
        BuildersMixin._tint_translated_relief_pom(material, (0.1, 0.2, 0.3))
        group = importer._palette_group_node(material.node_tree.nodes, material.node_tree.links, self.palette, x=0, y=0)
        BuildersMixin._tint_translated_relief_pom(material, group.outputs["Tertiary"])
        (tint,) = self.tints(material)
        self.assertEqual(tint.inputs[2].links[0].from_socket.name, "Tertiary")
        BuildersMixin._tint_translated_relief_pom(material, (0.7, 0.7, 0.7))
        self.assertFalse(tint.inputs[2].links)

    def test_a_hand_port_material_is_not_tinted(self) -> None:
        _, material = self.relief_material(translated=False)
        count = len(material.node_tree.nodes)
        self.assertFalse(BuildersMixin._tint_translated_relief_pom(material, (0.1, 0.2, 0.3)))
        self.assertEqual(self.tints(material), [])
        self.assertEqual(len(material.node_tree.nodes), count)

    def test_the_rgb_variant_of_a_relief_only_pom_tints_with_the_fixed_colour(self) -> None:
        importer, material = self.relief_material()
        old_source = self.surface(material).inputs["Albedo"].links[0].from_socket
        variant = importer._ensure_mesh_decal_host_rgb_variant(material, (0.25, 0.5, 0.75))
        (tint,) = self.tints(variant)
        self.assertEqual(tuple(tint.inputs[2].default_value), (0.25, 0.5, 0.75, 1.0))
        self.assertFalse(tint.inputs[2].links)
        self.assertIs(tint.inputs[1].links[0].from_socket, old_source)
        self.assertEqual([l.from_socket for l in self.surface(variant).inputs["Albedo"].links], [tint.outputs[0]])

    def test_a_missing_data_decal_keeps_its_material_on_every_object(self) -> None:
        # WOR-1320: an export with no graph for a relief-only POM decal gives it
        # SB_MissingData. The host pass treated it as a hand port, found the hand-port
        # inputs unlinked on its own clone and removed that clone (still in use) for each
        # next object: a freed material in the slot cache (ReferenceError in a refresh).
        importer, material = self.relief_material()
        material[PROP_MATERIAL_SOURCE] = MATERIAL_BUILT_MISSING_DATA
        material[PROP_SUBMATERIAL_JSON] = CONTROL_WITH_SOURCE_JSON
        removed = []
        base.bpy.data.materials.remove = lambda m, do_unlink=True: removed.append(m)
        objects = [types.SimpleNamespace(material_slots=[types.SimpleNamespace(material=material)]) for _ in range(2)]
        for obj in objects:
            importer._rebind_mesh_decal_for_host(obj, self.palette, host_channel="secondary")
        self.assertEqual(removed, [])
        self.assertEqual([obj.material_slots[0].material for obj in objects], [material, material])

    def test_a_shared_host_clone_is_not_freed_by_the_next_object(self) -> None:
        # WOR-1323: a hand-port decal whose host clone keeps a required input unlinked
        # (here TexSlot1_DecalSource, which a rebuild cannot link either) failed the reuse
        # check on every call, so each next object removed the clone the objects before it
        # still used: a freed material in the slot-layout cache (ReferenceError).
        importer, material = self.relief_material(translated=False)
        material[PROP_SUBMATERIAL_JSON] = CONTROL_WITH_SOURCE_JSON
        made, removed = [material], []
        base.bpy.data.materials = types.SimpleNamespace(  # Blender's registry: by current name
            get=lambda name: next((m for m in made if m.name == name and m not in removed), None),
            remove=lambda m, do_unlink=True: removed.append(m),
        )
        copy_of = self.copy_of
        self.copy_of = lambda m: made.append(copy_of(m)) or made[-1]
        objects = [types.SimpleNamespace(material_slots=[types.SimpleNamespace(material=material)]) for _ in range(2)]
        for obj in objects:
            importer._rebind_mesh_decal_for_host(obj, self.palette, host_channel="secondary")
        first, second = (obj.material_slots[0].material for obj in objects)
        self.assertIsNot(first, material)
        self.assertNotIn(first, removed)
        self.assertIs(second, first)

    def test_a_translated_decal_that_is_not_relief_only_gets_no_tint(self) -> None:
        importer, material = self.relief_material(payload=VISIBLE_JSON)
        self.assertFalse(importer._mesh_decal_pom_is_control_only(material))
        variant = importer._ensure_mesh_decal_host_variant(material, "secondary", self.palette)
        self.assertEqual(self.tints(variant), [])
        self.assertNotEqual(variant.get("starbreaker_mesh_decal_variant_mode"), "translated_relief_pom_host_tint_v1")
        rgb = importer._ensure_mesh_decal_host_rgb_variant(material, (0.25, 0.5, 0.75))
        self.assertEqual(self.tints(rgb), [])

    def test_a_missing_data_relief_pom_keeps_its_material_and_removes_none(self) -> None:
        # WOR-1342: the SB_MissingData tree has no host inputs, so a clone of it could
        # never pass the variant check. Each object removed the clone (unlinking it from
        # the objects already refreshed, and freeing it in the slot-layout cache) and made it again.
        removed = []
        remove = base.bpy.data.materials.remove
        base.bpy.data.materials.remove = lambda material, do_unlink=True: removed.append(material) or remove(material)
        for route in ("channel", "host", "mesh_rgb"):
            with self.subTest(route=route):
                importer, material = self.relief_material()
                material[PROP_MATERIAL_SOURCE] = MATERIAL_BUILT_MISSING_DATA
                host = self.copy_of(material)
                host["starbreaker_material_identity"] = "synthetic host identity"

                def variant():
                    if route == "channel":
                        result = importer._ensure_mesh_decal_host_variant(material, "secondary", self.palette)
                    elif route == "mesh_rgb":
                        result = importer._ensure_mesh_decal_host_rgb_variant(material, (0.25, 0.5, 0.75))
                    else:
                        result = importer._ensure_mesh_decal_host_material_variant(material, host)
                    self.materials[result.name] = result
                    return result

                self.assertIs(variant(), material)
                self.assertIs(variant(), material)
                self.assertEqual(removed, [])


if __name__ == "__main__":
    unittest.main()
