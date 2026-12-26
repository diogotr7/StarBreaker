"""Translated relief-only MeshDecal POM: a multiply over the surface below (WOR-1378).

In the game a relief-only POM decal shows the host's colour times its own diffuse, with the
host's texture, gloss and reflection. The translated decal is a camera-ray Transparent BSDF
tinted by its diffuse (``relief_pom_multiply_overlay``), so the host face under it renders
through it, and no host input is copied into the decal (no per-host clone). Stub suite (no
Blender): the translated material is built by the real translated builder, the host routes
by the real ``BuildersMixin`` methods. The Cycles result: ``test_relief_pom_overlay_blender.py``.
"""

from __future__ import annotations

import json
import sys
import types
import unittest
from unittest import mock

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
from starbreaker_addon.manifest import SubmaterialRecord  # noqa: E402
from starbreaker_addon.runtime.importer import builders, relief_pom_host_material  # noqa: E402
from starbreaker_addon.runtime.importer.builders import BuildersMixin  # noqa: E402
from starbreaker_addon.runtime.importer.decals import _is_painted_decal  # noqa: E402
from starbreaker_addon.runtime.importer.materials import MaterialsMixin  # noqa: E402
from starbreaker_addon.runtime.importer.relief_pom_host_foreign import _relief_decal  # noqa: E402
from starbreaker_addon.runtime.importer.to_principled import ensure_to_principled_group  # noqa: E402
from starbreaker_addon.runtime.importer.relief_pom_overlay import (  # noqa: E402
    RELIEF_POM_MULTIPLY_MODE,
    relief_pom_multiply_overlay,
)

TINT = "SB_ReliefPOMHostTint"  # the node of the retired host-tint rule (WOR-854)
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
# An Illum ``%DECAL %PARALLAX_OCCLUSION_MAPPING`` decal with the relief bit in ``MtlFlags``: its
# TexSlot1 is a light-grey relief sheet that the engine multiplies over the surface below
# (``IllumDecalPS`` with ``_RT_MULTIPLYBLEND``: ``lerp(1, albedo, opacity)``). TexSlot8 is
# its height map (WOR-2435: the POM decal patches of the Vulture's hull paint).
ILLUM_RELIEF_JSON = json.dumps(
    {
        "shader_family": "Illum",
        "decoded_feature_flags": {
            "tokens": ["NORMAL_MAP", "SPECULAR_MAP", "USE_DAMAGE_MAP", "VERTCOLORS", "DECAL", "PARALLAX_OCCLUSION_MAPPING"],
            "has_decal": True,
            "has_stencil_map": False,
            "has_parallax_occlusion_mapping": True,
        },
        "texture_slots": [
            {"slot": "TexSlot1", "role": "base_color"},
            {"slot": "TexSlot2", "role": "normal_gloss"},
            {"slot": "TexSlot4", "role": "specular_support"},
            {"slot": "TexSlot8", "role": "height"},
        ],
        "authored_attributes": [{"name": "MtlFlags", "value": "587235488"}, {"name": "Diffuse", "value": "1,1,1"}],
    }
)


def illum_opacity_map_json(mtl_flags: int) -> str:
    """The same decal with a ``DECAL_OPACITY_MAP`` and these ``MtlFlags``."""
    record = json.loads(ILLUM_RELIEF_JSON)
    record["decoded_feature_flags"]["tokens"].append("DECAL_OPACITY_MAP")
    record["authored_attributes"][0]["value"] = str(mtl_flags)
    return json.dumps(record)


def illum_no_parallax_json(*tokens: str, emissive: str = "0,0,0") -> str:
    """An Illum relief decal with no parallax, with these tokens and this ``Emissive``."""
    record = json.loads(ILLUM_RELIEF_JSON)
    record["decoded_feature_flags"].update(tokens=[*tokens, "DECAL"], has_parallax_occlusion_mapping=False)
    record["texture_slots"] = [{"slot": "TexSlot1", "role": "base_color"}]
    record["authored_attributes"].append({"name": "Emissive", "value": emissive})
    return json.dumps(record)


