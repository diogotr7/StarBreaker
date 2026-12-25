"""``emission_evenness``: a textured glow whose faces lie on the lit part of its texture is a mesh light (WOR-3542).

The Lynx roof lamps take their glow from a white texture. With emission sampling off only chance
rays met them, and each left a white pixel on the paint next to the lamp. A mostly dark panel
(WOR-2459) must keep its sampling off.
"""

from __future__ import annotations

import types
import unittest

import fake_nodes
import numpy as np


class Items(list):
    """A collection with ``foreach_get`` over arrays given by name."""

    def __init__(self, count: int, **arrays: np.ndarray) -> None:
        super().__init__(range(count))
        self.arrays = arrays

    def foreach_get(self, name: str, out: np.ndarray) -> None:
        out[:] = np.asarray(self.arrays[name]).ravel()


class Image(types.SimpleNamespace):
    __hash__ = object.__hash__


class Mesh(types.SimpleNamespace):
    __hash__ = object.__hash__


class Pixels:
    """``Image.pixels``: ``foreach_get`` with no name."""

    def __init__(self, texels: np.ndarray) -> None:
        self.texels = texels

    def foreach_get(self, out: np.ndarray) -> None:
        out[:] = self.texels.ravel()


def image(texels: np.ndarray) -> types.SimpleNamespace:
    """An image from ``(height, width, 4)`` values."""
    return Image(size=(texels.shape[1], texels.shape[0]), channels=4, colorspace_settings=types.SimpleNamespace(name="sRGB"),
                                 pixels=Pixels(texels))


def quad(material: object, u0: float, u1: float, size: float = 1.0) -> types.SimpleNamespace:
    """An object with one quad of ``material`` over ``u0..u1`` of the texture's width."""
    uv = np.array([(u0, 0), (u1, 0), (u1, 1), (u0, 1)], float)
    mesh = Mesh(
        loops=Items(4), calc_loop_triangles=lambda: None,
        uv_layers=[types.SimpleNamespace(active_render=True, uv=Items(4, vector=uv))],
        loop_triangles=Items(2, loops=np.array([0, 1, 2, 0, 2, 3]), material_index=np.zeros(2, int), area=np.full(2, size / 2)))
    return types.SimpleNamespace(type="MESH", data=mesh, material_slots=[types.SimpleNamespace(material=material)])


class EmissionEvennessTests(unittest.TestCase):
    def setUp(self) -> None:
        fake_nodes.install(self)
        from starbreaker_addon.runtime.importer.emission_gate import emission_gate, sync_emission_sampling

        self.gate, self.sync = emission_gate, sync_emission_sampling
        # The left tenth of the texture is lit, the rest is dark: a lamp sheet.
        texels = np.zeros((4, 100, 4))
        texels[:, :10], texels[..., 3] = 1.0, 1.0
        self.sheet = texels

    def material(self, texels: np.ndarray, socket: str = "Color") -> fake_nodes.Material:
        material = fake_nodes.Material("glow")
        material.cycles = types.SimpleNamespace(emission_sampling="AUTO")
        nodes, links = material.node_tree.nodes, material.node_tree.links
        gated, texture = nodes.new("ShaderNodeVectorMath"), nodes.new("ShaderNodeTexImage")
        gated.operation, gated.label, texture.image = "SCALE", "Emission Gated", image(texels)
        links.new(texture.outputs[socket], gated.inputs[0])
        links.new(self.gate(nodes, links), gated.inputs[3])
        return material

    def sampling(self, material: object, *objects: object, game_match: bool = False) -> str:
        self.sync([material], game_match, objects)
        return material.cycles.emission_sampling

    def test_faces_on_the_lit_part_are_a_light(self) -> None:
        lamp = self.material(self.sheet)
        self.assertEqual(self.sampling(lamp, quad(lamp, 0.0, 0.1)), "AUTO")

    def test_faces_over_a_mostly_dark_sheet_are_not(self) -> None:
        panel = self.material(self.sheet)
        self.assertEqual(self.sampling(panel, quad(panel, 0.0, 1.0)), "NONE")

    def test_the_larger_faces_decide(self) -> None:
        shared = self.material(self.sheet)
        self.assertEqual(self.sampling(shared, quad(shared, 0.0, 0.1, 0.01), quad(shared, 0.0, 1.0, 5.0)), "NONE")

    def test_alpha_masks_the_glow(self) -> None:
        texels = np.ones((4, 100, 4))
        texels[:, 10:, 3] = 0.0
        label = self.material(texels, "Alpha")
        self.assertEqual(self.sampling(label, quad(label, 0.0, 1.0)), "NONE")

    def test_dark_faces_and_no_faces_are_not_a_light(self) -> None:
        dark = self.material(self.sheet)
        self.assertEqual(self.sampling(dark, quad(dark, 0.5, 0.9)), "NONE")
        self.assertEqual(self.sampling(dark), "NONE")

    def test_game_match_keeps_sampling_off(self) -> None:
        lamp = self.material(self.sheet)
        self.assertEqual(self.sampling(lamp, quad(lamp, 0.0, 0.1), game_match=True), "NONE")


if __name__ == "__main__":
    unittest.main()
