"""POM decal faces bound to their host from the exporter's split slots (WOR-2511).

The exporter (WOR-2500) moves the POM decal faces over each host to their own slot and writes
``starbreaker_decal_host_slots`` (host slot per slot, -1 otherwise) on the mesh, with the host's
values in ``starbreaker_decal_host_*`` layers. The add-on only changes the slot material: the
mesh stays linked, and the host part of a relief-only host clone reads the host layers while
the decal part reads the plain ones.
"""

from __future__ import annotations

import json
import types
import unittest

from test_decal_offset import (  # noqa: F401  (sets up the stub modules)
    FakeMaterial,
    FakeMesh,
    FakeObject,
    FakePolygon,
    FakeSlot,
    MeshDecalRebindImporterUnderTest,
)

from starbreaker_addon.runtime.constants import (
    PROP_DECAL_HOST_SLOTS,
    PROP_HAS_POM,
    PROP_SUBMATERIAL_JSON,
    PROP_TEMPLATE_KEY,
)
from starbreaker_addon.runtime.importer import builders
from starbreaker_addon.runtime.importer import relief_pom_host_material as host_material
from starbreaker_addon.runtime.importer.relief_pom_host_binding import decal_host_slots


def _pom(name: str) -> FakeMaterial:
    payload = {
        "shader_family": "MeshDecal",
        "decoded_feature_flags": {
            "tokens": ["DIFFUSE_MAP", "PARALLAX_OCCLUSION_MAPPING"],
            "has_decal": False,
            "has_stencil_map": False,
            "has_parallax_occlusion_mapping": True,
        },
    }
    return FakeMaterial(
        name,
        starbreaker_shader_family="MeshDecal",
        **{PROP_HAS_POM: True, PROP_TEMPLATE_KEY: "decal_stencil", PROP_SUBMATERIAL_JSON: json.dumps(payload)},
    )


def _host(name: str, channel: str | None = None) -> FakeMaterial:
    routing = {"material_channel": {"name": channel}} if channel else {}
    return FakeMaterial(
        name,
        starbreaker_shader_family="HardSurface",
        **{PROP_SUBMATERIAL_JSON: json.dumps({"palette_routing": routing})},
    )


class LinkedMesh(FakeMesh):
    """A linked mesh asset with the exporter's host slots; copying it fails the test."""

    library = "Data/test.blend"

    def __init__(self, host_slots: list[int], polygons: list[FakePolygon]):
        super().__init__(polygons, vertex_count=3 * len(polygons))
        self.props = {PROP_DECAL_HOST_SLOTS: host_slots}

    def get(self, name, default=None):
        return self.props.get(name, default)

    def copy(self):
        raise AssertionError("the linked mesh was copied")


PALETTE = types.SimpleNamespace(
    primary=(0.9, 0.7, 0.1), secondary=(0.5, 0.6, 0.7), tertiary=(0.8, 0.1, 0.2), glass=(0.9, 0.9, 0.95)
)


class DecalHostSlotsTests(unittest.TestCase):
    def test_reads_the_mesh_property(self) -> None:
        mesh = LinkedMesh([-1, 0, -1, 1], [])
        self.assertEqual(decal_host_slots(mesh), [-1, 0, -1, 1])

    def test_a_mesh_without_the_property_has_no_host_slots(self) -> None:
        self.assertEqual(decal_host_slots(FakeMesh([], 0)), [])
        self.assertEqual(decal_host_slots(None), [])


