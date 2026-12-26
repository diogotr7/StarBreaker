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
from unittest import mock

from test_decal_offset import (  # noqa: F401  (sets up the stub modules)
    FakeMaterial,
    FakeMesh,
    FakeObject,
    FakePolygon,
    FakeSlot,
    MeshDecalRebindImporterUnderTest,
)

from starbreaker_addon.runtime.constants import (
    MATERIAL_BUILT_TRANSLATED,
    PROP_DECAL_HOST_SLOTS,
    PROP_HAS_POM,
    PROP_MATERIAL_SOURCE,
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
        **{PROP_HAS_POM: True, PROP_TEMPLATE_KEY: "decal_stencil", PROP_SUBMATERIAL_JSON: json.dumps(payload),
           PROP_MATERIAL_SOURCE: MATERIAL_BUILT_TRANSLATED},
    )


def _host(name: str) -> FakeMaterial:
    return FakeMaterial(name, starbreaker_shader_family="HardSurface")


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


class DecalHostSlotsTests(unittest.TestCase):
    def test_reads_the_mesh_property(self) -> None:
        mesh = LinkedMesh([-1, 0, -1, 1], [])
        self.assertEqual(decal_host_slots(mesh), [-1, 0, -1, 1])

    def test_a_mesh_without_the_property_has_no_host_slots(self) -> None:
        self.assertEqual(decal_host_slots(FakeMesh([], 0)), [])
        self.assertEqual(decal_host_slots(None), [])


class SplitSlotBindingTests(unittest.TestCase):
    """Slots 0, 3 and 4 are one relief decal: 0 has no host, 3 and 4 are over the hosts 1 and 2."""

    def setUp(self) -> None:
        def clone(_importer, decal, host):
            return FakeMaterial(f"{decal.name}__host_relief_{host.name}")

        patch = mock.patch.object(builders, "ensure_relief_pom_host_clone", clone)
        patch.start()
        self.addCleanup(patch.stop)

    def _object(self, *materials, host_slots=(-1, -1, -1, 1, 2), kind="ship"):
        mesh = LinkedMesh(list(host_slots), [FakePolygon(index, [0, 1, 2]) for index in range(len(materials))])
        return MeshDecalRebindImporterUnderTest(kind), FakeObject([FakeSlot(m) for m in materials], mesh), mesh

    def test_each_split_slot_draws_its_decal_on_its_host(self) -> None:
        for kind in ("ship", "fps_weapon"):
            with self.subTest(kind):
                poms = _pom("poms")
                importer, obj, mesh = self._object(poms, _host("light"), _host("dark"), poms, poms, kind=kind)

                self.assertEqual(importer._rebind_mesh_decal_for_host(obj), 2)

                names = [slot.material.name for slot in obj.material_slots]
                self.assertEqual(names, ["poms", "light", "dark", "poms__host_relief_light", "poms__host_relief_dark"])
                self.assertIs(obj.data, mesh)  # it stays linked, and no face moves
                self.assertEqual([polygon.material_index for polygon in mesh.polygons], [0, 1, 2, 3, 4])
                self.assertEqual([m.name for m in mesh.materials][3:], ["poms", "poms"])

    def test_a_generated_variant_on_the_host_slot_is_not_a_host(self) -> None:
        poms = _pom("poms")
        importer, obj, _mesh = self._object(poms, _host("x:poms__host_old"), poms, host_slots=(-1, -1, 1))

        self.assertEqual(importer._rebind_mesh_decal_for_host(obj), 0)
        self.assertIs(obj.material_slots[2].material, poms)

    def test_an_old_colour_copy_on_a_weapon_goes_back_to_its_decal(self) -> None:
        # A file of an older add-on: the copy had the colour of its host (WOR-3911).
        poms, old = _pom("poms"), _pom("poms__host_primary")
        importer, obj, _mesh = self._object(old, kind="fps_weapon", host_slots=(-1,))
        poms.node_tree = object()
        with mock.patch.object(builders.bpy.data, "materials", {"poms": poms}, create=True):
            self.assertEqual(importer._rebind_mesh_decal_for_host(obj), 1)
        self.assertIs(obj.material_slots[0].material, poms)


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
