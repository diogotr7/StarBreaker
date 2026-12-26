"""Which materials can be the host under a MeshDecal POM decal face (WOR-2488).

In the game a MeshDecal is a deferred decal: it changes the G-buffer of the opaque surface
under it. A forward-drawn transparent surface (glass, holograms) writes no G-buffer, so it
never gets the decal. When the nearest face to a relief-only POM decal face was a glass lens,
the decal face got a clone of the glass material and drew as glass (triangles at the panel
corners of the Aurora Mk2 hull). An opaque Illum surface writes the G-buffer, so it is a
host, by the exporter's rule (``SubMaterial::draws_blended``, WOR-3172, WOR-3174); one that
blends with what is behind it is not. A material the add-on hides (NoDraw) draws nothing, so
it is not a host either (WOR-3705). Stub suite (no Blender).
"""

from __future__ import annotations

import json
import types
import unittest

import test_translated  # noqa: F401  (installs the bpy stub)

from starbreaker_addon.runtime.constants import PROP_HOLO_VOLUME_ID, PROP_SHADER_FAMILY, PROP_SUBMATERIAL_JSON, PROP_TEMPLATE_KEY
from starbreaker_addon.runtime.importer import relief_pom_host_foreign
from starbreaker_addon.runtime.importer.builders import BuildersMixin
from starbreaker_addon.templates import FORWARD_TRANSPARENT_FAMILIES


class _Material(dict):
    def __init__(self, name: str, family: str) -> None:
        super().__init__({PROP_SHADER_FAMILY: family})
        self.name = name


class _Importer(BuildersMixin):
    pass


class MeshDecalHostCandidateTests(unittest.TestCase):
    def candidate(self, family: str) -> bool:
        return _Importer()._material_is_mesh_decal_host_candidate(_Material(f"ship:{family}", family))

    def test_an_opaque_surface_is_a_host(self) -> None:
        for family in ("HardSurface", "Layer", "LayerBlend_V2"):
            with self.subTest(family=family):
                self.assertTrue(self.candidate(family))

    def test_glass_is_not_a_host(self) -> None:
        self.assertFalse(self.candidate("GlassPBR"))

    def test_no_forward_transparent_family_is_a_host(self) -> None:
        for family in sorted(FORWARD_TRANSPARENT_FAMILIES):
            with self.subTest(family=family):
                self.assertFalse(self.candidate(family))

    def test_a_hidden_material_is_not_a_host(self) -> None:
        # The template key also hides materials of other families (``templates.py``).
        for family in ("NoDraw", "HardSurface", "Illum"):
            with self.subTest(family=family):
                material = _Material(f"ship:{family}", family)
                material[PROP_TEMPLATE_KEY] = "nodraw"
                material[PROP_SUBMATERIAL_JSON] = json.dumps({
                    "shader_family": family,
                    "authored_attributes": [{"name": "Opacity", "value": "1"}],
                })
                self.assertFalse(_Importer()._material_is_mesh_decal_host_candidate(material))

    def test_a_material_the_addon_made_for_a_volume_is_not_a_host(self) -> None:
        # Fog, hologram and probe volumes have no shader family. A fog volume in the ray tree of
        # the foreign hosts changed which of two touching doors a decal took, per load (WOR-3710).
        material = _Material("StarBreaker Fog", "")
        del material[PROP_SHADER_FAMILY]
        self.assertFalse(_Importer()._material_is_mesh_decal_host_candidate(material))

    def illum(self, *tokens: str, **attributes: str) -> bool:
        material = _Material("ship:Illum", "Illum")
        material[PROP_SUBMATERIAL_JSON] = json.dumps({
            "shader_family": "Illum",
            "decoded_feature_flags": {"tokens": list(tokens)},
            "authored_attributes": [{"name": n, "value": v} for n, v in attributes.items()],
        })
        return _Importer()._material_is_mesh_decal_host_candidate(material)

    def test_an_opaque_illum_is_a_host(self) -> None:
        self.assertTrue(self.illum("NORMAL_MAP", Opacity="1", MtlFlags="50331808"))
        self.assertTrue(self.illum("PARALLAX_OCCLUSION_MAPPING", Opacity="1"))

    def test_an_illum_that_blends_is_not_a_host(self) -> None:
        self.assertFalse(self.illum("DECAL", Opacity="1"))
        self.assertFalse(self.illum(Opacity="0.99000001"))
        self.assertFalse(self.illum(Opacity="1", MtlFlags="4"), "additive")
        self.assertFalse(self.illum(), "the exporter reads no Opacity as 0")

    def test_an_illum_without_its_record_is_not_a_host(self) -> None:
        self.assertFalse(self.candidate("Illum"))

    def test_a_radar_card_has_no_host(self) -> None:
        # The exporter's cards are in the file when the hosts of the decals are looked for, the
        # add-on's come later: the button decals beside the radar must not change (WOR-3845).
        def hosts(**properties):
            slot = types.SimpleNamespace(material=_Material("SB Holo Volume radar", "UIPlane"))
            obj = types.SimpleNamespace(material_slots=[slot], get=properties.get)
            return list(relief_pom_host_foreign._host_slots(_Importer(), obj))

        self.assertEqual(hosts(), [0])
        self.assertEqual(hosts(**{PROP_HOLO_VOLUME_ID: "radar"}), [])


if __name__ == "__main__":
    unittest.main()
