"""Which materials can be the host under a MeshDecal POM decal face (WOR-2488).

In the game a MeshDecal is a deferred decal: it changes the G-buffer of the opaque surface
under it. A forward-drawn transparent surface (glass, holograms) writes no G-buffer, so it
never gets the decal. When the nearest face to a relief-only POM decal face was a glass lens,
the decal face got a clone of the glass material and drew as glass (triangles at the panel
corners of the Aurora Mk2 hull). Stub suite (no Blender).
"""

from __future__ import annotations

import unittest

import test_translated  # noqa: F401  (installs the bpy stub)

from starbreaker_addon.runtime.constants import PROP_SHADER_FAMILY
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


if __name__ == "__main__":
    unittest.main()