def tint_mask_pom_json(mtl_flags: int, extra_slot: str | None = None) -> str:
    """The gun gimbals' ``component_master_01:Decal_POM`` with these ``MtlFlags`` (WOR-3325)."""
    slots = [
        {"slot": "TexSlot1", "role": "base_color"},
        {"slot": "TexSlot2", "role": "unknown"},
        {"slot": "TexSlot3", "role": "normal_gloss"},
        {"slot": "TexSlot4", "role": "height"},
        {"slot": "TexSlot6", "role": "unknown"},
    ]
    if extra_slot:
        slots.append({"slot": extra_slot, "role": "unknown"})
    return json.dumps(
        {
            "shader_family": "MeshDecal",
            "decoded_feature_flags": {
                "tokens": ["DIFFUSE_MAP", "VERTDATA", "PARALLAX_OCCLUSION_MAPPING"],
                "has_decal": False,
                "has_stencil_map": False,
                "has_parallax_occlusion_mapping": True,
            },
            "texture_slots": slots,
            "authored_attributes": [{"name": "MtlFlags", "value": str(mtl_flags)}],
        }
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


class ManagedImporter(Importer):
    """The importer with the real build of a managed material."""

    def _build_translated_material(self, material, *args) -> bool:
        built = super()._build_translated_material(material, *args)
        for node in material.node_tree.nodes:  # Blender's location is a vector with x and y
            node.location = fake_nodes._Location(tuple(node.location))
        return built

    def _sweep_unreachable_nodes(self, material) -> None:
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

    def test_a_relief_only_pom_multiplies_the_surface_below(self) -> None:
        _, material = self.relief_material()
        albedo = self.surface(material).inputs["Albedo"].links[0].from_socket
        self.assertTrue(relief_pom_multiply_overlay(material))
        self.assertEqual(material["starbreaker_mesh_decal_material_mode"], RELIEF_POM_MULTIPLY_MODE)
        nodes = material.node_tree.nodes
        outputs = [n for n in nodes if n.bl_idname == "ShaderNodeOutputMaterial"]
        output = next(n for n in outputs if n.is_active_output)
        # The decal's own surface stays on the inactive output, for host clones (WOR-1388).
        (kept,) = [n for n in outputs if not n.is_active_output]
        self.assertIs(kept.inputs[0].links[0].from_node, self.surface(material))
        camera_only = output.inputs[0].links[0].from_node
        self.assertEqual(camera_only.bl_idname, "ShaderNodeMixShader")
        factor = camera_only.inputs[0].links[0].from_socket
        self.assertEqual((factor.node.bl_idname, factor.name), ("ShaderNodeLightPath", "Is Camera Ray"))
        clear = camera_only.inputs[1].links[0].from_node
        self.assertEqual(clear.bl_idname, "ShaderNodeBsdfTransparent")
        self.assertFalse(clear.inputs[0].links)
        self.assertEqual(tuple(clear.inputs[0].default_value)[:3], (1.0, 1.0, 1.0))
        multiply = camera_only.inputs[2].links[0].from_node
        self.assertEqual(multiply.bl_idname, "ShaderNodeBsdfTransparent")
        tint = multiply.inputs[0].links[0].from_node
        self.assertEqual(tint.bl_idname, "ShaderNodeMix")
        self.assertEqual(tuple(tint.inputs[4].default_value), (1.0, 1.0, 1.0))  # outside the decal
        self.assertIs(tint.inputs[5].links[0].from_socket, albedo)  # the decal's own diffuse
        coverage = tint.inputs[0].links[0].from_node
        self.assertEqual(coverage.operation, "MULTIPLY")

    def test_the_overlay_reads_a_constant_alpha_and_discard(self) -> None:
        _, material = self.relief_material()
        surface = self.surface(material)
        surface.inputs["Alpha"].default_value = 0.25
        surface.inputs["Discard"].default_value = 0.0
        relief_pom_multiply_overlay(material)
        output = next(
            n for n in material.node_tree.nodes if n.bl_idname == "ShaderNodeOutputMaterial" and n.is_active_output
        )
        tint = output.inputs[0].links[0].from_node.inputs[2].links[0].from_node.inputs[0].links[0].from_node
        coverage = tint.inputs[0].links[0].from_node
        keep = coverage.inputs[1].links[0].from_node
        self.assertEqual(coverage.inputs[0].default_value, 0.25)
        self.assertEqual(keep.inputs[1].default_value, 0.0)

    def test_no_host_input_reaches_a_translated_relief_pom(self) -> None:
        # The host renders through the decal: no palette channel, fixed colour or copy of
        # the host's colour chain goes into the decal, and no per-host clone is made. A
        # black channel no longer turns into a white tint (WOR-1378: too-light decals).
        for black in (False, True):
            with self.subTest(black_channel=black):
                if black:
                    self.palette.secondary = (0.0, 0.0, 0.0)
                importer, material = self.relief_material()
                host = self.copy_of(material)
                host.name = "synthetic host"
                host["starbreaker_material_identity"] = "synthetic host identity"
                count = len(material.node_tree.nodes)
                routes = (
                    importer._ensure_mesh_decal_host_variant(material, "secondary", self.palette),
                    importer._ensure_mesh_decal_host_rgb_variant(material, (0.25, 0.5, 0.75)),
                    importer._ensure_mesh_decal_host_material_variant(material, host),
                )
                for variant in routes:
                    self.assertIs(variant, material)
                self.assertEqual(len(material.node_tree.nodes), count)
                self.assertEqual(self.tints(material), [])
                self.assertFalse(
                    any(
                        n.bl_idname == "ShaderNodeGroup" and n.node_tree.name.startswith("StarBreaker Palette")
                        for n in material.node_tree.nodes
                    )
                )
                self.assertEqual(set(self.materials), {material.name})

    def test_an_old_host_variant_of_the_exporter_is_copied_again(self) -> None:
        # Found by its name, with the nodes of an older writer (WOR-3217).
        for route in ("channel", "host", "mesh_rgb"):
            with self.subTest(route=route):
                self.materials.clear()
                importer, material = self.relief_material(translated=False)
                host = self.copy_of(material)
                host["starbreaker_material_identity"] = "synthetic host identity"

                def variant():
                    if route == "channel":
                        return importer._ensure_mesh_decal_host_variant(material, "secondary", self.palette)
                    if route == "host":
                        return importer._ensure_mesh_decal_host_material_variant(material, host)
                    return importer._ensure_mesh_decal_host_rgb_variant(material, (0.25, 0.5, 0.75))

                old = variant()
                name = old.name
                self.materials[name] = old
                old["starbreaker_material_writer"] = "exporter:0"
                remapped = []
                old.user_remap = remapped.append
                importer._issued_decal_host_variants = set()  # another load
                new = variant()
                self.assertIsNot(new, old)
                self.assertEqual(new.name, name)
                self.assertEqual([id(item) for item in remapped], [id(new)])
                self.assertNotIn("starbreaker_material_writer", new)

    def test_a_new_host_variant_does_not_take_the_mark_of_the_exporter(self) -> None:
        # The add-on made the copy: with the mark, a later load would keep it as finished (WOR-3709).
        for route in ("channel", "host", "mesh_rgb"):
            with self.subTest(route=route):
                self.materials.clear()
                importer, material = self.relief_material(translated=False)
                host = self.copy_of(material)
                host["starbreaker_material_identity"] = "synthetic host identity"
                for source in (material, host):
                    source["starbreaker_material_writer"] = "exporter:1"
                if route == "channel":
                    variant = importer._ensure_mesh_decal_host_variant(material, "secondary", self.palette)
                elif route == "host":
                    variant = importer._ensure_mesh_decal_host_material_variant(material, host)
                else:
                    variant = importer._ensure_mesh_decal_host_rgb_variant(material, (0.25, 0.5, 0.75))
                self.assertNotIn("starbreaker_material_writer", variant)
                self.assertEqual(material["starbreaker_material_writer"], "exporter:1")
                self.assertEqual(host["starbreaker_material_writer"], "exporter:1")

    def test_a_reused_channel_clone_is_reported_for_the_new_import(self) -> None:
        importer, material = self.relief_material(translated=False)
        variant = importer._ensure_mesh_decal_host_variant(material, "secondary", self.palette)
        self.materials[variant.name] = variant
        reported = []
        importer._report_missing_palette_finish = lambda clone, palette: reported.append(clone)
        self.assertIs(importer._ensure_mesh_decal_host_variant(material, "secondary", self.palette), variant)
        self.assertEqual(reported, [variant])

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
        importer, material = self.relief_material(translated=False)
        material["starbreaker_material_identity"] = "synthetic stable decal identity"
        variant = importer._ensure_mesh_decal_host_variant(material, "secondary", self.palette)
        expected = variant["starbreaker_material_identity"]
        variant["starbreaker_material_identity"] = "synthetic older identity"
        self.materials[variant.name] = variant
        reused = importer._ensure_mesh_decal_host_variant(material, "secondary", self.palette)
        self.assertIs(reused, variant)
        self.assertEqual(reused["starbreaker_material_identity"], expected)

    def test_the_hand_port_variant_keeps_its_own_mode_and_gets_no_tint_node(self) -> None:
        importer, material = self.relief_material(translated=False)
        variant = importer._ensure_mesh_decal_host_variant(material, "secondary", self.palette)
        self.assertEqual(variant["starbreaker_mesh_decal_variant_mode"], "control_only_pom_host_tinted_v8")
        self.assertEqual(self.tints(variant), [])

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
        first, second = (importer._ensure_mesh_decal_host_variant(material, "secondary", self.palette) for _ in range(2))
        self.assertIsNot(first, material)
        self.assertNotIn(first, removed)
        self.assertIs(second, first)

    def test_a_translated_decal_that_is_not_relief_only_gets_no_tint(self) -> None:
        importer, material = self.relief_material(payload=VISIBLE_JSON)
        self.assertFalse(importer._mesh_decal_pom_is_control_only(material))
        variant = importer._ensure_mesh_decal_host_variant(material, "secondary", self.palette)
        self.assertEqual(self.tints(variant), [])
        rgb = importer._ensure_mesh_decal_host_rgb_variant(material, (0.25, 0.5, 0.75))
        self.assertEqual(self.tints(rgb), [])

    def test_a_decal_with_its_own_surface_keeps_its_material_on_any_host(self) -> None:
        # WOR-3904: its material has no input for the colour of its host. A clone per host
        # colour (``__host_primary``, ``__host_rgb_<key>``) was the same material again.
        for source in (MATERIAL_BUILT_TRANSLATED, MATERIAL_BUILT_HAND_PORT):  # the second: a NoDraw
            for colour in ({"host_channel": "primary"}, {"fallback_rgb": (0.25, 0.5, 0.75)}):
                with self.subTest(source=source, colour=colour):
                    importer, material = self.relief_material(payload=VISIBLE_JSON)
                    material[PROP_MATERIAL_SOURCE] = source
                    slots, count, (host, _) = self.rebind_split(material, importer, **colour)
                    self.assertEqual(count, 0)
                    self.assertEqual([id(slot) for slot in slots], [id(host), id(material), id(material)])
                    self.assertEqual(set(self.materials), {material.name})

    def test_a_tint_mask_relief_pom_decal_multiplies_the_host(self) -> None:
        # WOR-3325: the gimbal bands between gun and mount drew as solid white. The relief bit
        # says the sheet darkens the surface below, with or without a tint mask in TexSlot6.
        importer, material = self.relief_material(payload=tint_mask_pom_json(0x20000000))
        self.assertTrue(importer._relief_pom_multiplies_host(material))

    def test_a_tint_mask_pom_decal_without_the_relief_flag_keeps_its_own_surface(self) -> None:
        # Without the bit the tint mask still means a visible decal; the bit covers TexSlot6 only.
        for name, payload in (
            ("no relief bit", tint_mask_pom_json(0x80)),
            ("breakup map", tint_mask_pom_json(0x20000000, "TexSlot5")),
        ):
            with self.subTest(name):
                importer, material = self.relief_material(payload=payload)
                self.assertFalse(importer._relief_pom_multiplies_host(material))

    def test_the_reuse_check_knows_a_tint_mask_relief_pom_decal(self) -> None:
        # WOR-3366: the reuse check of a sidecar record and of a built material had its own copy
        # of the relief rule, so it asked for no texture of the gimbals' decal.
        payload = json.loads(tint_mask_pom_json(0x20000000))
        for texture in payload["texture_slots"]:
            texture["export_path"] = "Data/synthetic/%s.png" % texture["slot"]
        wanted = {"TexSlot1_DecalSource", "TexSlot3_NormalGloss", "TexSlot4_Height"}
        record = SubmaterialRecord.from_value(payload)
        self.assertEqual(MaterialsMixin._mesh_decal_pom_required_texture_inputs(record), wanted)
        _importer, material = self.relief_material(payload=json.dumps(payload))
        self.assertEqual(BuildersMixin._mesh_decal_pom_required_material_texture_inputs(material), wanted)

    def test_an_illum_relief_pom_decal_multiplies_the_host(self) -> None:
        # WOR-2435: the Vulture's Illum POM decals drew their own grey, non-metallic surface
        # over the metallic paint. In the game they multiply over the paint and keep its
        # reflectance, like a relief-only MeshDecal POM.
        importer, material = self.relief_material(family="Illum", payload=ILLUM_RELIEF_JSON)
        self.assertTrue(importer._relief_pom_multiplies_host(material))

    def test_an_illum_relief_pom_decal_with_an_opacity_map_multiplies_the_host(self) -> None:
        # WOR-3126: the bolts, seams and vents of the Constellations drew as white rectangles.
        importer, material = self.relief_material(family="Illum", payload=illum_opacity_map_json(0x200000A0))
        self.assertTrue(importer._relief_pom_multiplies_host(material))

    def test_an_illum_pom_decal_without_the_relief_flag_keeps_its_own_surface(self) -> None:
        # WOR-3166: a multiply took the orange off the Herald's switches (``Buttons``) and the
        # white thread off the Mustang's seats (``Seat_Stitching``). Only ``MtlFlags`` tells them
        # from a relief decal.
        for name, flags in (("Buttons", 0x30000A0), ("Seat_Stitching", 0x80)):
            with self.subTest(name):
                importer, material = self.relief_material(family="Illum", payload=illum_opacity_map_json(flags))
                self.assertFalse(importer._relief_pom_multiplies_host(material))

    def test_an_illum_relief_decal_without_parallax_multiplies_the_host(self) -> None:
        # WOR-3320: the bolts, hatches and strips of the Javelin's manned turrets (``ext_pom_b``)
        # drew as solid white.
        payload = illum_no_parallax_json("NORMAL_MAP", "SPECULAR_MAP", "USE_DAMAGE_MAP", "VERTCOLORS")
        importer, material = self.relief_material(family="Illum", payload=payload)
        material[PROP_HAS_POM] = False
        self.assertTrue(importer._relief_pom_multiplies_host(material))

    def test_cycles_draws_the_overlay_of_an_illum_relief_decal_without_parallax(self) -> None:
        # WOR-3353: Cycles takes an output with target CYCLES before the active one, so the output
        # of a painted decal card hid the overlay (``Poms_EXT`` of the M50).
        payload = json.loads(illum_no_parallax_json("DECAL_OPACITY_MAP"))
        for mtl_flags, relief in (("587235488", True), ("0", False)):
            with self.subTest(mtl_flags=mtl_flags), mock.patch.object(
                base.bpy.types, "ShaderNodeRaycast", object, create=True
            ):
                payload["authored_attributes"][0]["value"] = mtl_flags
                record = self.record(uv_albedo_graph())
                record.shader_family = "Illum"
                record.raw.update(payload)
                record.decoded_feature_flags = types.SimpleNamespace(**payload["decoded_feature_flags"])
                importer = Importer(self.root)
                material, built = self.build(importer, record, "decal", palette=self.palette)
                self.assertTrue(built)
                for node in material.node_tree.nodes:  # Blender's location is a vector with x and y
                    node.location = fake_nodes._Location(tuple(node.location))
                material[PROP_MATERIAL_SOURCE] = MATERIAL_BUILT_TRANSLATED
                material[PROP_SHADER_FAMILY] = "Illum"
                material[PROP_SUBMATERIAL_JSON] = json.dumps(payload)
                self.assertEqual(importer._relief_pom_multiplies_host(material), relief)
                if relief:
                    self.assertTrue(relief_pom_multiply_overlay(material))
                outputs = [n for n in material.node_tree.nodes if n.bl_idname == "ShaderNodeOutputMaterial"]
                cycles = [n for n in outputs if getattr(n, "target", "ALL") == "CYCLES"]
                active = [n for n in outputs if getattr(n, "is_active_output", False)]
                drawn = (cycles or active)[0].inputs[0].links[0].from_node
                if relief:
                    self.assertEqual(drawn.bl_idname, "ShaderNodeMixShader")  # the camera-ray multiply
                else:
                    self.assertEqual(drawn.node_tree.name, "StarBreaker Runtime Decal Card Edge")

    def test_cycles_draws_the_overlay_of_a_relief_mesh_decal_only_over_a_surface(self) -> None:
        # WOR-3420: the Cycles output is the same camera-ray multiply, with the edge cut inside it.
        importer, material = self.relief_material()
        record = self.record(uv_albedo_graph())
        record.shader_family = "MeshDecal"
        record.raw.update(json.loads(CONTROL_JSON))
        self.assertFalse(_is_painted_decal(record))  # its own surface must not take the Cycles output
        self.assertTrue(relief_pom_multiply_overlay(material))
        outputs = lambda: [n for n in material.node_tree.nodes if n.bl_idname == "ShaderNodeOutputMaterial"]
        importer._cut_relief_decal_at_hull_edge(material)
        self.assertEqual(len(outputs()), 2)  # a Blender with no Raycast node: no cut
        with mock.patch.object(base.bpy.types, "ShaderNodeRaycast", object, create=True):
            importer._cut_relief_decal_at_hull_edge(material)
        active = next(n for n in outputs() if n.is_active_output)
        cycles = next(n for n in outputs() if getattr(n, "target", "ALL") == "CYCLES")
        whole, cut = (n.inputs[0].links[0].from_node for n in (active, cycles))
        self.assertFalse(cycles.is_active_output)
        for index in (0, 1):  # the same camera-ray test, the same clear side
            self.assertIs(cut.inputs[index].links[0].from_socket, whole.inputs[index].links[0].from_socket)
        edge = cut.inputs[2].links[0].from_node
        self.assertEqual(edge.node_tree.name, "StarBreaker Runtime Decal Card Edge")
        self.assertIs(edge.inputs["Shader"].links[0].from_socket, whole.inputs[2].links[0].from_socket)

    def test_the_build_cuts_the_overlay_of_each_relief_decal_at_the_edge_of_the_hull(self) -> None:
        # WOR-3745: the marks of the Pulse are Illum with no host. They floated beside the hull.
        sidecar = types.SimpleNamespace(normalized_export_relative_path="hull.materials.json", source_material_path=None)
        for family, payload in (("MeshDecal", CONTROL_JSON), ("Illum", ILLUM_RELIEF_JSON)):
            with self.subTest(family), mock.patch.object(base.bpy.types, "ShaderNodeRaycast", object, create=True):
                graph = self.record(uv_albedo_graph()).raw
                record = SubmaterialRecord.from_value(
                    {**json.loads(payload), **graph, "submaterial_name": "pom", "activation_state": "active"}
                )
                material = fake_nodes.Material("pom")
                # The build looks through all materials for stale ones of the exporter.
                with mock.patch.object(base.bpy.data, "materials", [material]):
                    ManagedImporter(self.root)._build_managed_material(
                        material, "", sidecar, record, self.palette, "synthetic identity"
                    )
                cycles = [
                    n for n in material.node_tree.nodes
                    if n.bl_idname == "ShaderNodeOutputMaterial" and getattr(n, "target", "ALL") == "CYCLES"
                ]
                self.assertEqual(len(cycles), 1)
                cut = cycles[0].inputs[0].links[0].from_node  # the camera-ray multiply
                edge = cut.inputs[2].links[0].from_node
                self.assertEqual(edge.node_tree.name, "StarBreaker Runtime Decal Card Edge")

    def test_an_emissive_illum_decal_without_parallax_keeps_its_own_surface(self) -> None:
        # WOR-3320: ``GlowLink_INT`` of the Cutlasses is a glow on a dark sheet; a multiply hides it.
        importer, material = self.relief_material(
            family="Illum", payload=illum_no_parallax_json(emissive="1,1,1")
        )
        material[PROP_HAS_POM] = False
        self.assertFalse(importer._relief_pom_multiplies_host(material))

    def test_an_emissive_illum_relief_pom_decal_still_multiplies_the_host(self) -> None:
        # WOR-3320: ``decal_pom_opaque`` of the Carrack's hull has parallax and ``Emissive`` 1,1,1.
        record = json.loads(ILLUM_RELIEF_JSON)
        record["authored_attributes"].append({"name": "Emissive", "value": "1,1,1"})
        importer, material = self.relief_material(family="Illum", payload=json.dumps(record))
        self.assertTrue(importer._relief_pom_multiplies_host(material))

    def test_a_hand_port_illum_relief_pom_decal_is_not_a_multiply(self) -> None:
        importer, material = self.relief_material(family="Illum", payload=ILLUM_RELIEF_JSON, translated=False)
        self.assertFalse(importer._relief_pom_multiplies_host(material))

    def rebind_split(self, material, importer, **colour):
        """Rebind an object whose slots 1 and 2 are the decal: 1 with no host, 2 over slot 0."""
        host = types.SimpleNamespace(name="ship:paint", get=lambda key, default=None: default)
        clone = types.SimpleNamespace(name="clone", get=lambda key, default=None: default)
        slots = [types.SimpleNamespace(material=m, link="DATA") for m in (host, material, material)]
        polygons = [types.SimpleNamespace(material_index=i) for i in range(3)]
        props = {"starbreaker_decal_host_slots": [-1, -1, 0]}
        obj = types.SimpleNamespace(material_slots=slots, data=types.SimpleNamespace(get=props.get, polygons=polygons))
        importer._material_is_mesh_decal_host_candidate = lambda m: m is host
        with mock.patch.object(builders, "ensure_relief_pom_host_clone", lambda imp, decal, h: clone):
            count = importer._rebind_mesh_decal_for_host(obj, self.palette, **(colour or {"host_channel": "primary"}))
        return [slot.material for slot in slots], count, (host, clone)

    def test_an_illum_relief_decal_draws_a_clone_of_its_host(self) -> None:
        # WOR-3529: the hull lines of the Valkyrie only darkened the paint; the relief was lost.
        # A slot with no host (a painted marking under it, WOR-3528) keeps the overlay.
        flat = illum_no_parallax_json("NORMAL_MAP")
        for name, payload in (("parallax", ILLUM_RELIEF_JSON), ("no parallax", flat)):
            with self.subTest(name):
                importer, material = self.relief_material(family="Illum", payload=payload)
                material[PROP_HAS_POM] = name == "parallax"
                slots, count, (host, clone) = self.rebind_split(material, importer)
                self.assertEqual(count, 1)
                self.assertIs(slots[0], host)
                self.assertIs(slots[1], material)
                self.assertIs(slots[2], clone)
                self.assertIs(_relief_decal(importer, material), material)

    def test_an_illum_decal_without_the_relief_flag_takes_no_host(self) -> None:
        importer, material = self.relief_material(family="Illum", payload=illum_opacity_map_json(0x80))
        slots, count, _ = self.rebind_split(material, importer)
        self.assertEqual(count, 0)
        self.assertIs(slots[2], material)
        self.assertIsNone(_relief_decal(importer, material))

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


class ReliefHostCloneReflectionTests(unittest.TestCase):
    """WOR-3690: the seams on the white band of the Reliant's wings went white. The band is nearly
    all reflection, and the clone darkened only its albedo."""

    def setUp(self) -> None:
        fake_nodes.install(self)

    def _surface(self, name: str, **values):
        material = fake_nodes.Material(name)
        nodes = material.node_tree.nodes
        nodes.clear()
        surface, output = nodes.new("ShaderNodeGroup"), nodes.new("ShaderNodeOutputMaterial")
        surface.node_tree = ensure_to_principled_group("standard")
        for socket, value in values.items():
            surface.inputs[socket].default_value = value
        material.node_tree.links.new(surface.outputs[0], output.inputs[0])
        return material, surface

    def test_the_decal_darkens_the_albedo_and_the_reflection_of_its_host(self) -> None:
        for family in ("MeshDecal", "Illum"):
            with self.subTest(family):
                clone, surface = self._surface("host", Albedo=(0.2, 0.2, 0.2), Reflectance=(1.0, 0.8, 0.6))
                decal, _ = self._surface("decal", Albedo=(0.1, 0.1, 0.1), Alpha=0.5)
                decal[PROP_SHADER_FAMILY] = family
                # The host reads no mesh layer, and the stub drops a group's values on a new node_tree.
                with mock.patch.object(relief_pom_host_material, "_point_at_host_layers"):
                    self.assertTrue(relief_pom_host_material.build_relief_pom_host_material(clone, decal))
                factors = []
                for name, own in (("Albedo", (0.2, 0.2, 0.2)), ("Reflectance", (1.0, 0.8, 0.6))):
                    self.assertTrue(surface.inputs[name].links, f"{name} is the host's, not darkened")
                    product = surface.inputs[name].links[0].from_node
                    self.assertEqual(product.operation, "MULTIPLY")
                    self.assertEqual(product.inputs[0].default_value, own)
                    factors.append(product.inputs[1].links[0].from_node)
                self.assertIs(factors[0], factors[1])
                self.assertEqual(factors[0].inputs[4].default_value, (1.0, 1.0, 1.0))
                self.assertEqual(factors[0].inputs[5].default_value, (0.1, 0.1, 0.1))


if __name__ == "__main__":
    unittest.main()