class SplitSlotBindingTests(unittest.TestCase):
    def _ship(self):
        poms = _pom("ship_mat:poms")
        primary, dark = _host("ship_mat:paint_primary", "Primary"), _host("ship_mat:paint_dark")
        # slot 0: decal faces over no host; slots 3, 4: the split slots over hosts 1, 2
        polygons = [FakePolygon(index, [0, 1, 2]) for index in (0, 1, 2, 3, 4)]
        mesh = LinkedMesh([-1, -1, -1, 1, 2], polygons)
        obj = FakeObject([FakeSlot(m) for m in (poms, primary, dark, poms, poms)], mesh)
        importer = MeshDecalRebindImporterUnderTest(
            channel="primary", authored_rgb=(0.022, 0.022, 0.022), assembly_kind="ship"
        )
        return importer, obj, mesh

    def test_each_split_slot_draws_its_decal_on_its_host(self) -> None:
        importer, obj, mesh = self._ship()

        importer._rebind_mesh_decal_for_host(obj, PALETTE, host_channel="primary")

        names = [slot.material.name for slot in obj.material_slots]
        self.assertEqual(names[3], "ship_mat:poms__host_primary")
        self.assertEqual(names[4], "ship_mat:poms__host_rgb")
        self.assertEqual(importer.mesh_rgb_variant_calls, [("ship_mat:poms", (0.022, 0.022, 0.022))])

    def test_the_mesh_stays_linked_and_untouched(self) -> None:
        importer, obj, mesh = self._ship()

        importer._rebind_mesh_decal_for_host(obj, PALETTE, host_channel="primary")

        self.assertIs(obj.data, mesh)
        self.assertEqual([polygon.material_index for polygon in mesh.polygons], [0, 1, 2, 3, 4])
        self.assertEqual([m.name for m in mesh.materials][3:], ["ship_mat:poms", "ship_mat:poms"])

    def test_an_unbound_decal_slot_takes_the_object_route(self) -> None:
        importer, obj, _mesh = self._ship()

        importer._rebind_mesh_decal_for_host(obj, PALETTE, host_channel="primary")

        self.assertEqual(obj.material_slots[0].material.name, "ship_mat:poms__host_primary")
        self.assertEqual(obj.material_slots[1].material.name, "ship_mat:paint_primary")

    def test_a_bound_slot_is_not_tinted_again_by_the_object_route(self) -> None:
        # The dark host has no channel: the slot keeps the host's tint, not the object's channel.
        importer, obj, _mesh = self._ship()

        importer._rebind_mesh_decal_for_host(obj, PALETTE, host_channel="primary")

        self.assertEqual(importer.mesh_variant_calls.count(("ship_mat:poms", "primary")), 2)
        self.assertEqual(obj.material_slots[4].material.name, "ship_mat:poms__host_rgb")

    def test_fps_control_only_split_slot_takes_the_host_material(self) -> None:
        poms, host = _pom("bsnp_fps_behr_p6lr_mat:poms"), FakeMaterial("test:H_Paint_01_B", starbreaker_shader_family="LayerBlend")
        mesh = LinkedMesh([-1, -1, 1], [FakePolygon(1, [0, 1, 2]), FakePolygon(2, [0, 1, 2])])
        obj = FakeObject([FakeSlot(poms), FakeSlot(host), FakeSlot(poms)], mesh)
        importer = MeshDecalRebindImporterUnderTest()

        rebound = importer._rebind_mesh_decal_for_host(obj, None)

        self.assertEqual(rebound, 1)
        self.assertEqual(importer.mesh_host_material_variant_calls, [("bsnp_fps_behr_p6lr_mat:poms", "test:H_Paint_01_B")])
        self.assertEqual(importer.mesh_rgb_variant_calls, [])
        self.assertEqual(obj.material_slots[2].material.name, "bsnp_fps_behr_p6lr_mat:poms__host_material_test:H_Paint_01_B")
        self.assertIs(obj.material_slots[0].material, poms)

    def test_a_generated_variant_on_the_host_slot_is_not_a_host(self) -> None:
        poms = _pom("bsnp_fps_behr_p6lr_mat:poms")
        stale = FakeMaterial("x:poms__host_old", starbreaker_shader_family="LayerBlend", starbreaker_decal_host_material_key="old")
        mesh = LinkedMesh([-1, -1, 1], [FakePolygon(2, [0, 1, 2])])
        obj = FakeObject([FakeSlot(poms), FakeSlot(stale), FakeSlot(poms)], mesh)
        importer = MeshDecalRebindImporterUnderTest()

        self.assertEqual(importer._bind_split_pom_decal_slots(obj, None, [(2, poms)]), set())
        self.assertIs(obj.material_slots[2].material, poms)

    def test_relief_only_pom_split_slot_draws_the_host_clone(self) -> None:
        poms, host, clone = _pom("ship_mat:relief"), _host("ship_mat:panel"), FakeMaterial("ship_mat:relief__host_relief_x")
        mesh = LinkedMesh([-1, -1, 1], [FakePolygon(2, [0, 1, 2])])
        obj = FakeObject([FakeSlot(poms), FakeSlot(host), FakeSlot(poms)], mesh)
        importer = MeshDecalRebindImporterUnderTest(assembly_kind="ship")
        importer._relief_pom_multiplies_host = lambda material: material is poms
        calls = []
        saved = builders.ensure_relief_pom_host_clone
        builders.ensure_relief_pom_host_clone = lambda imp, decal, h: calls.append((decal, h)) or clone
        try:
            bound = importer._bind_split_pom_decal_slots(obj, PALETTE, [(2, poms)], host_material_overlay=False)
        finally:
            builders.ensure_relief_pom_host_clone = saved

        self.assertEqual(bound, {2})
        self.assertEqual(calls, [(poms, host)])
        self.assertIs(obj.material_slots[2].material, clone)


class _Node:
    def __init__(self, bl_idname: str, **props):
        self.bl_idname = bl_idname
        self.__dict__.update(props)


class HostLayerRemapTests(unittest.TestCase):
    """The host part of a relief-only host clone reads the exporter's host layers."""

    def _remap(self, node: _Node) -> _Node:
        host_material._point_at_host_layers(types.SimpleNamespace(), node)
        return node

    def test_uv_reads_the_host_uv(self) -> None:
        self.assertEqual(self._remap(_Node("ShaderNodeUVMap", uv_map="UVMap")).uv_map, "starbreaker_decal_host_uv")

    def test_second_uv_reads_the_host_second_uv(self) -> None:
        node = self._remap(_Node("ShaderNodeUVMap", uv_map="UVMap.001"))
        self.assertEqual(node.uv_map, "starbreaker_decal_host_uv2")

    def test_active_uv_reads_the_host_uv(self) -> None:
        self.assertEqual(self._remap(_Node("ShaderNodeNormalMap", uv_map="")).uv_map, "starbreaker_decal_host_uv")

    def test_colour_reads_the_host_colour(self) -> None:
        self.assertEqual(
            self._remap(_Node("ShaderNodeVertexColor", layer_name="Color")).layer_name, "starbreaker_decal_host_color"
        )
        self.assertEqual(
            self._remap(_Node("ShaderNodeAttribute", attribute_name="Color")).attribute_name,
            "starbreaker_decal_host_color",
        )

    def test_other_layers_are_kept(self) -> None:
        self.assertEqual(self._remap(_Node("ShaderNodeAttribute", attribute_name="Other")).attribute_name, "Other")


if __name__ == "__main__":
    unittest.main()
